import AppKit
import CandidLocalization
import DesktopCore
import os
import SwiftUI

/// One recorded moment inside an episode: what was read, and the screenshot
/// taken for it if any. Built from ledger records; nothing is inferred.
struct EpisodeMoment: Identifiable, Equatable {
    let id: String
    let date: Date
    let eventID: String
    let observation: DesktopRecord?
    let screenshot: DesktopRecord?

    private var context: DesktopContextSnapshot? { observation?.context ?? screenshot?.context }
    var isProtected: Bool { context?.isProtected == true || context?.textStatus == "protected" }
    var text: String? { isProtected ? nil : Self.clean(context?.readableText) }
    var selection: String? { isProtected ? nil : Self.clean(context?.selectedText) }
    var record: DesktopRecord? { observation ?? screenshot }

    private static func clean(_ value: String?) -> String? {
        guard let value = value?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return nil }
        return value
    }
}

enum EpisodeMoments {
    /// Observations and all their screenshots in time order.
    /// Consecutive text-only moments with identical text collapse into one.
    static func build(_ events: [DesktopTimelineEvent]) -> [EpisodeMoment] {
        var moments: [EpisodeMoment] = []
        for event in events {
            let observations = event.observations.filter { $0.kind != .screenshot && $0.kind != .gap }
            let byParent = Dictionary(grouping: event.screenshots.filter { $0.imageHash != nil }, by: { $0.parentID ?? "" })
            let parents = Set(observations.map(\.id))
            for observation in observations {
                let shots = (byParent[observation.id] ?? []).sorted { ($0.timestamp, $0.id) < ($1.timestamp, $1.id) }
                if shots.isEmpty {
                    moments.append(EpisodeMoment(id: observation.id, date: observation.timestamp, eventID: event.id,
                                                 observation: observation, screenshot: nil))
                } else {
                    for (index, shot) in shots.enumerated() {
                        moments.append(EpisodeMoment(id: index == 0 ? observation.id : shot.id, date: shot.timestamp, eventID: event.id,
                                                     observation: observation, screenshot: shot))
                    }
                }
            }
            for shot in event.screenshots where shot.imageHash != nil && !parents.contains(shot.parentID ?? "") {
                moments.append(EpisodeMoment(id: shot.id, date: shot.timestamp, eventID: event.id, observation: nil, screenshot: shot))
            }
        }
        moments.sort { $0.date == $1.date ? $0.id < $1.id : $0.date < $1.date }
        var result: [EpisodeMoment] = []
        for moment in moments {
            if let last = result.last, last.screenshot == nil, moment.screenshot == nil, last.text == moment.text, last.eventID == moment.eventID { continue }
            result.append(moment)
        }
        return result
    }

    /// What the left list steps through: the moments with a screenshot. An episode without any falls back to the
    /// moments that read text, so a text-only window still has something to show.
    static func visible(_ moments: [EpisodeMoment]) -> [EpisodeMoment] {
        let shots = moments.filter { $0.screenshot != nil }
        if !shots.isEmpty { return shots }
        let read = moments.filter { $0.text != nil || $0.isProtected }
        return read.isEmpty ? moments : read
    }

    /// Consecutive moments in the same app and window, as the list shows them.
    static func groups(_ moments: [EpisodeMoment]) -> [EpisodeMomentGroup] {
        var groups: [EpisodeMomentGroup] = []
        for moment in moments {
            let bundle = moment.record?.bundleID ?? "", window = moment.record?.windowTitle ?? ""
            if let last = groups.last, last.bundleID == bundle, last.window == window {
                groups[groups.count - 1].moments.append(moment)
            } else {
                groups.append(EpisodeMomentGroup(bundleID: bundle, window: window, moments: [moment]))
            }
        }
        return groups
    }

    /// The moment the playhead is on: the latest one not after it.
    static func index(of date: Date, in moments: [EpisodeMoment]) -> Int? {
        guard !moments.isEmpty else { return nil }
        return moments.lastIndex { $0.date <= date } ?? 0
    }
}

/// When an episode detail opened; notes the first screenshot shown and the first sharp one, once each.
@MainActor final class OpenClock {
    let start = ContinuousClock.now
    private var shown = false, sharp = false
    func note(sharp now: Bool) -> Bool {
        if now { guard !sharp else { return false }; sharp = true; shown = true; return true }
        guard !shown else { return false }; shown = true; return true
    }
}

/// Screenshots in a row from the same app and window.
struct EpisodeMomentGroup: Identifiable, Equatable {
    let bundleID: String
    let window: String
    var moments: [EpisodeMoment]
    var id: String { moments[0].id }
    var first: EpisodeMoment { moments[0] }
    var last: EpisodeMoment { moments[moments.count - 1] }
}

/// Evidence for the segment under the playhead. Image navigation appears only when there are screenshots.
struct EpisodeDetailView: View {
    let segment: TimelineSegment
    private var episode: TimelineEpisode { segment.episode }
    let session: DesktopSession
    let cache: TimelineMediaCache
    let cursor: TimelineCursor
    private var playhead: Date { cursor.playhead }
    @Binding var stepRequest: Int
    /// The screenshot shown large over the whole window; Esc or space closes it (handled by the home view).
    @Binding var zoomed: DesktopRecord?
    var prompts: [TimelinePromptMark] = []
    var visible = true
    /// Recordings overlapping this episode.
    var recordings: [TimelineEpisode] = []
    var onOpen: (TimelineTarget) -> Void = { _ in }
    let onJump: (Date) -> Void
    let onDelete: (String) -> Void

    /// The moments the list steps through (`EpisodeMoments.visible`), and what each added over the one before.
    @ViewState private var moments: [EpisodeMoment] = []
    @ViewState private var changes: [String: String] = [:]
    @ViewState private var selectedID: String?
    @ViewState private var loading = true
    /// The playhead time this view set itself when a moment was picked; the
    /// echo of that change must not re-pick a neighbouring moment.
    @ViewState private var ownJump: Date?
    /// When this detail opened (created with the view, before any child appears), for the review-speed log (A4).
    @ViewState private var clock = OpenClock()
    private static let log = Logger(subsystem: "io.github.candid-oss.candid", category: "timeline")

    /// Falls back to the moment under the playhead, so an opening detail never shows another moment first.
    private var selected: EpisodeMoment? {
        moments.first { $0.id == selectedID } ?? EpisodeMoments.index(of: playhead, in: moments).map { moments[$0] } ?? moments.last
    }

    private var showsImages: Bool { selected?.screenshot != nil || (loading && waitingShot != nil) }

    private var screenshotEvidence: ScreenshotEvidenceView? {
        guard let selected, !selected.isProtected, let shot = selected.screenshot else { return nil }
        return ScreenshotEvidenceView(screenshot: shot, session: session, visible: visible)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            HairlineDivider()
            HStack(alignment: .top, spacing: 0) {
                if showsImages {
                    if !moments.isEmpty {
                        momentList.frame(width: 250).padding(6)
                            .overlay(alignment: .trailing) { HairlineDivider().frame(width: Surface.hairlineWidth).frame(maxHeight: .infinity) }
                    }
                    imagePlayer
                } else {
                    textEvidence
                }
                let sidebar = TimelineSegmentSidebar(segment: segment, prompts: prompts, recordings: recordings,
                                                     onOpen: onOpen, screenshotEvidence: screenshotEvidence)
                if sidebar.hasContent {
                    sidebar.frame(width: 300, alignment: .topLeading)
                        .frame(maxHeight: showsImages ? nil : 236)
                        .overlay(alignment: .leading) { HairlineDivider().frame(width: Surface.hairlineWidth).frame(maxHeight: .infinity) }
                }
            }
            .frame(maxHeight: showsImages ? .infinity : nil, alignment: .top)
        }
        .task(id: "\(segment.id):\(episode.spans.count):\(episode.spans.last?.id ?? "")") { await load() }
        .onChange(of: playhead) { _, date in follow(date) }
        .onChange(of: stepRequest) { _, value in
            guard value != 0 else { return }
            step(value); stepRequest = 0
        }
        // Stepping while zoomed keeps the zoom and shows the newly selected screenshot.
        .onChange(of: selected?.id) { _, _ in
            if zoomed != nil { zoomed = selected?.screenshot }
            prefetchNeighbours()
        }
    }

    // MARK: Header

    /// The segment's apps (up to three icons), its name, then apps · time · length · how often it was left.
    private var header: some View {
        let apps = segment.apps
        let names = apps.prefix(3).map(\.name).filter { !$0.isEmpty && !segment.title.contains($0) }
        let facts = [names.joined(separator: L("、")), "\(segment.start.clockText) – \(segment.end.clockText)",
                     segment.duration.spokenDuration]
        return HStack(spacing: 10) {
            HStack(spacing: 3) {
                ForEach(apps.prefix(3).map(\.bundleID), id: \.self) { bundle in
                    DesktopApplicationIcon(bundleID: bundle, fallback: "app", size: 26)
                }
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(segment.title).typography(.section, .semibold).lineLimit(1)
                Text(facts.filter { !$0.isEmpty }.joined(separator: " · "))
                    .typography(.secondary, digits: true).foregroundStyle(.secondary).lineLimit(1)
            }
            .help(segment.title)
            Spacer()
            ChromeMenu(systemImage: "ellipsis", help: L("更多操作")) {
                Button(L("导出这段活动"), systemImage: "square.and.arrow.up") {
                    if let id = selected?.eventID { session.selectedID = id; session.exportSelection() }
                }
                Button(L("删除这段活动…"), systemImage: "trash", role: .destructive) {
                    if let id = selected?.eventID { onDelete(id) }
                }
            }
        }
        .padding(.horizontal, 14).padding(.top, 12).padding(.bottom, 10)
    }

    // MARK: Hero

    private var imagePlayer: some View {
        VStack(spacing: 8) {
            hero.frame(maxWidth: .infinity, maxHeight: .infinity)
                .contextMenu {
                    if let selected, let screenshot = selected.screenshot {
                        ScreenshotContextActions(record: screenshot, activityID: selected.eventID, text: selected.text ?? "",
                                                 session: session) { onDelete(selected.eventID) }
                    }
                }
            if let selected, selected.screenshot != nil {
                caption(selected)
                if moments.count > 1 || !episode.interruptions.isEmpty { ticks }
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 12)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Surface.wash.color)
    }

    @ViewBuilder private var hero: some View {
        ZStack {
            if let shot = selected?.screenshot {
                Button { zoomed = shot } label: { screenshot(shot).id(shot.id) }
                    .buttonStyle(.plain)
                    .help(L("单击放大"))
                    .accessibilityLabel(L("单击放大"))
            } else if loading, let shot = waitingShot {
                screenshot(shot).id(shot.id).transition(.opacity)
            }
        }
        .animation(.easeInOut(duration: 0.22), value: selected?.id)
    }

    /// While the episode's records load, the screenshot the timeline already shows for this moment (its list and
    /// image are usually cached), so the preview is there the moment the detail opens.
    private var waitingShot: DesktopRecord? {
        let spans = episode.screenshotSpans
        guard let span = spans.last(where: { $0.start <= playhead }) ?? spans.first,
              let records = cache.screenshots(for: span), !records.isEmpty else { return nil }
        return records.last { $0.timestamp <= playhead } ?? records.first
    }

    private func screenshot(_ shot: DesktopRecord) -> some View {
        // The thumbnail of the same screenshot stands in while the full copy loads.
        TimelineShotImage(record: shot, cache: cache, maxPixel: 1600) { image in
            Image(nsImage: image).resizable().interpolation(.high).aspectRatio(contentMode: .fit)
                .clipShape(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous).strokeBorder(Surface.hover.color, lineWidth: 0.5))
                .shadow(color: .black.opacity(0.18), radius: 24, y: 12)
        } placeholder: {
            ProgressView().controlSize(.small)
        } onShown: { sharp in
            guard clock.note(sharp: sharp) else { return }
            let ms = Int((ContinuousClock.now - clock.start) / .milliseconds(1))
            Self.log.info("review detail: screenshot shown after \(ms) ms, sharp \(sharp), decodes \(cache.decodeCount), path lookups \(cache.pathRequestCount)")
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var textEvidence: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            if let selected {
                if moments.count > 1 {
                    Picker(L("时间"), selection: Binding(get: { selected.id }, set: { id in
                        if let moment = moments.first(where: { $0.id == id }) { select(moment, jump: true) }
                    })) {
                        ForEach(moments) { moment in
                            Text(moment.date, format: .dateTime.hour().minute().second()).tag(moment.id)
                        }
                    }
                    .pickerStyle(.menu)
                    .fixedSize()
                }
                if let text = selected.text {
                    ViewThatFits(in: .vertical) {
                        evidenceText(text)
                        ScrollView { evidenceText(text) }
                    }
                    .id(selected.id)
                } else {
                    Text(selected.isProtected ? L("受保护的内容，没有读取文字") : L("这一刻没有截图，也没有读到文字"))
                        .typography(.body).foregroundStyle(.secondary)
                }
            } else if loading {
                ProgressView().controlSize(.small).accessibilityLabel(L("正在读取依据"))
            } else {
                Text(L("这段没有可显示的记录")).typography(.body).foregroundStyle(.secondary)
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .topLeading)
    }

    private func evidenceText(_ text: String) -> some View {
        Text(text).typography(.body).lineSpacing(4).textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    // MARK: Moment list

    private var groups: [EpisodeMomentGroup] { EpisodeMoments.groups(moments) }

    /// Screenshots grouped by window (the window named once), ↑↓ step through them. The group being looked at is
    /// open, one row per screenshot: its time and what it added. A closed group shows its latest change.
    private var momentList: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(groups) { group in
                        let open = group.moments.contains { $0.id == selected?.id }
                        groupHeader(group, open: open).id("g:" + group.id)
                        if group.moments.count > 1 {
                            if open {
                                ForEach(group.moments) { moment in changeRow(moment).id("m:" + moment.id) }
                                Color.clear.frame(height: 5).background(Surface.wash.color)
                                    .clipShape(UnevenRoundedRectangle(bottomLeadingRadius: Radius.medium, bottomTrailingRadius: Radius.medium, style: .continuous))
                            } else if let change = group.moments.reversed().lazy.compactMap({ changes[$0.id] }).first {
                                Text(change).typography(.caption).foregroundStyle(.secondary).lineLimit(1)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(.leading, 74).padding(.trailing, 8).padding(.top, -3).padding(.bottom, 4)
                            }
                        }
                    }
                }
                .padding(.vertical, 2)
            }
            .scrollIndicators(.never)
            .onChange(of: selected?.id) { _, id in
                guard let id else { return }
                withAnimation(Motion.snappy) { proxy.scrollTo(rowID(id), anchor: .center) }
            }
            .onAppear { if let id = selected?.id { proxy.scrollTo(rowID(id), anchor: .center) } }
        }
    }

    /// A screenshot alone in its group is shown by the group's own row.
    private func rowID(_ momentID: String) -> String {
        guard let group = groups.first(where: { $0.moments.contains { $0.id == momentID } }) else { return "m:" + momentID }
        return group.moments.count > 1 ? "m:" + momentID : "g:" + group.id
    }

    private func groupHeader(_ group: EpisodeMomentGroup, open: Bool) -> some View {
        let shown = open ? (selected ?? group.last) : group.last
        let on = open && group.moments.count == 1
        let shape = open && group.moments.count > 1
            ? AnyShape(UnevenRoundedRectangle(topLeadingRadius: Radius.medium, topTrailingRadius: Radius.medium, style: .continuous))
            : AnyShape(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous))
        return Button { select(shown, jump: true) } label: {
            HStack(spacing: 10) {
                thumb(shown)
                    .frame(width: 56, height: 35)
                    .clipShape(RoundedRectangle(cornerRadius: Radius.small - 2, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: Radius.small - 2, style: .continuous).strokeBorder(Surface.hairline, lineWidth: 0.5))
                VStack(alignment: .leading, spacing: 1) {
                    if !segment.title.hasSuffix(groupTitle(group)) {
                        Text(groupTitle(group)).typography(.secondary, .medium).lineLimit(1)
                    }
                    Text(group.moments.count > 1
                         ? L("%@ – %@ · %@ 张", group.first.date.clockText, group.last.date.clockText, group.moments.count)
                         : group.first.date.clockText)
                        .typography(.caption, digits: true).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
            }
            .padding(6)
            .background(shape.fill(on ? Surface.selected.color : open ? Surface.wash.color : .clear))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .padding(.top, open ? 2 : 0)
        .help(groupTitle(group))
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    /// One screenshot inside the open group: its time and what it added over the one before.
    private func changeRow(_ moment: EpisodeMoment) -> some View {
        let on = moment.id == selected?.id
        return Button { select(moment, jump: true) } label: {
            HStack(spacing: 8) {
                Text(moment.date.formatted(.dateTime.hour(.twoDigits(amPM: .omitted)).minute(.twoDigits).second(.twoDigits)))
                    .typography(.caption, digits: true).foregroundStyle(.secondary)
                Text(changes[moment.id] ?? "").typography(.caption, on ? .semibold : .regular).lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 6).padding(.vertical, 3)
            .background(RoundedRectangle(cornerRadius: Radius.small, style: .continuous).fill(on ? Surface.selected.color : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.leading, 66).padding(.trailing, 6)
        .background(Surface.wash.color)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    private func groupTitle(_ group: EpisodeMomentGroup) -> String {
        if !group.window.isEmpty { return group.window }
        if group.first.isProtected { return L("受保护的内容") }
        return group.first.record?.appName.isEmpty == false ? group.first.record!.appName : episode.title
    }

    @ViewBuilder private func thumb(_ moment: EpisodeMoment) -> some View {
        if let shot = moment.screenshot {
            TimelineShotImage(record: shot, cache: cache, maxPixel: 600) { image in
                Image(nsImage: image).resizable().aspectRatio(contentMode: .fill)
            } placeholder: {
                Image(systemName: "photo").foregroundStyle(.tertiary)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Surface.fill.color)
        } else {
            DesktopApplicationIcon(bundleID: moment.record?.bundleID ?? episode.bundleID, fallback: "app", size: 18)
                .frame(maxWidth: .infinity, maxHeight: .infinity).background(Surface.fill.color)
        }
    }

    // MARK: Strip under the preview

    /// The screenshot's window is already in the group header.
    private func caption(_ moment: EpisodeMoment) -> some View {
        let index = moments.firstIndex(where: { $0.id == moment.id })
        return Text(index.map { L("%@ · 第 %@ / %@ 张", moment.date.clockText, $0 + 1, moments.count) } ?? moment.date.clockText)
            .typography(.secondary, digits: true).foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, alignment: .trailing)
    }

    /// One tick per screenshot across the episode; stretches spent in another app are shaded. Clicking picks the
    /// nearest screenshot.
    private var ticks: some View {
        let span = max(1, episode.end.timeIntervalSince(episode.start))
        let start = episode.start, away = episode.interruptions, dates = moments.map(\.date)
        let current = selected.flatMap { moment in moments.firstIndex { $0.id == moment.id } }
        return GeometryReader { geometry in
            let width = geometry.size.width
            Canvas { context, size in
                func x(_ date: Date) -> CGFloat { CGFloat(min(1, max(0, date.timeIntervalSince(start) / span))) * size.width }
                for stretch in away {
                    let rect = CGRect(x: x(stretch.start), y: 0, width: max(2, x(stretch.end) - x(stretch.start)), height: size.height)
                    context.fill(Path(roundedRect: rect, cornerRadius: 2), with: .color(Palette.warning.opacity(0.22)))  // style-exempt: tick strip content
                }
                for (index, date) in dates.enumerated() where index != current {
                    context.fill(Path(roundedRect: CGRect(x: x(date) - 1, y: 4, width: 2, height: size.height - 8), cornerRadius: 1), with: .color(.secondary.opacity(0.55)))  // style-exempt: tick strip content
                }
                if let current {
                    context.fill(Path(roundedRect: CGRect(x: x(dates[current]) - 1, y: 2, width: 2, height: size.height - 4), cornerRadius: 1), with: .color(.primary))  // style-exempt: tick strip content
                }
            }
            .background(Surface.fill.color, in: RoundedRectangle(cornerRadius: Radius.small - 2, style: .continuous))
            .contentShape(Rectangle())
            .gesture(SpatialTapGesture().onEnded { value in
                guard width > 0, !moments.isEmpty else { return }
                let date = start.addingTimeInterval(Double(value.location.x / width) * span)
                if let nearest = moments.min(by: { abs($0.date.timeIntervalSince(date)) < abs($1.date.timeIntervalSince(date)) }) { select(nearest, jump: true) }
            })
        }
        .frame(height: 16)
        .help(away.isEmpty ? L("本段截图") : L("本段截图；橙色是中途切走"))
    }

    // MARK: Data & selection

    /// The activity under the playhead first (shown at once), then its neighbours in parallel.
    private func load() async {
        loading = moments.isEmpty
        let spans = Array(episode.spans.suffix(48))
        let here = spans.last { $0.start <= playhead } ?? spans.first
        if moments.isEmpty, let here, let event = await session.eventDetail(id: here.id) {
            withTransaction(Transaction(animation: nil)) { show(EpisodeMoments.build([event])) }
        }
        let session = self.session
        let events = await withTaskGroup(of: (Int, DesktopTimelineEvent?).self) { group in
            for (index, span) in spans.enumerated() { group.addTask { (index, await session.eventDetail(id: span.id)) } }
            var found: [(Int, DesktopTimelineEvent)] = []
            for await (index, event) in group { if let event { found.append((index, event)) } }
            return found.sorted { $0.0 < $1.0 }.map(\.1)
        }
        guard !Task.isCancelled else { return }
        withTransaction(Transaction(animation: nil)) { show(EpisodeMoments.build(events)) }
        loading = false
    }

    private func show(_ all: [EpisodeMoment]) {
        let visible = EpisodeMoments.visible(all)
        moments = visible
        follow(playhead); prefetchNeighbours()
        // The change lines fill in a moment later; the screenshot does not wait for them. The core compares the
        // screenshots' OCR text (`app_frame_changes`); the window titles and app names are not news on their own.
        let ids = visible.map(\.id)
        let shots = visible.compactMap { moment in moment.screenshot.map { (moment: moment.id, shot: $0.id) } }
        guard !shots.isEmpty else { changes = [:]; return }
        let ignore = Array(Set(visible.compactMap(\.record).flatMap { [$0.windowTitle, $0.appName] }.filter { !$0.isEmpty }))
        let session = self.session
        Task {
            let byShot = await session.frameChanges(screenshotIDs: shots.map(\.shot), ignore: ignore)
            var computed: [String: String] = [:]
            for pair in shots { if let line = byShot[pair.shot] { computed[pair.moment] = line } }
            if moments.map(\.id) == ids { changes = computed }
        }
    }

    /// The screenshots either side of the selected one, so ↑↓ shows them at once.
    private func prefetchNeighbours() {
        guard let current = moments.firstIndex(where: { $0.id == selected?.id }) else { return }
        for index in [current + 1, current - 1] where moments.indices.contains(index) {
            if let shot = moments[index].screenshot { cache.requestImage(for: shot, maxPixel: 1600) }
        }
    }

    private func follow(_ date: Date) {
        if let ownJump, abs(ownJump.timeIntervalSince(date)) < 0.001 { return }
        ownJump = nil
        guard let index = EpisodeMoments.index(of: date, in: moments) else { return }
        if selectedID != moments[index].id { selectedID = moments[index].id }
    }

    private func select(_ moment: EpisodeMoment, jump: Bool) {
        selectedID = moment.id
        if jump {
            let target = moment.date.addingTimeInterval(0.25)
            ownJump = target
            onJump(target)
        }
    }

    private func step(_ direction: Int) {
        guard let current = moments.firstIndex(where: { $0.id == selected?.id }) else { return }
        let next = min(max(0, current + direction), moments.count - 1)
        select(moments[next], jump: true)
    }
}

/// The selected screenshot large inside the detail: dimmed backdrop, pinch or ⌘-scroll to zoom further, drag to
/// pan, click the backdrop (or Esc / space) to close.
/// A screenshot over the whole window: pinch or double-click to magnify, drag to pan, ←→ to step.
struct ZoomPreview: View {
    let shot: DesktopRecord
    let cache: TimelineMediaCache
    let close: () -> Void
    @ViewState private var scale: CGFloat = 1
    @ViewState private var base: CGFloat = 1
    @ViewState private var offset: CGSize = .zero
    @ViewState private var dragBase: CGSize = .zero

    var body: some View {
        ZStack(alignment: .topTrailing) {
            Rectangle().fill(.black.opacity(0.72)).contentShape(Rectangle()).onTapGesture(perform: close)
            TimelineShotImage(record: shot, cache: cache, maxPixel: 2600) { image in
                Image(nsImage: image).resizable().interpolation(.high).aspectRatio(contentMode: .fit)
                    .clipShape(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous))
                    .shadow(color: .black.opacity(0.35), radius: 30, y: 14)
            } placeholder: {
                ProgressView().controlSize(.small)
            }
            .padding(.horizontal, 36).padding(.top, 52).padding(.bottom, 44)
            .scaleEffect(scale)
            .offset(offset)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .gesture(MagnifyGesture()
                .onChanged { scale = min(6, max(1, base * $0.magnification)) }
                .onEnded { _ in base = scale; if scale == 1 { withAnimation(Motion.snappy) { offset = .zero; dragBase = .zero } } })
            .simultaneousGesture(DragGesture()
                .onChanged { offset = CGSize(width: dragBase.width + $0.translation.width, height: dragBase.height + $0.translation.height) }
                .onEnded { _ in dragBase = offset })
            .onTapGesture(count: 2) { withAnimation(Motion.snappy) { scale = scale > 1 ? 1 : 2; base = scale; if scale == 1 { offset = .zero; dragBase = .zero } } }
            ChromeButton(systemImage: "xmark", help: L("关闭（Esc）"), action: close).padding(.top, 14).padding(.trailing, 16)
            Text(L("双击或捏合放大 · 拖动平移 · ←→ 上一张/下一张 · Esc 关闭")).typography(.caption).foregroundStyle(.white.opacity(0.8))
                .padding(12).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom).allowsHitTesting(false)
        }
        .transition(.opacity)
    }
}

/// One screenshot from the timeline cache, drawn by `content`. A view of its own so that a decode finishing redraws
/// only the views showing that screenshot. The other copy of the screenshot stands in while the one asked for loads.
struct TimelineShotImage<Content: View, Placeholder: View>: View {
    let record: DesktopRecord
    let cache: TimelineMediaCache
    let maxPixel: Int
    @ViewBuilder let content: (NSImage) -> Content
    @ViewBuilder let placeholder: () -> Placeholder
    /// Called when an image first shows (`false` while it is the other copy standing in) and when the asked-for copy arrives.
    var onShown: ((_ sharp: Bool) -> Void)? = nil

    var body: some View {
        let image = cache.image(for: record, maxPixel: maxPixel)
        let ready = cache.hasImage(for: record, maxPixel: maxPixel)
        Group {
            if let image {
                content(image)
                    .onAppear { onShown?(ready) }
                    .onChange(of: ready) { _, now in if now { onShown?(true) } }
            } else { placeholder() }
        }
        // Asks again if the copy was evicted while shown.
        .task(id: "\(record.id)#\(ready)") { if !ready { cache.requestImage(for: record, maxPixel: maxPixel) } }
    }
}

import AppKit
import CandidClient
import CandidLocalization
import DesktopCore
import SwiftUI

enum TimelineMode: Hashable { case episodes, rhythm }

/// The day as a horizontal timeline (docs/design/mockups/timeline-home.html, sizes in
/// docs/design/timeline.md#timeline-sizes). Top to bottom: the day row, at most three things worth a glance,
/// the organized segment under the playhead (its screenshots, the current one, what it was about), and the lanes.
/// Any past day opens here too. The playhead is the single source of "where am I".
struct TimelineHomeView: View {
    @Bindable var session: DesktopSession
    let media: MediaWorkspaceStore?
    @Binding var ambientTint: Color
    /// Set by other pages (library, assistant) to show a moment here.
    @Binding var pendingJump: Date?
    var search: Binding<String> = .constant("")
    var autofocus = true
    var windowVisibility: Bool? = nil
    var openLibrary: (() -> Void)? = nil
    var returnToToday: (() -> Void)? = nil
    var evidenceTime: Date?
    var evidencePreview: ContextReviewEvidenceView?
    /// What organizing made of the day comes through the context channel; without one the page shows the raw day.
    var context: ContextChannel?
    /// Bumped by core job and data changes; the organized day refreshes on it (at most every few seconds).
    var revision = 0

    @ViewState private var mediaSearch = TimelineMediaSearch()
    @ViewState private var searchResult: SearchResult?
    @ViewState private var searchFailed = false
    @ViewState private var searchRetry = 0
    @ViewState private var displayedInput: TimelineInput?
    @ViewState private var promptInput: TimelineInput?
    @ViewState private var navigationTime: Date?
    private let dayContext = TimelineDayContext.shared

    @ViewState private var interactions = AIInteractionTimeline()
    @ViewState private var nativeVisibility = true
    private var timelineVisible: Bool { windowVisibility ?? nativeVisibility }
    @ViewState private var cache: TimelineMediaCache?
    @ViewState private var scene = TimelineScene(events: [], day: Date(), now: Date())
    /// Playhead and visible stretch; read only by the views that draw them, so moving them never re-evaluates this page.
    @ViewState private var cursor = TimelineCursor()
    @ViewState private var followingNow = true
    /// AI lane marks, rebuilt when the day's AI entries or their sources change (not on every frame).
    @ViewState private var promptMarks: [TimelinePromptMark] = []
    /// Bumped whenever the playhead is moved on purpose; the scrubber then brings it into view.
    @ViewState private var revealRequest = 0
    /// The user is dragging, wheeling or pinching the timeline; new data waits until that ends.
    @ViewState private var interacting = false
    @ViewState private var rebuildPending = false
    /// One timeline build at a time, at most about twice a second; changes meanwhile are folded into the next one.
    @ViewState private var sceneScheduler = TimelineSceneScheduler()
    @ViewState private var widgetPublishedAt = Date.distantPast
    @ViewState private var mode: TimelineMode = .episodes
    /// A recording or image opened from its lane, shown over the detail.
    @ViewState private var openedID: String?
    /// An AI instruction opened from the AI lane; shown in place of the stage.
    @ViewState private var openedPrompt: String?
    @ViewState private var playing = false
    @ViewState private var speed: Double = 60
    @ViewState private var confirmingDelete = false
    @ViewState private var deletingActivityID: String?
    @ViewState private var deletingMedia: MediaLibraryRecord?
    @ViewState private var detailStep = 0
    /// A screenshot is shown enlarged inside the open detail.
    @ViewState private var detailZoomed: DesktopRecord?
    @FocusState private var focused: Bool

    private var isToday: Bool { Calendar.current.isDateInToday(session.selectedDate) }
    /// Reads and writes go through the cursor. Inside `body` only child views read it (see `PlayheadEffects`).
    private var playhead: Date {
        get { cursor.playhead }
        nonmutating set { cursor.playhead = newValue }
    }
    @ViewState private var fragmentEditor: FragmentEditModel?
    /// Per-day amounts for the date jumper, kept while the page lives so reopening it is instant.
    @ViewState private var jumper: DateJumperModel?

    private struct TimelineInput: Hashable {
        let day: Date
        let query: String
    }

    private struct SearchResult {
        let input: TimelineInput
        let events: [DesktopTimelineEvent]
        let media: [MediaLibraryRecord]
    }

    private var input: TimelineInput {
        .init(day: Calendar.current.startOfDay(for: session.selectedDate),
              query: search.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines))
    }
    private var searching: Bool { !input.query.isEmpty }
    private var showsScene: Bool { displayedInput == input }
    private var visibleBlocks: [ContextTimelineBlock] {
        !searching && dayContext.date == ContextDates.key(session.selectedDate) ? dayContext.blocks : []
    }

    var body: some View {
        let _ = TimelinePerf.tick(.homeBody)
        timelineBody
        .onReceive(NotificationCenter.default.publisher(for: .candidEditFragment)) { note in
            guard let target = note.object as? FragmentEditTarget else { return }
            if let id = target.mediaID, let episode = scene.episodes.first(where: { $0.mediaID == id.uuidString }) { open(episode); return }
            fragmentEditor = FragmentEditModel(target: target)
        }
        .sheet(item: $fragmentEditor) { model in FragmentEditView(model: model) { fragmentEditor = nil } } // style-exempt: source-attached edit sheet
    }

    private var stageContent: some View {
        VStack(spacing: 0) {
            header.padding(.horizontal, 22).padding(.top, 62).padding(.bottom, 10)
            ZStack(alignment: .top) {
                if let evidencePreview {
                    VStack {
                        evidencePreview
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 22)
                    .zIndex(7)
                } else if !showsScene {
                    emptyState
                } else if let cache { stage(cache) }
                if showsScene, evidencePreview == nil, let openedID, let episode = scene.episodes.first(where: { $0.id == openedID }), episode.kind != .app {
                    mediaDetail(episode).padding(.horizontal, 22).zIndex(5)
                }
                if showsScene, evidencePreview == nil, let openedPrompt {
                    AIPromptDetailView(model: interactions, mark: promptMarks.first { $0.id == openedPrompt }, scene: scene,
                                       position: promptPosition, onStep: stepPrompt, onOpen: openTarget, onClose: { close() })
                        .padding(.horizontal, 22)
                        .transition(.opacity.combined(with: .scale(scale: 0.985)))
                        .zIndex(6)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            .padding(.bottom, 12)
            if showsScene, let cache, !scene.isEmpty || !promptMarks.isEmpty {
                TimelineScrubber(scene: scene, cursor: cursor, playing: $playing, speed: $speed,
                                 followingNow: followingNow, isToday: isToday, cache: cache,
                                 prompts: promptMarks, blocks: searching ? [] : dayContext.curatedMarks,
                                 opened: openedTarget, revealRequest: revealRequest, interacting: $interacting,
                                 onScrub: { followingNow = false },
                                 onReturnToNow: returnToNow, onLocate: locateTarget,
                                 onPeekPrompt: { id in Task { await interactions.loadSource(id) } }, onOpen: openTarget,
                                 contextActions: contextActions, promptActions: promptActions)
                    .padding(.top, 6)
                    .background(Surface.wash.color)
                    .overlay(alignment: .top) { HairlineDivider() }
                    .zIndex(10)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .background {
            if windowVisibility == nil {
                DesktopTimelineVisibility(onChange: { visible in
                    nativeVisibility = visible || QASnapshot.isActive
                    session.setTimelineVisible(nativeVisibility)
                })
                .frame(width: 0, height: 0).allowsHitTesting(false).accessibilityHidden(true)
            }
        }
        .task(id: dayContextKey) {
            guard let context, timelineVisible, !searching else { return }
            await dayContext.load(ContextDates.key(session.selectedDate), channel: context)
        }
        .onChange(of: revision) { _, _ in
            guard let context, timelineVisible, !searching else { return }
            Task { await dayContext.refresh(channel: context) }
        }
    }

    private var dayContextKey: String { "\(ContextDates.key(session.selectedDate))|\(context != nil)|\(timelineVisible)|\(searching)" }

    private var timelineBodyCore: some View {
        AnyView(interactiveContent)
        // The zoomed screenshot is drawn by the root view, above the navigation, so it covers the whole window.
        .preference(key: WindowOverlayKey.self, value: zoomOverlay)
        .onChange(of: interacting) { _, active in if !active && rebuildPending { rebuildPending = false; rebuild() } }
        .onChange(of: timelineVisible) { _, visible in
            sceneScheduler.setVisible(visible)
            if visible { rebuild(); rebuildPromptMarks() } else { playing = false }
        }
        .onDisappear { sceneScheduler.setVisible(false) }
        .onChange(of: input) { _, _ in
            searchResult = nil
            searchFailed = false
            promptMarks = []
            promptInput = nil
            playing = false
            interacting = false
            rebuildPending = false
            close(restoreFocus: false)
            rebuild()
        }
        .onChange(of: pendingJump, initial: true) { _, _ in consumePendingJump() }
        .onChange(of: session.isRecording) { _, _ in requestRebuild() }
        .task(id: mediaSearchToken) { await refreshMediaSearch() }
        .onChange(of: mediaSearch.version) { _, _ in requestRebuild() }
        .onChange(of: session.timelineEvents) { _, _ in if !searching { requestRebuild() } }
        .onChange(of: session.loadedDay) { _, _ in if !searching { requestRebuild() } }
        .onChange(of: mediaRevision) { _, _ in requestRebuild(); Task { await refreshMediaSearch() } }
        .onChange(of: session.selectedDate) { _, _ in
            cache?.reset(); openedID = nil; cursor.viewportReady = false; followingNow = isToday; rebuild()
        }
    }

    /// Split from `timelineBodyCore` so each modifier chain type-checks in reasonable time on older compilers.
    private var timelineBody: some View {
        AnyView(timelineBodyCore)
        .background {
            if showsScene {
                PlayheadEffects(scene: scene, cursor: cursor, openedID: openedID, selectedID: session.selectedID,
                                onSelectSpan: { session.selectedID = $0 },
                                onFocus: { episode in ambientTint = episode.kind == .app ? AppTint.color(for: episode.bundleID) : MediaGlyph.tint(episode.kind) })
            }
        }
        .onChange(of: interactions.entries, initial: true) { _, _ in rebuildPromptMarks() }
        .onChange(of: interactions.sources) { _, _ in rebuildPromptMarks() }
        .task(id: playing) { await playback() }
        // The "now" end of today's timeline moves only while it is on screen and following the present.
        .task(id: [timelineVisible, followingNow, isToday]) { if timelineVisible && followingNow && isToday { await tickClock() } }
        .task(id: media?.records.count ?? -1) { if let media, media.records.isEmpty { await media.refresh() } }
        .confirmCapsule(L("删除这段活动？"), isPresented: $confirmingDelete, message: L("删除这段活动中的全部记录和截图。已导出的副本不受影响。"), action: deleteActivity)
        .confirmCapsule(L("删除这条资料？"), isPresented: Binding(get: { deletingMedia != nil }, set: { if !$0 { deletingMedia = nil } }), message: L("这会删除资料库里的记录和对应的识别结果。"), action: deleteMedia)
    }

    private var zoomOverlay: WindowOverlay? {
        guard let shot = detailZoomed, let cache else { return nil }
        return WindowOverlay(id: shot.id, view: AnyView(ZoomPreview(shot: shot, cache: cache) { detailZoomed = nil }.id(shot.id)))
    }

    /// Library changes already arrive through `media`; the core's change counter only matters while searching.
    private var mediaSearchToken: Bool { timelineVisible && !searching }
    /// A digest of what the timeline shows from the library (ids, titles, notes, transcript size); hashing avoids
    /// building and comparing one string per record on every evaluation of this page.
    private var mediaRevision: Int {
        var hasher = Hasher()
        for record in media?.records ?? [] {
            hasher.combine(record.id); hasher.combine(record.displayTitle); hasher.combine(record.notes); hasher.combine(record.segments.count)
        }
        return hasher.finalize()
    }
    private func refreshMediaSearch() async {
        guard timelineVisible, !searching else { return }
        await mediaSearch.refresh(query: "", media: media)
        requestRebuild()
    }

    private var interactiveContent: some View {
        stageContent
        .focusable().focusEffectDisabled().focused($focused)
        .onKeyPress(.space) {
            guard showsScene else { return .ignored }
            if detailZoomed != nil { detailZoomed = nil } else { playing.toggle() }
            return .handled
        }
        // ↑↓ the previous or next segment, ←→ the previous or next screenshot in it (prompts when one is open).
        .onKeyPress(.upArrow) { stepSegment(-1); return .handled }
        .onKeyPress(.downArrow) { stepSegment(1); return .handled }
        .onKeyPress(.leftArrow) { openedPrompt != nil ? stepPrompt(-1) : (detailStep = -1); return .handled }
        .onKeyPress(.rightArrow) { openedPrompt != nil ? stepPrompt(1) : (detailStep = 1); return .handled }
        .onKeyPress(.escape) {
            if detailZoomed != nil { detailZoomed = nil; return .handled }
            if openedID != nil || openedPrompt != nil { close(); return .handled }
            return .ignored
        }
        .onKeyPress(characters: CharacterSet(charactersIn: "12")) { press in
            mode = [.episodes, .rhythm][Int(press.characters)! - 1]; return .handled
        }
        .onAppear {
            sceneScheduler.setVisible(timelineVisible)
            if cache == nil { cache = TimelineMediaCache(session: session, media: media) }
            if jumper == nil { jumper = DateJumperModel { [session] days in try await session.dayAmounts(days) } }
            if session.isDemo, !interactions.isDemo { interactions = AIInteractionTimeline.demo(now: Date()) }
            rebuild(); consumePendingJump(); if autofocus { focused = true }
        }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard let line = note.object as? String else { return }
            let parts = line.split(separator: " ").map(String.init)
            switch parts.first {
            case "mode": mode = ["episodes": .episodes, "rhythm": .rhythm][parts.last ?? ""] ?? mode
            case "open": break
            case "close": close()
            case "step": stepSegment(Int(parts.last ?? "") ?? 1)
            case "back": jump(to: playhead.addingTimeInterval(-60 * (Double(parts.last ?? "") ?? 30)))
            // Self-test only: the middle of the day's longest organized block, so the detail shows its words.
            case "block":
                if let mark = dayContext.curatedMarks.max(by: { $0.end.timeIntervalSince($0.start) < $1.end.timeIntervalSince($1.start) }) {
                    jump(to: mark.start.addingTimeInterval(mark.end.timeIntervalSince(mark.start) / 2))
                }
            // Self-test only: puts the playhead at a Unix time the way a drag does (no animation).
            case "scrub":
                if let seconds = Double(parts.last ?? "") {
                    if !interacting { interacting = true }
                    followingNow = false; playing = false; playhead = Date(timeIntervalSince1970: seconds)
                }
            case "scrub-end": interacting = false
            case "play": playing = true
            case "pause": playing = false
            default: break
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidAgentConsentChanged)) { _ in
            interactions.clear()
            promptMarks = []
            promptInput = nil
            searchResult = nil
            if searching { displayedInput = nil }
            searchRetry &+= 1
        }
        .task(id: interactionRefreshKey) {
            let key = interactionRefreshKey
            guard key.visible else { return }
            if !key.input.query.isEmpty {
                do { try await Task.sleep(for: .milliseconds(180)) } catch { return }
            }
            var loadedVersion: Int?
            var lastLoad: ContinuousClock.Instant?
            // Woken by the change feed only. Capture and OCR can publish several changes per second: reload at most
            // every 5 seconds, without reloading unchanged pages or cancelling an in-flight paged query.
            for await version in TimelineService.shared.changes() {
                guard loadedVersion != version else { continue }
                if let lastLoad, case let wait = lastLoad + .seconds(5) - ContinuousClock.now, wait > .zero {
                    do { try await Task.sleep(for: wait) } catch { return }
                }
                let current = TimelineService.shared.dataVersion
                lastLoad = ContinuousClock.now
                if key.input.query.isEmpty {
                    await interactions.refresh(day: key.input.day)
                    guard !Task.isCancelled, key.input == input else { return }
                    promptInput = key.input
                    rebuildPromptMarks()
                } else {
                    await readSearch(key.input)
                }
                loadedVersion = current
            }
        }
    }
    private struct InteractionRefreshKey: Hashable {
        var input: TimelineInput
        var visible: Bool
        var retry: Int
    }
    private var interactionRefreshKey: InteractionRefreshKey {
        .init(input: input, visible: timelineVisible, retry: searchRetry)
    }

    private func readSearch(_ requested: TimelineInput) async {
        guard let store = session.store, let interval = Calendar.current.dateInterval(of: .day, for: requested.day) else { return }
        let mediaResults = TimelineMediaSearch()
        do {
            async let activities = store.activities(from: interval.start, to: interval.end, query: requested.query)
            async let prompts: Void = interactions.refresh(day: requested.day, search: requested.query)
            async let files: Void = mediaResults.refresh(query: requested.query, media: media)
            let ((events, _), _, _) = try await (activities, prompts, files)
            guard !Task.isCancelled, requested == input else { return }
            if interactions.error != nil || mediaResults.loadedQuery == nil {
                searchFailed = searchResult == nil
                return
            }
            searchResult = SearchResult(input: requested, events: events, media: mediaResults.items)
            searchFailed = false
            promptInput = requested
            rebuildPromptMarks()
            rebuild()
        } catch {
            guard !Task.isCancelled, requested == input else { return }
            searchFailed = searchResult == nil
        }
    }
    private func tickClock() async {
        while !Task.isCancelled {
            do { try await Task.sleep(for: .seconds(20)) } catch { return }
            if followingNow && isToday && !playing { requestRebuild() }
        }
    }
    private func deleteActivity() {
        if let id = deletingActivityID { session.selectedID = id }
        session.deleteSelected(); deletingActivityID = nil; close()
    }
    private func deleteMedia() {
        if let record = deletingMedia, let media { Task { await media.delete(record) } }
        deletingMedia = nil; close()
    }

    private func mediaRecord(_ episode: TimelineEpisode) -> MediaLibraryRecord? {
        guard let id = episode.mediaID else { return nil }
        return media?.records.first { $0.id.uuidString == id }
            ?? (searching ? searchResult?.media : mediaSearch.items)?.first { $0.id.uuidString == id }
    }

    // MARK: Header

    private var header: some View {
        TimelineDayHeader(date: session.selectedDate, factLine: factLine, showsModes: showsScene && !scene.isEmpty, mode: $mode, jumper: jumper,
                          onShift: shiftDay, onPick: pick(day:), openLibrary: openLibrary, returnToToday: returnToToday)
            .background {
                // ⌘[ ⌘] the previous or next day.
                Button(L("前一天")) { shiftDay(-1) }.keyboardShortcut("[", modifiers: .command).opacity(0).allowsHitTesting(false)
                Button(L("后一天")) { shiftDay(1) }.keyboardShortcut("]", modifiers: .command).opacity(0).allowsHitTesting(false)
            }
    }

    private var factLine: String {
        if !showsScene {
            if searchFailed { return L("资料搜索暂不可用，可重试") }
            return searching ? L("正在搜索「%@」…", input.query) : L("正在读取这一天")
        }
        if scene.isEmpty && promptMarks.isEmpty { return searching ? L("没有匹配「%@」的记录", input.query) : L("还没有记录") }
        var parts: [String] = []
        if !scene.activities.isEmpty {
            parts += [L("记录 %@", scene.recordedSeconds.spokenDuration), L("%@ 个应用", Set(scene.activities.map(\.bundleID)).count)]
        }
        let blocks = visibleBlocks.count
        if blocks > 0 { parts.append(L("%@ 段", blocks)) }
        if !scene.audio.isEmpty { parts.append(L("%@ 段录音", scene.audio.count)) }
        if searching { parts.insert(L("搜索「%@」", input.query), at: 0) }
        return parts.joined(separator: " · ")
    }

    // MARK: Stage

    @ViewBuilder private func stage(_ cache: TimelineMediaCache) -> some View {
        if scene.isEmpty {
            emptyState
        } else {
            ZStack {
                switch mode {
                case .episodes:
                    SegmentDetailHost(scene: scene, blocks: visibleBlocks,
                                      cursor: cursor) { segment in
                        EpisodeDetailView(segment: segment, session: session, cache: cache, cursor: cursor, stepRequest: $detailStep,
                                          zoomed: $detailZoomed, prompts: promptMarks, visible: timelineVisible,
                                          recordings: scene.episodes.filter { $0.kind == .audio && $0.start < segment.end && $0.end > segment.start },
                                          onOpen: openTarget,
                                          onJump: { followingNow = false; playing = false; playhead = $0; revealRequest &+= 1 },
                                          onDelete: { id in playing = false; deletingActivityID = id; confirmingDelete = true })
                    }
                    .background(Palette.canvas, in: RoundedRectangle(cornerRadius: Radius.large, style: .continuous))
                    .clipShape(RoundedRectangle(cornerRadius: Radius.large, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: Radius.large, style: .continuous).strokeBorder(Surface.hairline, lineWidth: Surface.hairlineWidth))
                    .padding(.horizontal, 22)
                    .transition(.opacity)
                case .rhythm:
                    DayRhythmView(scene: scene, cursor: cursor)
                        .transition(.opacity.combined(with: .scale(scale: 0.985)))
                }
            }
            .animation(Motion.spring, value: mode)
            .opacity(openedID == nil && openedPrompt == nil ? 1 : 0)
            .animation(Motion.spring, value: openedID)
            .animation(Motion.spring, value: openedPrompt)
        }
    }

    private var emptyState: some View {
        VStack(spacing: 16) {
            if !showsScene {
                if searchFailed { QuietButton(title: L("重试")) { searchFailed = false; searchRetry &+= 1 } }
                else if session.error != nil && !searching { QuietButton(title: L("重试")) { session.refresh() } }
                else { ProgressView().controlSize(.small).accessibilityLabel(factLine) }
            } else {
                emptyHint
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    @ViewBuilder private var emptyHint: some View {
        Image(systemName: "circle.dotted").typography(.display, .ultraLight).foregroundStyle(.tertiary)
            .symbolEffect(.pulse, options: .repeating, isActive: session.isRecording)
        if searching {
            QuietButton(title: L("清除搜索")) { search.wrappedValue = "" }
        } else if isToday && !session.isRecording && !session.isDemo {
            Button { session.startRecording() } label: {
                Text(L("开始记录")).typography(.headline).padding(.horizontal, 20).frame(height: 34)
                    .background(Capsule().fill(Palette.accent)).foregroundStyle(Palette.onAccent)
            }
            .buttonStyle(.plain)
        }
    }

    // MARK: Detail

    private func detailSurface(_ episode: TimelineEpisode) -> some View {
        RoundedRectangle(cornerRadius: Radius.large, style: .continuous)
            .fill(Palette.canvas)
            .overlay(RoundedRectangle(cornerRadius: Radius.large, style: .continuous).strokeBorder(Surface.hairline, lineWidth: Surface.hairlineWidth))
    }

    private func mediaDetail(_ episode: TimelineEpisode) -> some View {
        ZStack(alignment: .topLeading) {
            detailSurface(episode)
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 12) {
                    MediaGlyph(kind: episode.kind, size: 34)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(episode.title).typography(.section).lineLimit(1)
                        Text("\(episode.appName) · \(episode.start.clockText)\(episode.kind == .audio ? " – " + episode.end.clockText + " · " + episode.duration.spokenDuration : "")")
                            .typography(.secondary).foregroundStyle(.secondary).monospacedDigit()
                    }
                    Spacer()
                    ChromeButton(systemImage: "xmark", help: L("收起（Esc）"), action: { close() })
                }
                .padding(.horizontal, 26).padding(.top, 20).padding(.bottom, 4)
                if let media, let record = mediaRecord(episode) {
                    MediaRecordView(item: media.selected?.id == record.id ? (media.selected ?? record) : record, store: media,
                                    requestDelete: { deletingMedia = record }, showsHeader: false)
                        .id(record.id)
                        .task(id: record.id) { media.selectedID = record.id; await media.loadDetails() }
                } else {
                    Text(L("这条资料暂时读不到，资料库可能未连接。")).foregroundStyle(.secondary).padding(26)
                }
            }
            .transition(.opacity.animation(.easeOut(duration: 0.25).delay(0.12)))
        }
    }

    // MARK: Actions

    /// New data while the user is moving the timeline is merged once they stop, so nothing shifts under the pointer.
    private func requestRebuild() {
        if interacting { rebuildPending = true } else { rebuild() }
    }

    /// Coalesced: while one build runs, further requests only mark it to run once more afterwards.
    private func rebuild() {
        sceneScheduler.request { await rebuildNow() }
    }

    /// Inputs are read here; the scene itself is built off the main thread and applied when ready.
    private func rebuildNow() async {
        guard timelineVisible, !Task.isCancelled else { return }
        let requested = input
        let records: [MediaLibraryRecord]
        let events: [DesktopTimelineEvent]
        if requested.query.isEmpty {
            guard session.loadedDay == requested.day else { return }
            events = session.timelineEvents
            records = mediaSearch.records(query: "", media: media)
        } else {
            guard let searchResult, searchResult.input == requested else { return }
            events = searchResult.events
            records = searchResult.media
        }
        let audio = records.compactMap { record -> TimelineAudioSpan? in
            guard record.kind == .audio, Calendar.current.isDate(record.displayedDate, inSameDayAs: session.selectedDate) else { return nil }
            let length = max(30, record.segments.map(\.endSeconds).max() ?? 60)
            let start = record.displayedDate
            return TimelineAudioSpan(id: record.id.uuidString, start: start, end: start.addingTimeInterval(length), title: record.displayTitle,
                                     speech: record.segments.map { start.addingTimeInterval($0.startSeconds)...start.addingTimeInterval(max($0.startSeconds, $0.endSeconds)) },
                                     lines: record.segments.map { TimelineTranscriptLine(start: start.addingTimeInterval($0.startSeconds),
                                                                                        end: start.addingTimeInterval(max($0.startSeconds, $0.endSeconds)),
                                                                                        speaker: $0.shownSpeaker, text: $0.text) },
                                     source: record.source.label)
        }
        let images = records.compactMap { record -> TimelineImagePin? in
            guard record.kind == .image, Calendar.current.isDate(record.displayedDate, inSameDayAs: session.selectedDate) else { return nil }
            return TimelineImagePin(id: record.id.uuidString, date: record.displayedDate, title: record.displayTitle, source: record.source.label)
        }
        let now = Date()
        let day = requested.day, live = requested.query.isEmpty && session.isRecording && isToday ? now : nil
        TimelinePerf.tick(.sceneBuild)
        let built = await Task.detached(priority: .userInitiated) {
            TimelineScene(events: events, audio: audio, images: images, day: day, now: now, liveUntil: live)
        }.value
        guard timelineVisible, !Task.isCancelled else { return }
        guard requested == input else { return }
        // Publish the scene and the input it belongs to together.
        displayedInput = requested
        // An identical scene is not reassigned, so a refresh that found nothing new redraws nothing.
        if built != scene { scene = built } else { TimelinePerf.tick(.sceneUnchanged) }
        if let evidenceTime {
            followingNow = false
            playhead = min(max(evidenceTime, scene.bounds.lowerBound), scene.bounds.upperBound)
        } else if let navigationTime {
            self.navigationTime = nil
            jump(to: min(max(navigationTime, scene.bounds.lowerBound), scene.bounds.upperBound))
        } else if followingNow {
            playhead = isToday ? min(now, scene.bounds.upperBound) : (scene.activities.last?.end ?? scene.bounds.upperBound)
        } else {
            playhead = min(max(playhead, scene.bounds.lowerBound), scene.bounds.upperBound)
        }
        if let openedID, !scene.episodes.contains(where: { $0.id == openedID }) { self.openedID = nil }
        if !TimelineService.isolated(isDemo: session.isDemo), requested.query.isEmpty,
           now.timeIntervalSince(widgetPublishedAt) > 15 {
            widgetPublishedAt = now
            WidgetPublisher.publish(scene: scene, day: session.selectedDate, isDemo: session.isDemo,
                                    isRecording: session.isRecording, isMicRecording: media?.isRecording ?? false)
        }
    }

    private func contextActions(_ episode: TimelineEpisode) -> AnyView {
        AnyView(EpisodeContextActions(episode: episode, session: session, media: media, resolvedMediaRecord: mediaRecord(episode)) {
            if let record = mediaRecord(episode) { deletingMedia = record }
            else { playing = false; deletingActivityID = episode.latest?.id; confirmingDelete = true }
        })
    }

    // MARK: Lanes

    private func rebuildPromptMarks() {
        guard promptInput == input else { return }
        let marks = TimelinePromptMark.build(entries: interactions.entries, sources: interactions.sources)
        if marks != promptMarks { promptMarks = marks }
    }

    private var openedTarget: TimelineTarget? {
        if let openedPrompt { return .prompt(openedPrompt) }
        return openedID.map(TimelineTarget.episode)
    }

    /// First click on a lane item: the playhead goes there and the stage shows it; nothing opens.
    private func locateTarget(_ target: TimelineTarget) {
        switch target {
        case .episode(let id):
            guard let episode = scene.episodes.first(where: { $0.id == id }) else { return }
            if !episode.contains(playhead) { jump(to: episode.start.addingTimeInterval(1)) }
        case .shot(let spanID):
            guard let span = scene.spans.first(where: { $0.id == spanID }) else { return }
            jump(to: span.start.addingTimeInterval(1))
        case .block(let id):
            guard let block = visibleBlocks.first(where: { $0.id == id }) else { return }
            let start = ContextDates.timestamp(block.start)
            if !(start...ContextDates.timestamp(block.end)).contains(playhead) { jump(to: start.addingTimeInterval(1)) }
        default: openTarget(target)
        }
    }

    private func openTarget(_ target: TimelineTarget) {
        switch target {
        case .episode(let id):
            guard let episode = scene.episodes.first(where: { $0.id == id }) else { return }
            if !episode.contains(playhead) { jump(to: episode.start.addingTimeInterval(1)) }
            open(episode)
        case .shot(let spanID):
            guard let span = scene.spans.first(where: { $0.id == spanID }),
                  let episode = scene.episodes.first(where: { $0.spans.contains(span) || $0.interruptions.contains(span) }) else { return }
            jump(to: span.start.addingTimeInterval(1))
            open(episode, at: span.id)
        case .prompt(let id):
            guard let mark = promptMarks.first(where: { $0.id == id }) else { return }
            // Work stretches open the instruction they belong to.
            let prompt = mark.kind == .work ? (promptMarks.last { $0.kind == .prompt && $0.start <= mark.start } ?? mark) : mark
            jump(to: prompt.start)
            playing = false
            withAnimation(Motion.spring) { openedID = nil; openedPrompt = prompt.id }
            Task { await interactions.open(prompt.id) }
        case .block: locateTarget(target)
        case .cluster: break
        }
    }

    /// Instructions stacked on one lane mark are reached with the detail's ‹ › (or ←→), in time order.
    private var promptPosition: (index: Int, count: Int)? {
        let list = promptMarks.filter { $0.kind != .work }
        return list.firstIndex(where: { $0.id == openedPrompt }).map { ($0 + 1, list.count) }
    }

    private func stepPrompt(_ direction: Int) {
        let list = promptMarks.filter { $0.kind != .work }
        guard let current = list.firstIndex(where: { $0.id == openedPrompt }) else { return }
        let next = current + direction
        guard list.indices.contains(next) else { return }
        openTarget(.prompt(list[next].id))
    }

    private func promptActions(_ mark: TimelinePromptMark) -> AnyView {
        AnyView(Group {
            Button(L("打开详情")) { openTarget(.prompt(mark.id)) }
            Button(L("从这里播放")) { jump(to: mark.start); playing = true }
            Divider() // style-exempt: native context menu separator
            Button(L("复制指令文字")) {
                NSPasteboard.general.clearContents(); NSPasteboard.general.setString(mark.preview ?? "", forType: .string)
            }.disabled((mark.preview ?? "").isEmpty)
            Button(L("复制引用")) {
                let reference = L("AI 指令 · %@\nevent_id: %@", mark.start.ISO8601Format(), mark.id)
                NSPasteboard.general.clearContents(); NSPasteboard.general.setString(reference, forType: .string)
            }
        })
    }

    private func jump(to date: Date) {
        followingNow = false; playing = false
        withAnimation(Motion.snappy) { playhead = date }
        revealRequest &+= 1
    }

    private func returnToNow() {
        playing = false; followingNow = true
        withAnimation(Motion.snappy) { playhead = min(Date(), scene.bounds.upperBound) }
        revealRequest &+= 1
    }

    /// The previous or next segment: organized blocks where there are, app windows elsewhere.
    private func stepSegment(_ direction: Int) {
        let blocks = visibleBlocks
        guard let current = TimelineSegment.at(playhead, blocks: blocks, scene: scene) else { return }
        let probe = direction < 0 ? current.start.addingTimeInterval(-1) : current.end.addingTimeInterval(1)
        guard probe >= scene.bounds.lowerBound, probe <= scene.bounds.upperBound,
              let next = TimelineSegment.at(probe, blocks: blocks, scene: scene), next.id != current.id else { return }
        jump(to: next.start.addingTimeInterval(1))
    }

    private func consumePendingJump() {
        guard let date = pendingJump else { return }
        pendingJump = nil
        if !Calendar.current.isDate(date, inSameDayAs: session.selectedDate) { session.selectedDate = date }
        mode = .episodes
        if showsScene { jump(to: date) }
        else { navigationTime = date }
    }

    /// An app window is always shown by the detail under the day row; a recording or an image opens over it.
    private func open(_ episode: TimelineEpisode, at spanID: String? = nil) {
        playing = false
        if openedPrompt != nil { interactions.close(); openedPrompt = nil }
        if episode.kind == .app {
            if let id = spanID ?? episode.latest?.id { session.selectedID = id }
            withAnimation(Motion.spring) { openedID = nil; mode = .episodes }
            return
        }
        withAnimation(Motion.spring) { openedID = episode.id }
    }

    private func close(restoreFocus: Bool = true) {
        detailZoomed = nil
        if openedPrompt != nil { interactions.close() }
        withAnimation(Motion.spring) { openedID = nil; openedPrompt = nil }
        if restoreFocus { focused = true }
    }

    private func shiftDay(_ days: Int) {
        guard let date = Calendar.current.date(byAdding: .day, value: days, to: session.selectedDate) else { return }
        pick(day: date)
    }

    /// Shows another day (never a future one). Today follows now; another day opens at its end.
    private func pick(day: Date) {
        let today = Date()
        let target = min(day, today)
        guard !Calendar.current.isDate(target, inSameDayAs: session.selectedDate) else { return }
        playing = false
        // Noon of a past day keeps the date stable across time zones and daylight saving; today keeps now.
        session.selectedDate = Calendar.current.isDate(target, inSameDayAs: today) ? today
            : Calendar.current.startOfDay(for: target).addingTimeInterval(12 * 3600)
    }

    /// Replays the day at `speed`× and skips stretches with nothing recorded.
    private func playback() async {
        guard playing else { return }
        followingNow = false
        if playhead >= scene.bounds.upperBound.addingTimeInterval(-60) || (isToday && playhead >= Date().addingTimeInterval(-60)) {
            playhead = scene.activities.first?.start ?? scene.bounds.lowerBound
        }
        var last = Date()
        while playing && !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(33))
            let now = Date(); let elapsed = now.timeIntervalSince(last); last = now
            var next = playhead.addingTimeInterval(elapsed * speed)
            if scene.activity(at: next) == nil, scene.audio(at: next) == nil, let resume = scene.nextActivityStart(after: next) { next = resume }
            let end = isToday ? min(Date(), scene.bounds.upperBound) : scene.bounds.upperBound
            if next >= end { playhead = end; playing = false; break }
            playhead = next
        }
    }
}

/// What follows the playhead without redrawing the page: the ambient tint of the episode under it, and (after a
/// short pause) the selected activity, which loads its detail.
private struct PlayheadEffects: View {
    let scene: TimelineScene
    let cursor: TimelineCursor
    let openedID: String?
    let selectedID: String?
    let onSelectSpan: (String) -> Void
    let onFocus: (TimelineEpisode) -> Void

    var body: some View {
        let playhead = cursor.playhead
        let episode = scene.episodeIndex(at: playhead).map { scene.episodes[$0] }
        let spanID = (scene.activity(at: playhead) ?? episode?.latest)?.id
        Color.clear
            .onChange(of: episode?.id, initial: true) { _, _ in if let episode { onFocus(episode) } }
            .task(id: spanID) {
                guard let spanID, spanID != selectedID else { return }
                try? await Task.sleep(for: .milliseconds(openedID == nil ? 350 : 120))
                guard !Task.isCancelled else { return }
                onSelectSpan(spanID)
            }
            .allowsHitTesting(false).accessibilityHidden(true)
    }
}

/// Picks the segment under the playhead and shows it. Its own view: the playhead moves often (dragging, playback),
/// and only this view is evaluated for it, not the page.
private struct SegmentDetailHost<Content: View>: View {
    let scene: TimelineScene
    let blocks: [ContextTimelineBlock]
    let cursor: TimelineCursor
    @ViewBuilder let content: (TimelineSegment) -> Content

    var body: some View {
        if let segment = TimelineSegment.at(cursor.playhead, blocks: blocks, scene: scene) {
            content(segment).id(segment.id)
        } else {
            Text(L("这段没有可显示的记录")).typography(.body).foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

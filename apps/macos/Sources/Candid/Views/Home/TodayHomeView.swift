import CandidClient
import CandidLocalization
import SwiftUI

/// The vertical Today home. Each activity opens the same detail used by search and evidence links.
struct TodayHomeView: View {
    let session: DesktopSession
    let media: MediaWorkspaceStore
    let model: AIPageModel
    let source: ContextSurfaceSource?
    let visible: Bool
    let next: TodayNavigation.Request?
    let openTimeline: (Date?) -> Void
    let openConversation: (AIConversation?) -> Void
    let openSettings: (String) -> Void
    let openEvidence: (ContextEvidenceRecord) -> Void

    @ViewState private var jumper: DateJumperModel?
    @ViewState private var cache: TimelineMediaCache?
    @ViewState private var activity = TodayActivity()
    @ViewState private var retry = 0
    @ViewState private var focusLoop: ContextLoop?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private let dayContext = TimelineDayContext.shared

    private var date: Date { session.selectedDate }
    private var day: Date { Calendar.current.startOfDay(for: date) }
    private var dateKey: String { ContextDates.key(date) }
    private var isToday: Bool { Calendar.current.isDateInToday(date) }
    private var today: ContextToday? { dayContext.today?.date == dateKey ? dayContext.today : nil }
    private var blocks: [ContextTimelineBlock] { dayContext.date == dateKey ? dayContext.blocks : [] }
    private var scene: TimelineScene? { activity.day == day ? activity.scene : nil }
    private var appointments: [TodayAppointment] {
        TodayAppointment.rows(schedule: today?.schedule ?? [], system: isToday ? model.day : nil)
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: Space.l) {
                    header
                    if dayContext.todayFailed && dayContext.date == dateKey {
                        ContextFeedback(text: L("加载当天内容失败"), actionTitle: L("重试")) { retry &+= 1 }
                    }
                    HStack(alignment: .top, spacing: Space.l) {
                        story.frame(maxWidth: .infinity, alignment: .topLeading)
                        TodaySideColumn(model: model, source: source, appointments: appointments, today: today,
                                        isToday: isToday, focus: next?.item, focusLoop: focusLoop,
                                        contextFailed: dayContext.todayFailed, openConversation: openConversation,
                                        openSettings: openSettings, openEvidence: openEvidence, refresh: refreshContext)
                            .frame(width: 340, alignment: .topLeading)
                    }
                }
                .frame(maxWidth: 1176, alignment: .topLeading)
                .padding(.horizontal, Space.page).padding(.bottom, Space.xl)
                .frame(maxWidth: .infinity)
            }
            .padding(.top, 62)
            .onChange(of: landing, initial: true) { _, landing in
                guard let landing else { return }
                Task { @MainActor in
                    // The destination may appear when its asynchronous read finishes.
                    await Task.yield()
                    withAnimation(reduceMotion ? nil : Motion.snappy) { proxy.scrollTo(landing.row, anchor: .center) }
                }
            }
        }
        .accessibilityIdentifier("candid.today")
        .environment(\.locale, Locale(identifier: Localization.language.rawValue))
        .task(id: next?.id) { await findFocusedLoop() }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard let line = note.object as? String, line.hasPrefix("today activity "),
                  let offset = Int(line.dropFirst("today activity ".count)), offset > 0, offset <= 6 else { return }
            let rows = TodayActivityRow.rows(blocks: blocks, scene: scene)
            if rows.indices.contains(offset - 1) { open(rows[offset - 1]) }
        }
        .onAppear {
            if jumper == nil { jumper = DateJumperModel { try await session.dayAmounts($0) } }
            if cache == nil { cache = TimelineMediaCache(session: session, media: media) }
        }
        .task(id: contextKey) {
            guard visible, let channel = source?.channel else { return }
            await dayContext.load(dateKey, channel: channel, includeToday: true)
        }
        .onChange(of: [source?.revision ?? 0, TimelineService.shared.dataVersion]) { _, _ in
            guard visible else { return }
            Task { await refreshContext() }
        }
        .task(id: AgendaKey(visible: visible, socket: TimelineService.shared.channel?.socketPath)) {
            guard visible else { return }
            await model.refreshSystem()
            if media.records.isEmpty { await media.refresh() }
        }
        .onChange(of: visible, initial: true) { _, shown in activity.setVisible(shown); if shown { updateActivity() } }
        .onDisappear { activity.setVisible(false) }
        .onChange(of: session.loadedDay, initial: true) { _, _ in updateActivity() }
        .onChange(of: session.timelineEvents) { _, _ in updateActivity() }
        .onChange(of: media.records.count) { _, _ in updateActivity() }
    }

    private struct AgendaKey: Equatable {
        let visible: Bool
        let socket: String?
    }

    private var contextKey: String { "\(dateKey)|\(source != nil)|\(visible)|\(source?.previewIdentity ?? -1)|\(retry)" }

    private struct Landing: Equatable {
        let request: UUID
        let row: TodayAnchor
    }

    private var landing: Landing? {
        guard let next, isToday else { return nil }
        let target: TodayAnchor
        if next.item.kind == "meeting" {
            target = appointments.first(where: { $0.matches(next.item) }).map { .appointment($0.id) } ?? .schedule
        } else {
            let loop = today?.waitingOnYou?.first(where: { TodayAnchor.matches($0, next.item) }) ?? focusLoop
            target = loop.map { .loop($0.id) } ?? .waiting
        }
        return Landing(request: next.id, row: target)
    }

    private var header: some View {
        HStack(spacing: Space.s) {
            DayTitle(date: date, jumper: jumper, onShift: { amount in
                if let date = Calendar.current.date(byAdding: .day, value: amount, to: date) { pick(date) }
            }, onPick: pick)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: Space.xs)
            ChipButton(title: L("时间线"), systemImage: "timeline.selection") { openTimeline(nil) }
            ChipButton(title: L("问 AI"), systemImage: "sparkle", emphasized: true) { openConversation(nil) }
        }
    }

    @ViewBuilder private var story: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            if let review = today?.review, !review.isEmpty {
                Text(review).typography(.title).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                if let refs = today?.reviewRefs, !refs.isEmpty, let source {
                    DisclosureRow(L("查看依据")) {
                        ContextEvidenceList(refs: refs, access: source.evidence, openReview: openEvidence)
                    }
                }
            } else if let current = blocks.last(where: { $0.read && $0.main?.isEmpty == false }), let main = current.main {
                Text(main).typography(.title).fixedSize(horizontal: false, vertical: true)
            } else if let scene, scene.recordedSeconds >= 60 {
                let duration = scene.recordedSeconds.spokenDuration
                let apps = scene.appTotals(limit: 2)
                let mostly = apps.reduce(0) { $0 + $1.seconds } > scene.recordedSeconds / 2
                Text(!mostly ? L("在电脑前 %@", duration)
                     : L("在电脑前 %@，大半在 %@", duration, apps.map(\.appName).joined(separator: L(" 和 "))))
                    .typography(.title).fixedSize(horizontal: false, vertical: true)
            }
            stats
            if isToday, let source, source.recordingStarted, source.modelConfigured {
                TodayOrganizingNotice()
            }
            TodayCard(title: isToday ? L("今天的几段") : L("这一天的几段")) {
                activityList
            }
        }
    }

    private var stats: some View {
        let screenSeconds = today?.glance?.screenSeconds ?? Int(scene?.recordedSeconds ?? 0)
        let meetings = appointments.filter { !$0.allDay }.count
        let prompts = today?.glance?.prompts ?? 0
        let mails = today?.glance?.mails ?? 0
        let waiting = today?.waitingOnYouTotal ?? 0
        var items: [TodayStats.Item] = []
        if screenSeconds >= 60 {
            let minutes = Int((Double(screenSeconds) / 60).rounded())
            items.append(.init(value: String(format: "%d:%02d", minutes / 60, minutes % 60), label: L("在电脑前")))
        }
        for (count, label) in [(meetings, L("场会")), (prompts, L("次问 AI")), (mails, L("封邮件")), (waiting, L("件等你"))] where count > 0 {
            items.append(.init(value: String(count), label: label))
        }
        return TodayStats(items: items)
    }

    @ViewBuilder private var activityList: some View {
        let rows = TodayActivityRow.rows(blocks: blocks, scene: scene)
        if rows.isEmpty {
            if activity.day == day {
                Text(L("还没有记录")).typography(.secondary).foregroundStyle(.secondary)
                if isToday && !session.isRecording && !session.isDemo {
                    PrimaryButton(title: L("开始记录")) { session.startRecording() }
                }
                if isToday { OnboardingExampleButton() }
            } else if session.error != nil {
                QuietButton(title: L("重试")) { session.refresh() }
            } else {
                ProgressView().controlSize(.small).accessibilityLabel(L("正在读取这一天"))
            }
        } else {
            ForEach(rows.prefix(6)) { row in
                Button { open(row) } label: {
                    TodayActivityCell(row: row, cache: cache)
                }
                .buttonStyle(.plain)
                if row.id != rows.prefix(6).last?.id { HairlineDivider() }
            }
            if rows.count > 6 {
                QuietButton(title: L("更多")) { openTimeline(nil) }
            }
        }
    }

    private func open(_ row: TodayActivityRow) {
        // A block without screen activity can still open its exact evidence from the published day.
        if row.apps.isEmpty, let ref = today?.activityBlocks?.items.first(where: { $0.id == row.id })?.refs.first,
           let source {
            Task {
                if let record = try? await source.evidence.resolve(ref) { openEvidence(record) }
                else { openTimeline(row.time) }
            }
        } else {
            openTimeline(row.time)
        }
    }

    private func findFocusedLoop() async {
        focusLoop = nil
        guard let next, next.item.kind == "reply", let channel = source?.channel else { return }
        if today?.waitingOnYou?.contains(where: { TodayAnchor.matches($0, next.item) }) == true { return }
        var cursor: String?
        repeat {
            guard let page = try? await channel.read(.loops(owner: .me, cursor: cursor)), !Task.isCancelled else { return }
            if let loop = page.items.first(where: { TodayAnchor.matches($0, next.item) }) {
                focusLoop = loop
                return
            }
            guard cursor != page.nextCursor else { return }
            cursor = page.nextCursor
        } while cursor != nil
    }

    private func pick(_ selected: Date) { session.selectedDate = min(selected, Date()) }

    private func refreshContext() async {
        guard let channel = source?.channel else { return }
        await dayContext.refresh(channel: channel, includeToday: true)
    }

    private func updateActivity() {
        guard visible, session.loadedDay == day else { return }
        activity.update(day: day, session: session, media: media)
    }
}

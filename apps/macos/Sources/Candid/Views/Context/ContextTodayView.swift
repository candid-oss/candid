import CandidClient
import CandidLocalization
import SwiftUI

struct ContextTodayView: View {
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    @Binding var day: Date
    let todayKey: String
    let modelConfigured: Bool?
    let recordingStarted: Bool
    var revision = 0
    var openModel: (() -> Void)?
    var openSources: (() -> Void)?
    var startRecording: (() -> Void)?
    var openReview: ((ContextEvidenceRecord) -> Void)?
    var openAbout: ((String) -> Void)?
    var requestedThread: String?
    var embedded = false
    var previewIdentity: Int?
    var headerAccessory: AnyView?
    var currentDayFallback: AnyView?
    var selectedBlock: Binding<String?> = .constant(nil)
    /// Per-day amounts for the date jumper; without it the jumper still picks days, unshaded.
    var dayAmounts: DateJumperModel.Fetch?

    @ViewState private var result = ContextLoad<ContextDayProjection>()
    @ViewState private var progress = ContextLoad<ContextColdStart>()
    @ViewState private var otherLoops = ContextLoad<ContextPage<ContextLoop>?>()
    @ViewState private var threadID: String?
    @ViewState private var retry = 0
    @ViewState private var progressRetry = 0
    @ViewState private var blockCursor: String?
    @ViewState private var mutation = ContextMutation()
    @ViewState private var jumper: DateJumperModel?

    private var dateKey: String { ContextDates.key(day) }

    var body: some View {
        Group {
            if embedded { readingSurface }
            else {
                ScrollView {
                    readingSurface
                        .padding(.horizontal, Space.page).padding(.bottom, Space.xl)
                }
            }
        }
        .environment(\.locale, Locale(identifier: Localization.language.rawValue))
        .onAppear { if jumper == nil { jumper = DateJumperModel(fetch: dayAmounts ?? { _ in [:] }) } }
        .task(id: dateKey) {
            async let main: Void = reload()
            async let others: Void = reloadOtherLoops()
            _ = await (main, others)
        }
        .onChange(of: dateKey) { threadID = nil; blockCursor = nil; selectedBlock.wrappedValue = nil }
        .onChange(of: blockCursor) { Task { await reload() } }
        .task(id: progressRetry) { await loadProgress() }
        .onChange(of: retry) { Task { await reload() } }
        .onChange(of: revision) {
            Task {
                async let main: Void = refresh()
                async let others: Void = refreshOtherLoops()
                async let state: Void = progress.refresh { try await channel.read(.coldStart) }
                _ = await (main, others, state)
            }
        }
        .onChange(of: requestedThread, initial: true) { _, id in
            if let id { threadID = id }
        }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard ContextPreview.canDriveLive, let line = note.object as? String,
                  line.hasPrefix("context open block "), let page = result.value?.blockPage else { return }
            let block = String(line.dropFirst("context open block ".count))
            if page.items.contains(where: { $0.id == block }) { selectedBlock.wrappedValue = block }
        }
    }

    private var readingSurface: some View {
        VStack(alignment: .leading, spacing: Space.l) {
            header
            if !recordingStarted, let startRecording {
                ContextFeedback(text: L("未开始记录"), actionTitle: L("开始记录"), action: startRecording)
            }
            if modelConfigured == false, let openModel {
                ContextFeedback(text: L("尚未配置模型"), actionTitle: L("设置模型"), action: openModel)
            } else if previewIdentity == nil {
                OrganizationStatusRow { retry += 1; progressRetry += 1 }
            }
            if dateKey == todayKey {
                switch progress.phase {
                case .loading: EmptyView()
                case .loaded(let value): ContextHistoryProgress(progress: value, openSources: openSources)
                case .failed: ContextFeedback(text: L("加载整理进度失败"), actionTitle: L("重试")) { progressRetry += 1 }
                }
            }
            if let threadID {
                ContextThreadDetail(id: threadID, channel: channel, evidence: evidence,
                                    openReview: openReview, revision: revision) { self.threadID = nil }
                    .id(threadID)
            } else {
                dayContent
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // Why unorganized time waits (power, manual) comes from the power gate.
        .task(id: TimelineService.shared.channel?.socketPath) { await BackgroundPower.shared.refresh() }
    }

    private var header: some View {
        HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
            DayTitle(date: day, jumper: jumper, onShift: step,
                     onPick: { picked in day = min(picked, Date()) })
                .accessibilityAddTraits(.isHeader)
            Spacer()
            headerAccessory
        }
    }

    @ViewBuilder private var dayContent: some View {
        switch result.phase {
        case .loading:
            ProgressView().controlSize(.small).accessibilityLabel(L("正在加载今天"))
        case .failed:
            ContextFeedback(text: L("加载当天内容失败"), actionTitle: L("重试")) { retry += 1 }
        case .loaded(.published(let response, let blocks)) where response.date == dateKey:
            publishedDay(response, blocks: blocks)
        case .loaded(.blocks(let date, let page)) where date == dateKey:
            partialDay(page)
        case .loaded:
            ProgressView().controlSize(.small).accessibilityLabel(L("正在加载今天"))
        }
    }

    private func publishedDay(_ response: ContextToday, blocks: ContextPage<ContextBlock>?) -> some View {
        Group {
            let day = ContextDaySections(response, today: todayKey)
            if day.current == nil, day.waitingTotal == 0, day.meetings.isEmpty, day.schedule.isEmpty,
               response.threads.isEmpty, response.changes.isEmpty, day.gaps.isEmpty, response.review == nil,
               blocks?.items.isEmpty != false,
               !(day.isToday && (otherLoops.value ?? nil)?.items.isEmpty == false),
               !day.isToday || progress.value?.state == .complete || modelConfigured == false {
                ContextFeedback(text: L("这天暂无整理结果"))
            }
            if day.isToday {
                glance(day)
            }
            if !response.threads.isEmpty {
                VStack(alignment: .leading, spacing: Space.xs) {
                    SectionHeader(title: L("当天的事"))
                    ForEach(response.threads) { thread in threadButton(thread) }
                }
            }
            if let review = response.review {
                VStack(alignment: .leading, spacing: Space.xs) {
                    SectionHeader(title: L("当天回顾"))
                    Text(review).typography(.body).textSelection(.enabled)
                    if let refs = response.reviewRefs, !refs.isEmpty {
                        DisclosureRow(L("查看依据")) {
                            ContextEvidenceList(refs: refs, access: evidence, openReview: openReview)
                        }
                    }
                }
            }
            if let blocks, !blocks.items.isEmpty || blockCursor != nil { activityBlocks(blocks) }
            if !response.changes.isEmpty { changes(response.changes) }
            if !day.schedule.isEmpty {
                DisclosureRow(L("日程")) { ForEach(day.schedule) { meetingRow($0) } }
            }
            if day.isToday {
                waitingOnOthers
            }
            if day.isToday, !response.threads.isEmpty || day.current != nil {
                DisclosureRow(L("全部进行中的事")) {
                    ContextActiveThreads(channel: channel, revision: revision) { threadID = $0 }
                }
            }
            if !day.gaps.isEmpty {
                DisclosureRow(L("缺口详情")) {
                    ForEach(day.gaps) { gap in
                        ContextGapRow(gap: gap, openSources: openSources)
                    }
                }
            }
        }
    }

    @ViewBuilder private func partialDay(_ page: ContextPage<ContextBlock>) -> some View {
        if dateKey == todayKey, let currentDayFallback { currentDayFallback }
        if page.items.isEmpty {
            if dateKey != todayKey || progress.value?.state == .complete || modelConfigured == false {
                ContextFeedback(text: L("这天暂无整理结果"))
            } else if recordingStarted, progress.value?.state == .notStarted {
                ContextFeedback(text: L("等待整理结果"))
            }
        }
        if !page.items.isEmpty || blockCursor != nil { activityBlocks(page) }
        if dateKey == todayKey {
            DisclosureRow(L("全部进行中的事")) {
                ContextActiveThreads(channel: channel, revision: revision) { threadID = $0 }
            }
        }
    }

    /// Only organized blocks get a row. Time that is recorded but not organized yet has nothing to read, so it is one
    /// line saying how much there is, why it waits, and what would start it.
    private func activityBlocks(_ page: ContextPage<ContextBlock>) -> some View {
        let organized = page.items.filter { $0.main != nil }
        let waiting = page.items.filter { $0.main == nil }
        let power = BackgroundPower.shared
        return VStack(alignment: .leading, spacing: Space.xs) {
            if !organized.isEmpty { SectionHeader(title: L("这一天的活动")) }
            ForEach(organized) { block in blockRow(block) }
            if !waiting.isEmpty {
                let text = Self.unorganizedSummary(waiting, alone: organized.isEmpty, reason: power.reason)
                if ["waiting_power", "waiting_manual"].contains(power.reason ?? "") {
                    ContextFeedback(text: text, actionTitle: L("改为随时整理")) {
                        Task { await power.setPace(.anytime) }
                    }
                } else {
                    ContextFeedback(text: text)
                }
            }
            if blockCursor != nil || page.nextCursor != nil {
                HStack {
                    if blockCursor != nil { QuietButton(title: L("回到第一页")) { blockCursor = nil } }
                    if let next = page.nextCursor { QuietButton(title: L("下一页")) { blockCursor = next } }
                }
            }
        }
    }

    private func blockRow(_ block: ContextBlock) -> some View {
        DisclosureRow(isExpanded: Binding(
            get: { selectedBlock.wrappedValue == block.id },
            set: { selectedBlock.wrappedValue = $0 ? block.id : nil }
        )) {
            if selectedBlock.wrappedValue == block.id {
                ContextEvidenceList(refs: block.refs, access: evidence, openReview: openReview)
            }
        } label: {
            HStack(spacing: Space.xs) {
                Text(ContextDates.timestamp(block.start), format: .dateTime.hour().minute())
                    .typography(.secondary, digits: true).foregroundStyle(.secondary)
                Text(block.main ?? "").typography(.body)
            }
        }
    }

    /// 「已记录 6 小时 12 分钟，还没整理成活动：等待接入电源」, or 「另有 40 分钟还没整理」 under organized rows.
    static func unorganizedSummary(_ blocks: [ContextBlock], alone: Bool, reason: String?) -> String {
        let minutes = max(1, Int(blocks.reduce(Int64(0)) { $0 + max(0, $1.end - $1.start) } / 60_000))
        let duration = TimeInterval(minutes * 60).spokenDuration
        let why = reason.map { L("：%@", BackgroundPower.label($0)) } ?? ""
        return alone ? L("已记录 %@，还没整理成活动", duration) + why : L("另有 %@还没整理", duration) + why
    }

    private func glance(_ day: ContextDaySections) -> some View {
        HStack(alignment: .top, spacing: Space.l) {
            if let current = day.current {
                VStack(alignment: .leading, spacing: Space.xs) {
                    SectionHeader(title: L("此刻"))
                    threadButton(current)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if day.waitingTotal > 0 {
                VStack(alignment: .leading, spacing: Space.xs) {
                    SectionHeader(title: L("等你"))
                    ForEach(day.waiting) { loop in
                        ContextLoopRow(loop: loop, channel: channel, evidence: evidence,
                                       openReview: openReview, drivesTodayQA: true) {
                            await reload(preservingCurrent: true)
                        }
                    }
                    if day.waitingTotal > day.waiting.count {
                        DisclosureRow(L("查看全部 %@ 项", day.waitingTotal)) {
                            ContextLoopList(owner: .me, channel: channel, evidence: evidence, openReview: openReview) {
                                await reload(preservingCurrent: true)
                            }
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if !day.meetings.isEmpty {
                VStack(alignment: .leading, spacing: Space.xs) {
                    SectionHeader(title: L("临近的会"))
                    ForEach(day.meetings) { meetingRow($0) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }

    @ViewBuilder private var waitingOnOthers: some View {
        switch otherLoops.phase {
        case .loaded(let page?) where !page.items.isEmpty:
            DisclosureRow(L("等别人")) {
                ContextLoopList(owner: .other, channel: channel, evidence: evidence, openReview: openReview) {
                    await reloadOtherLoops(preservingCurrent: true)
                }
            }
        case .failed:
            ContextFeedback(text: L("加载承诺失败"), actionTitle: L("重试")) { Task { await reloadOtherLoops() } }
        default:
            EmptyView()
        }
    }

    private func changes(_ rows: [ContextChange]) -> some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            SectionHeader(title: L("新看出的"))
            ForEach(rows) { change in
                HStack(alignment: .firstTextBaseline) {
                    Text(change.summary).typography(.body)
                    Spacer()
                    if let id = change.entries.first, let openAbout {
                        QuietButton(title: L("查看认识")) { openAbout(id) }
                    }
                    if change.canUndo {
                        QuietButton(title: L("撤销")) {
                            Task {
                                await mutation.submit(.undo(changeNote: change.id), via: channel) {
                                    await reload(preservingCurrent: true)
                                }
                            }
                        }
                        .disabled(mutation.saving)
                    }
                }
            }
            if mutation.failed { ContextFeedback(text: L("保存失败，请重试。")) }
        }
    }

    private func meetingRow(_ meeting: ContextSchedule) -> some View {
        VStack(alignment: .leading, spacing: Space.xxs) {
            HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                Text(ContextDates.timestamp(meeting.start), format: .dateTime.hour().minute())
                    .typography(.secondary, digits: true).foregroundStyle(.secondary)
                Text(meeting.title).typography(.body)
            }
            if let briefing = meeting.briefing {
                DisclosureRow(L("会前要点")) { Text(briefing).typography(.body).textSelection(.enabled) }
            }
        }
    }

    private func threadButton(_ thread: ContextThread) -> some View {
        Button { threadID = thread.id } label: {
            HStack(alignment: .top, spacing: Space.xs) {
                VStack(alignment: .leading, spacing: Space.xxs) {
                    Text(thread.title).typography(.headline)
                    if !thread.summary.isEmpty {
                        Text(thread.summary).typography(.secondary).foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.right").typography(.caption).foregroundStyle(.secondary)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func step(_ amount: Int) {
        guard let next = Calendar.current.date(byAdding: .day, value: amount, to: day),
              ContextDates.key(next) <= todayKey else { return }
        day = next
    }

    private func reloadOtherLoops(preservingCurrent: Bool = false) async {
        guard dateKey == todayKey else { otherLoops.clear(); return }
        await otherLoops.load(preservingCurrent: preservingCurrent) { try await channel.readIfPublished(.loops(owner: .other)) }
    }

    private func loadProgress() async {
        await progress.load(preservingCurrent: progress.value != nil) { try await channel.read(.coldStart) }
    }

    private func reload(preservingCurrent: Bool = false) async {
        let key = dateKey
        let cursor = blockCursor
        await result.load(preservingCurrent: preservingCurrent) { try await channel.dayProjection(key, blockCursor: cursor) }
    }

    private func refresh() async {
        let key = dateKey
        let cursor = blockCursor
        let channel = channel
        await result.refresh { try await channel.dayProjection(key, blockCursor: cursor) }
    }

    private func refreshOtherLoops() async {
        guard dateKey == todayKey else { return }
        let channel = channel
        await otherLoops.refresh { try await channel.readIfPublished(.loops(owner: .other)) }
    }
}

struct ContextGapRow: View {
    let gap: ContextGap
    var openSources: (() -> Void)?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
            if let source = gap.source { Text(contextSourceTitle(source)).typography(.headline) }
            Text(ContextDates.timestamp(gap.start), format: .dateTime.hour().minute()).typography(.secondary, digits: true)
            if let end = gap.end {
                Text("–").accessibilityHidden(true)
                Text(ContextDates.timestamp(end), format: .dateTime.hour().minute()).typography(.secondary, digits: true)
            }
            Text(contextGapReason(gap.reasonCode)).typography(.secondary).foregroundStyle(.secondary)
            if gap.needsUserAction == true, let openSources {
                QuietButton(title: L("查看记录设置"), emphasized: true, action: openSources)
            }
        }
    }
}

private struct ContextThreadDetail: View {
    let id: String
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    var openReview: ((ContextEvidenceRecord) -> Void)?
    let revision: Int
    let dismiss: () -> Void
    @ViewState private var result = ContextLoad<ContextThread>()
    @ViewState private var retry = 0

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            QuietButton(title: L("返回当天"), action: dismiss)
            switch result.phase {
            case .loading: ProgressView().controlSize(.small)
            case .failed: ContextFeedback(text: L("加载这件事失败"), actionTitle: L("重试")) { retry += 1 }
            case .loaded(let thread):
                SectionHeader(title: thread.title)
                Text(thread.detail ?? thread.summary).typography(.body).textSelection(.enabled)
                if !thread.refs.isEmpty {
                    DisclosureRow(L("查看依据")) {
                        ContextEvidenceList(refs: thread.refs, access: evidence, openReview: openReview)
                    }
                }
                ForEach(thread.blocks ?? []) { block in
                    HairlineDivider()
                    Text(ContextDates.timestamp(block.start), format: .dateTime.month().day().hour().minute())
                        .typography(.secondary, digits: true).foregroundStyle(.secondary)
                    if let main = block.main { Text(main).typography(.headline) }
                    if !block.refs.isEmpty {
                        DisclosureRow(L("查看依据")) {
                            ContextEvidenceList(refs: block.refs, access: evidence, openReview: openReview)
                        }
                    }
                }
            }
        }
        .task(id: retry) { await result.load { try await channel.read(.workThread(id)) } }
        .onChange(of: revision) { retry += 1 }
    }
}

private struct ContextLoopList: View {
    let owner: ContextOwner
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    var openReview: ((ContextEvidenceRecord) -> Void)?
    var refresh: () async -> Void = {}
    @ViewState private var result = ContextLoad<ContextPage<ContextLoop>>()
    @ViewState private var cursor: String?
    @ViewState private var retry = 0

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            switch result.phase {
            case .loading: ProgressView().controlSize(.small)
            case .failed: ContextFeedback(text: L("加载承诺失败"), actionTitle: L("重试")) { retry += 1 }
            case .loaded(let page):
                if page.items.isEmpty { ContextFeedback(text: L("暂无未完成的承诺")) }
                ForEach(page.items) { loop in
                    ContextLoopRow(loop: loop, channel: channel, evidence: evidence, openReview: openReview) {
                        await read(preservingCurrent: true)
                        await refresh()
                    }
                }
                HStack {
                    if cursor != nil { QuietButton(title: L("回到第一页")) { cursor = nil; retry += 1 } }
                    if let next = page.nextCursor { QuietButton(title: L("下一页")) { cursor = next; retry += 1 } }
                }
            }
        }
        .task(id: retry) { await read() }
    }

    private func read(preservingCurrent: Bool = false) async {
        await result.load(preservingCurrent: preservingCurrent) {
            try await channel.read(.loops(owner: owner, cursor: cursor))
        }
    }
}

private struct ContextActiveThreads: View {
    let channel: ContextChannel
    var revision = 0
    let select: (String) -> Void
    @ViewState private var result = ContextLoad<ContextPage<ContextThread>>()
    @ViewState private var cursor: String?
    @ViewState private var retry = 0

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            switch result.phase {
            case .loading: ProgressView().controlSize(.small)
            case .failed: ContextFeedback(text: L("加载进行中的事失败"), actionTitle: L("重试")) { retry += 1 }
            case .loaded(let page):
                if page.items.isEmpty { ContextFeedback(text: L("暂无进行中的事")) }
                ForEach(page.items) { thread in
                    QuietButton(title: thread.title, emphasized: true) { select(thread.id) }
                }
                HStack {
                    if cursor != nil { QuietButton(title: L("回到第一页")) { cursor = nil; retry += 1 } }
                    if let next = page.nextCursor { QuietButton(title: L("下一页")) { cursor = next; retry += 1 } }
                }
            }
        }
        .task(id: retry) { await result.load { try await channel.read(.workThreads(cursor: cursor)) } }
    }
}

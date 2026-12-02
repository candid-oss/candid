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
    var openCalendar: (() -> Void)?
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

    /// Today, direction B (docs/assets/mockups/today-home.html): the day's story on the left (one sentence, a few
    /// numbers, the blocks), what is planned and what waits on the right. Every line is written for a person:
    /// organized names when they exist, otherwise the window a block spent most time in and its apps.
    private func publishedDay(_ response: ContextToday, blocks: ContextPage<ContextBlock>?) -> some View {
        let day = ContextDaySections(response, today: todayKey)
        return ViewThatFits(in: .horizontal) {
            HStack(alignment: .top, spacing: Space.l) {
                dayStory(response, blocks: blocks, day: day)
                    .frame(minWidth: 460, maxWidth: .infinity, alignment: .topLeading)
                daySide(response, day: day).frame(width: 300)
            }
            VStack(alignment: .leading, spacing: Space.l) {
                dayStory(response, blocks: blocks, day: day)
                daySide(response, day: day)
            }
        }
    }

    private func dayStory(_ response: ContextToday, blocks: ContextPage<ContextBlock>?, day: ContextDaySections) -> some View {
        VStack(alignment: .leading, spacing: Space.m) {
            if let review = response.review {
                Text(review).typography(.title).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                if let refs = response.reviewRefs, !refs.isEmpty {
                    DisclosureRow(L("查看依据")) {
                        ContextEvidenceList(refs: refs, access: evidence, openReview: openReview)
                    }
                }
            } else if let line = Self.heroLine(response.glance, isToday: day.isToday, recording: recordingStarted,
                                               waiting: day.waitingTotal) {
                Text(line).typography(.title).fixedSize(horizontal: false, vertical: true)
            }
            TodayStats(items: Self.stats(response, day: day))
            if let blocks, !blocks.items.isEmpty || blockCursor != nil {
                activityBlocks(blocks, isToday: day.isToday)
            }
            if !response.changes.isEmpty { TodayCard(title: L("新看出的")) { changes(response.changes) } }
            if !day.gaps.isEmpty {
                DisclosureRow(L("没记录到的时段")) {
                    ForEach(day.gaps) { gap in ContextGapRow(gap: gap, openSources: openSources) }
                }
            }
        }
    }

    private func daySide(_ response: ContextToday, day: ContextDaySections) -> some View {
        VStack(alignment: .leading, spacing: Space.m) {
            if let current = day.current {
                TodayCard(title: L("此刻")) { threadButton(current) }
            }
            TodayCard(title: L("日程")) {
                let meetings = (response.nearMeetings ?? []) + day.schedule
                if meetings.isEmpty {
                    Text(L("今天没有日程")).typography(.secondary).foregroundStyle(.secondary)
                    if let openCalendar {
                        QuietButton(title: L("接入日历"), action: openCalendar).offset(x: -9)
                    }
                } else {
                    ForEach(meetings.sorted { $0.start < $1.start }) { meetingRow($0) }
                }
            }
            if day.isToday {
                TodayCard(title: L("等你处理")) {
                    if day.waitingTotal == 0 {
                        Text(L("没有等你处理的事")).typography(.secondary).foregroundStyle(.secondary)
                    }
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
                    waitingOnOthers
                }
            }
            if !response.threads.isEmpty {
                TodayCard(title: L("当天的事")) {
                    ForEach(response.threads) { thread in threadButton(thread) }
                    if day.isToday {
                        DisclosureRow(L("全部进行中的事")) {
                            ContextActiveThreads(channel: channel, revision: revision) { threadID = $0 }
                        }
                    }
                }
            }
        }
    }

    /// 「在电脑前 6 小时 12 分钟，大半在 Ghostty 和 Chrome；有 3 件事等你。」 Nil when there is nothing to say.
    static func heroLine(_ glance: ContextGlance?, isToday: Bool, recording: Bool, waiting: Int) -> String? {
        guard let glance, glance.screenSeconds >= 60 else {
            if isToday && !recording { return L("还没开始记录。") }
            return nil
        }
        let duration = TimeInterval(glance.screenSeconds).spokenDuration
        let names = glance.apps.prefix(2).map(\.name)
        var line = names.isEmpty ? L("在电脑前 %@", duration)
            : L("在电脑前 %@，大半在 %@", duration, names.joined(separator: L(" 和 ")))
        if isToday && waiting > 0 { line += L("；有 %@ 件事等你", waiting) }
        return line + L("。")
    }

    static func stats(_ response: ContextToday, day: ContextDaySections) -> [TodayStats.Item] {
        var items: [TodayStats.Item] = []
        if let glance = response.glance, glance.screenSeconds >= 60 {
            let minutes = glance.screenSeconds / 60
            items.append(.init(value: String(format: "%d:%02d", minutes / 60, minutes % 60), label: L("在电脑前")))
        }
        let meetings = (response.nearMeetings ?? []).count + day.schedule.count
        if meetings > 0 { items.append(.init(value: "\(meetings)", label: L("场会"))) }
        if let glance = response.glance {
            if glance.prompts > 0 { items.append(.init(value: "\(glance.prompts)", label: L("次问 AI"))) }
            if glance.mails > 0 { items.append(.init(value: "\(glance.mails)", label: L("封邮件"))) }
        }
        if day.waitingTotal > 0 { items.append(.init(value: "\(day.waitingTotal)", label: L("件等你"))) }
        return items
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
        if !page.items.isEmpty || blockCursor != nil { activityBlocks(page, isToday: dateKey == todayKey) }
    }

    /// One row per stretch of the day, newest first. Consecutive blocks with the same name read as one row.
    private func activityBlocks(_ page: ContextPage<ContextBlock>, isToday: Bool) -> some View {
        let rows = Self.blockRows(page.items)
        let waiting = page.items.contains { $0.main == nil }
        let power = BackgroundPower.shared
        return TodayCard(title: isToday ? L("今天的几段") : L("这一天的几段")) {
            if waiting {
                if ["waiting_power", "waiting_manual"].contains(power.reason ?? "") {
                    ContextFeedback(text: Self.organizingNote(power.reason), actionTitle: L("改为随时整理")) {
                        Task { await power.setPace(.anytime) }
                    }
                } else {
                    ContextFeedback(text: Self.organizingNote(power.reason))
                }
            }
            ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                if index > 0 { HairlineDivider() }
                blockRow(row)
            }
            if blockCursor != nil || page.nextCursor != nil {
                HStack {
                    if blockCursor != nil { QuietButton(title: L("回到最近")) { blockCursor = nil } }
                    if let next = page.nextCursor { QuietButton(title: L("更多")) { blockCursor = next } }
                }
            }
        }
    }

    /// A row on Today: the blocks it stands for (all of them open the same evidence list), when it started, its name
    /// and its apps.
    struct BlockRow: Identifiable {
        let id: String
        let start: Int64
        let title: String
        let organized: Bool
        let apps: [ContextAppTime]
        let refs: [ContextRef]
    }

    /// Readable rows from blocks: the organized name, else the main window, else the kind of source. Neighbours with
    /// the same name merge, so a run of one-minute blocks in one window is one row.
    static func blockRows(_ blocks: [ContextBlock]) -> [BlockRow] {
        var rows: [BlockRow] = []
        for block in blocks.sorted(by: { $0.start < $1.start }) {
            let title = block.main ?? block.label
                ?? (block.sources ?? []).map(contextSourceTitle).joined(separator: L("、"))
            guard !title.isEmpty else { continue }
            let apps = block.apps ?? []
            if let last = rows.last, last.title == title {
                var seconds: [String: Int] = [:]
                for app in last.apps + apps { seconds[app.name, default: 0] += app.seconds }
                let merged: [ContextAppTime] = seconds.map { ContextAppTime(name: $0.key, seconds: $0.value) }
                    .sorted { (a: ContextAppTime, b: ContextAppTime) -> Bool in
                        a.seconds != b.seconds ? a.seconds > b.seconds : a.name < b.name
                    }
                rows[rows.count - 1] = BlockRow(id: last.id, start: last.start, title: title, organized: last.organized,
                                                apps: Array(merged.prefix(3)), refs: last.refs + block.refs)
            } else {
                rows.append(BlockRow(id: block.id, start: block.start, title: title, organized: block.main != nil,
                                     apps: apps, refs: block.refs))
            }
        }
        return rows.reversed()
    }

    static func organizingNote(_ reason: String?) -> String {
        reason.map { L("还没整理成活动：%@", BackgroundPower.label($0)) } ?? L("还没整理成活动")
    }

    static func appLine(_ apps: [ContextAppTime]) -> String? {
        let parts = apps.filter { $0.seconds >= 60 }.map { L("%@ %@", $0.name, TimeInterval($0.seconds).spokenDuration) }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    private func blockRow(_ row: BlockRow) -> some View {
        DisclosureRow(isExpanded: Binding(
            get: { selectedBlock.wrappedValue == row.id },
            set: { selectedBlock.wrappedValue = $0 ? row.id : nil }
        )) {
            if selectedBlock.wrappedValue == row.id {
                ContextEvidenceList(refs: row.refs, access: evidence, openReview: openReview)
            }
        } label: {
            HStack(alignment: .firstTextBaseline, spacing: Space.s) {
                Text(ContextDates.timestamp(row.start), format: .dateTime.hour().minute())
                    .typography(.secondary, digits: true).foregroundStyle(.secondary)
                    .frame(width: 44, alignment: .leading)
                VStack(alignment: .leading, spacing: Space.xxs) {
                    Text(row.title).typography(.body, .semibold).lineLimit(2)
                    if let apps = Self.appLine(row.apps) {
                        Text(apps).typography(.secondary).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
            }
            .padding(.vertical, Space.xs)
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

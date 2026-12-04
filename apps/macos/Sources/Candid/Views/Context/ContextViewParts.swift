import CandidClient
import CandidLocalization
import SwiftUI

struct ContextFeedback: View {
    let text: String
    var actionTitle: String?
    var action: () -> Void = {}

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
            Text(text).typography(.secondary).foregroundStyle(.secondary)
            if let actionTitle { QuietButton(title: actionTitle, emphasized: true, action: action) }
        }
    }
}

/// Says why Today and About Me stay empty when the chain from records to understanding is not running,
/// with the one action that starts it. Shows nothing while it runs, in the demo, or before settings load.
struct OrganizationStatusRow: View {
    var changed: () -> Void = {}
    @ViewState private var workflows = WorkflowControlModel()
    private let organization = OrganizationControl.shared

    var body: some View {
        Group {
            if organization.enabled == false {
                ContextFeedback(text: L("整理已暂停：仍在记录，但不会生成今天的内容和关于我"), actionTitle: L("继续整理")) {
                    Task { if await organization.setEnabled(true) { changed() } }
                }
            } else if let first = workflows.organizationOff.first {
                let off = workflows.organizationOff.count
                ContextFeedback(text: off == 1 ? L("整理没在运行：%@是关的", Self.title(first))
                                               : L("整理没在运行：%@等 %@ 项是关的", Self.title(first), off),
                                actionTitle: workflows.saving ? L("正在打开…") : L("打开")) {
                    Task { await workflows.enableOrganization(); if workflows.organizationOff.isEmpty { changed() } }
                }
                .disabled(workflows.saving)
            }
            if let error = workflows.error, !workflows.organizationOff.isEmpty {
                InlineMessage(kind: .error, text: error)
            }
        }
        .task(id: TimelineService.shared.channel?.socketPath) {
            guard TimelineService.shared.channel != nil else { return }
            async let setting: Void = organization.refresh()
            await workflows.refresh(includeActivity: false)
            await setting
        }
    }

    static func title(_ id: String) -> String {
        switch id {
        case "screen-excerpt": L("截图摘录")
        case "screen-episodes": L("活动块概括")
        case "item-extract": L("条目抽取")
        case "people-judge": L("人物判断")
        default: id
        }
    }
}

struct ContextHistoryProgress: View {
    let progress: ContextColdStart
    var openSources: (() -> Void)?

    var body: some View {
        switch progress.state {
        case .notStarted, .complete:
            EmptyView()
        case .processingRecent, .preliminary, .backfilling:
            if progress.sources.isEmpty {
                if progress.state == .processingRecent { ContextFeedback(text: L("正在整理近期资料")) }
                if progress.state == .backfilling { ContextFeedback(text: L("正在补早期资料")) }
            } else {
                DisclosureRow(progress.state == .backfilling ? L("正在补早期资料") : L("近期资料进度")) {
                    ForEach(progress.sources) { source in
                        HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                            Text(contextSourceTitle(source.source)).typography(.body)
                            Text(source.total.map { L("已处理 %@ / %@", source.processed, $0) }
                                 ?? L("已处理 %@ 项", source.processed))
                                .typography(.secondary, digits: true).foregroundStyle(.secondary)
                            if let reason = source.reason { Text(contextGapReason(reason)).typography(.secondary) }
                            if source.needsUserAction, let openSources {
                                QuietButton(title: L("查看记录设置"), emphasized: true, action: openSources)
                            }
                        }
                    }
                }
                .typography(.secondary)
            }
        }
    }
}

func contextSourceTitle(_ source: String) -> String {
    switch source {
    case "mail": L("邮件")
    case "calendar": L("日历")
    case "recording", "audio", "speech": L("录音")
    case "screen", "app", "window", "mac.desktop": L("屏幕")
    case "agent", "ai": L("AI 会话")
    case "project_folder": L("项目文件夹")
    case "note": L("自述")
    case "observation": L("观察")
    default: source
    }
}

func contextGapReason(_ reason: String) -> String {
    switch reason {
    case "permission_denied", "waiting_authorization", "waiting_feature_source": L("未授权")
    case "not_recorded", "paused", "asleep": L("未记录")
    case "waiting_power", "waiting_thermal", "waiting_low_power": L("等待电源条件")
    case "offline", "source_offline": L("来源暂时离线")
    case "waiting_model_offline": L("模型离线")
    case "waiting_model": L("等待选择模型")
    case "waiting_organization": L("等待开启自动整理")
    case "waiting_budget", "waiting_global_budget", "waiting_feature_budget", "waiting_model_rate_limit": L("等待额度恢复")
    case "permanent", "unrecoverable", "expired": L("无法补回")
    case "pending", "queued": L("还在处理")
    default: L("资料有缺口")
    }
}

func contextAudienceTitle(_ audience: ContextAudience) -> String {
    switch audience {
    case .onlyMe: L("仅自己")
    case .localAI: L("我的本机 AI")
    case .external: L("允许的外部 AI")
    }
}

struct ContextEvidenceRecord: Equatable, Sendable {
    enum Availability: Equatable, Sendable { case original, retainedExcerpt }
    let ref: ContextRef
    let source: String
    let title: String
    let excerpt: String?
    let time: Date
    let availability: Availability
    var refs: [ContextRef] = []
}

struct ContextEvidenceAccess: Sendable {
    let rechecksOnDataChange: Bool
    private let read: @Sendable (ContextRef) async throws -> ContextEvidenceRecord?

    init(rechecksOnDataChange: Bool = false, read: @escaping @Sendable (ContextRef) async throws -> ContextEvidenceRecord?) {
        self.rechecksOnDataChange = rechecksOnDataChange
        self.read = read
    }

    static func versioned(via channel: ContextChannel) -> Self {
        ContextEvidenceAccess(rechecksOnDataChange: true) { ref in
            guard ref.span == nil || ref.span?.unit != nil else { return nil }
            let response = try await channel.read(.reference(ref))
            guard response.status == .available, let source = response.source, let time = response.time else { return nil }
            let title = response.title ?? contextSourceTitle(source)
            return ContextEvidenceRecord(ref: ref, source: source, title: title,
                                         excerpt: response.excerpt, time: ContextDates.timestamp(time),
                                         availability: .original, refs: response.refs ?? [])
        }
    }

    func resolve(_ ref: ContextRef) async throws -> ContextEvidenceRecord? {
        guard let record = try await read(ref), record.ref == ref else { return nil }
        return record
    }
}

struct ContextEvidenceList: View {
    let refs: [ContextRef]
    let access: ContextEvidenceAccess
    var openReview: ((ContextEvidenceRecord) -> Void)?
    var visited: Set<ContextRef> = []

    private var uniqueRefs: [ContextRef] {
        var seen = visited
        return refs.filter { seen.insert($0).inserted }
    }

    var body: some View {
        if refs.isEmpty {
            ContextFeedback(text: L("暂无可用依据"))
        } else {
            VStack(alignment: .leading, spacing: Space.xs) {
                ForEach(uniqueRefs, id: \.self) { ref in
                    ContextEvidenceRow(ref: ref, access: access, openReview: openReview, visited: visited)
                }
            }
        }
    }
}

private struct ContextEvidenceRow: View {
    let ref: ContextRef
    let access: ContextEvidenceAccess
    let openReview: ((ContextEvidenceRecord) -> Void)?
    let visited: Set<ContextRef>
    @ViewState private var showingSources = false
    @ViewState private var result = ContextLoad<ContextEvidenceRecord?>()
    @ViewState private var retry = 0

    private struct Read: Hashable {
        let reference: ContextRef
        let revision: Int
        let retry: Int
    }

    private var read: Read {
        Read(reference: ref, revision: access.rechecksOnDataChange ? TimelineService.shared.dataVersion : 0, retry: retry)
    }

    var body: some View {
        Group {
            switch result.phase {
            case .loading:
                ProgressView().controlSize(.small).accessibilityLabel(L("正在读取依据"))
            case .loaded(let record):
                if let record {
                    VStack(alignment: .leading, spacing: Space.xxs) {
                        Text(record.title).typography(.headline).fixedSize(horizontal: false, vertical: true)
                        HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                            Text(contextSourceTitle(record.source))
                            Text(record.time, format: .dateTime.month().day().hour().minute())
                                .monospacedDigit()
                        }
                        .typography(.secondary).foregroundStyle(.secondary)
                        if let excerpt = record.excerpt {
                            Text(excerpt).typography(.body).fixedSize(horizontal: false, vertical: true)
                                .textSelection(.enabled)
                        }
                        if record.availability == .retainedExcerpt {
                            Text(L("原件已清理")).typography(.secondary).foregroundStyle(.secondary)
                        }
                        let childRefs = record.refs.filter { !visited.contains($0) && $0 != ref }
                        if !childRefs.isEmpty {
                            DisclosureRow(L("查看依据"), isExpanded: $showingSources) {
                                if showingSources {
                                    AnyView(ContextEvidenceList(refs: childRefs, access: access, openReview: openReview,
                                                                visited: visited.union([ref])))
                                }
                            }
                        }
                        if let openReview, record.refs.isEmpty {
                            QuietButton(title: L("在今天的时间线定位"), emphasized: true) { open(openReview) }
                                .fixedSize()
                                .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
                                    if (ContextPreview.canDriveLive || ContextPreview.shared.canDrive),
                                       note.object as? String == "context open reference " + ref.id { open(openReview) }
                                }
                        }
                    }
                } else {
                    ContextFeedback(text: L("这条来源已不可用"))
                }
            case .failed:
                ContextFeedback(text: L("读取依据失败"), actionTitle: L("重试")) { retry += 1 }
            }
        }
        .task(id: read) { await reload() }
    }

    private func open(_ show: @escaping (ContextEvidenceRecord) -> Void) {
        Task {
            if await reload(), let confirmed = result.value ?? nil { show(confirmed) }
        }
    }

    @discardableResult private func reload() async -> Bool {
        await result.load { try await access.resolve(ref) }
    }
}

extension ContextSamples {
    nonisolated var evidence: ContextEvidenceAccess {
        ContextEvidenceAccess { ref in await self.evidenceRecord(ref) }
    }
}

/// A titled card on Today, in the same outlined frame as settings groups.
struct TodayCard<Content: View>: View {
    let title: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            Text(title).typography(.secondary, .semibold).foregroundStyle(.secondary).accessibilityAddTraits(.isHeader)
            content
        }
        .padding(Space.m)
        .frame(maxWidth: .infinity, alignment: .leading)
        .settingsCard()
    }
}

/// A few numbers for the day (「6:12 在电脑前」「38 次问 AI」); only the ones that are not zero.
struct TodayStats: View {
    struct Item: Hashable { let value: String; let label: String }
    let items: [Item]

    var body: some View {
        if !items.isEmpty {
            HStack(alignment: .firstTextBaseline, spacing: Space.l) {
                ForEach(items, id: \.self) { item in
                    VStack(alignment: .leading, spacing: 0) {
                        Text(item.value).typography(.section, digits: true)
                        Text(item.label).typography(.secondary).foregroundStyle(.secondary)
                    }
                }
            }
            .accessibilityElement(children: .combine)
        }
    }
}

/// A stretch a source could not cover, with the fix when the user can make one.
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

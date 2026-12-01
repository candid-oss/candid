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
    case "recording", "audio": L("录音")
    case "screen": L("屏幕")
    case "agent": L("AI 会话")
    default: source
    }
}

func contextGapReason(_ reason: String) -> String {
    switch reason {
    case "permission_denied", "waiting_authorization", "waiting_feature_source": L("未授权")
    case "not_recorded", "paused", "asleep": L("未记录")
    case "waiting_power", "waiting_thermal", "waiting_low_power": L("等待电源条件")
    case "offline", "source_offline", "waiting_model_offline": L("来源暂时离线")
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
}

struct ContextEvidenceAccess: Sendable {
    let resolve: @Sendable (ContextRef) async throws -> ContextEvidenceRecord?
}

struct ContextEvidenceList: View {
    let refs: [ContextRef]
    let access: ContextEvidenceAccess
    var openReview: ((ContextEvidenceRecord) -> Void)?

    private var uniqueRefs: [ContextRef] {
        var seen: Set<ContextRef> = []
        return refs.filter { seen.insert($0).inserted }
    }

    var body: some View {
        if refs.isEmpty {
            ContextFeedback(text: L("暂无可用依据"))
        } else {
            VStack(alignment: .leading, spacing: Space.xs) {
                ForEach(uniqueRefs, id: \.self) { ref in
                    ContextEvidenceRow(ref: ref, access: access, openReview: openReview)
                }
            }
        }
    }
}

private struct ContextEvidenceRow: View {
    let ref: ContextRef
    let access: ContextEvidenceAccess
    let openReview: ((ContextEvidenceRecord) -> Void)?
    @ViewState private var result = ContextLoad<ContextEvidenceRecord?>()
    @ViewState private var retry = 0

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
                        if let openReview {
                            QuietButton(title: L("在回看中打开"), emphasized: true) { openReview(record) }
                                .fixedSize()
                        }
                    }
                } else {
                    ContextFeedback(text: L("这条来源已不可用"))
                }
            case .failed:
                ContextFeedback(text: L("读取依据失败"), actionTitle: L("重试")) { retry += 1 }
            }
        }
        .task(id: retry) { await result.load { try await access.resolve(ref) } }
    }
}

extension ContextSamples {
    nonisolated var evidence: ContextEvidenceAccess {
        ContextEvidenceAccess { ref in await self.evidenceRecord(ref) }
    }
}

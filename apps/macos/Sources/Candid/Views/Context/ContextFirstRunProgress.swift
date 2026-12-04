import CandidClient
import CandidLocalization
import SwiftUI

/// The first visible entry and the end of the history pass are separate milestones.
struct ContextFirstRunProgress: View {
    let status: FreshStartStatus
    let hasFirstEntry: Bool
    var modelName: ((String) -> String)?
    var openModel: (() -> Void)?
    var openSources: (() -> Void)?
    private let model = FreshStartModel.shared

    var body: some View {
        InlinePanel {
            VStack(alignment: .leading, spacing: Space.s) {
                HStack(alignment: .firstTextBaseline) {
                    Text(title).typography(.headline, digits: true)
                    Spacer()
                    if status.state == .paused {
                        QuietButton(title: L("继续"), emphasized: true) { Task { await model.resume() } }
                            .disabled(model.sending)
                    } else {
                        QuietButton(title: L("暂停")) { Task { await model.pause() } }.disabled(model.sending)
                    }
                }
                if hasFirstEntry {
                    Text(L("第一批认识已写好，可以在下面查看依据。"))
                        .typography(.body)
                } else {
                    Text(L("先整理最近一天。有了依据，第一条认识会先出现在这里，早些时候的记录会接着整理。"))
                        .typography(.body)
                }
                if let fraction {
                    ProgressView(value: fraction).progressViewStyle(.linear).accessibilityLabel(L("整理进度"))
                }
                VStack(alignment: .leading, spacing: Space.xxs) {
                    if status.state == .paused {
                        Text(L("已暂停。继续后接着整理。"))
                    } else {
                        Text(stageLine)
                        if let waiting = status.waiting {
                            ContextFeedback(text: waitingText(waiting), actionTitle: waitingAction(waiting)?.title) {
                                waitingAction(waiting)?.run()
                            }
                        } else if status.remainingMinutes > 0 {
                            Text(L("全部整理预计还要 %@", FreshStartModel.duration(minutes: status.remainingMinutes)))
                        } else {
                            Text(L("处理时间会在有足够进度后显示。"))
                        }
                    }
                }
                .typography(.secondary, digits: true).foregroundStyle(.secondary)
                if let error = model.error { InlineMessage(kind: .error, text: error) }
            }
        }
    }

    private var title: String {
        if status.daysRead == 0 { return L("首次整理") }
        return L("已整理最近 %@ 天", status.daysRead)
    }

    private var fraction: Double? {
        guard status.days > 0 else { return nil }
        let stages = status.stages.filter { $0.total > 0 }
        guard !stages.isEmpty || status.daysRead > 0 else { return nil }
        let stageProgress = stages.map { Double($0.done) / Double($0.total) }
        let measured = stageProgress.isEmpty ? 0 : stageProgress.reduce(0, +) / Double(stageProgress.count)
        return min(1, max(Double(status.daysRead) / Double(status.days), measured))
    }

    private var stageLine: String {
        guard let stage = status.activeStage else { return L("正在检查还有哪些记录需要整理") }
        let action = FreshStartModel.stageTitle(stage.id)
        let role = stage.id == "screen" ? "vision" : "summary"
        if let name = modelName?(role), name != L("自动") {
            return L("%@ · 配置的模型：%@", action, name)
        }
        if role == "summary", let provider = status.provider {
            return L("%@ · 整理服务：%@", action, provider)
        }
        return action
    }

    private func waitingText(_ reason: String) -> String {
        switch reason {
        case "waiting_model_offline", "waiting_authorization", "waiting_model", "waiting_destination",
             "waiting_budget", "waiting_global_budget", "waiting_model_rate_limit":
            FreshStartModel.waitingText(reason)
        case "waiting_feature_source": L("有资料的来源还未授权给整理模型。")
        case "waiting_feature_remote": L("这个整理用途还未允许使用在线模型。")
        case "waiting_organization": L("整理功能已关闭。")
        case "waiting_manual": L("后台处理设为手动，正在等待允许处理。")
        case "waiting_power", "waiting_low_power", "waiting_thermal", "waiting_feature_budget": contextGapReason(reason)
        default: L("有任务在等待，可在诊断中查看原因。")
        }
    }

    private func waitingAction(_ reason: String) -> (title: String, run: () -> Void)? {
        switch reason {
        case "waiting_model_offline", "waiting_authorization", "waiting_model", "waiting_destination",
             "waiting_feature_remote":
            openModel.map { (L("设置模型"), $0) }
        case "waiting_organization", "waiting_manual": openModel.map { (L("查看 AI 设置"), $0) }
        case "waiting_feature_source": openSources.map { (L("查看记录设置"), $0) }
        default: nil
        }
    }
}

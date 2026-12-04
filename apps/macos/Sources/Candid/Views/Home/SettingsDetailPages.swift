import AppKit
import AIProviders
import CandidClient
import CandidLocalization
import SwiftUI

/// Settings → 通用: how Candid looks and how you reach it (appearance, language, shortcuts, the floating ball, system
/// integration).
struct GeneralSettingsPage: View {
    let session: DesktopSession
    let route: String
    @AppStorage(FloatingPreferences.ballKey) private var floating = false

    var body: some View {
        SettingsPage(title: L("通用"), note: L("外观、语言和怎么叫出 Candid。")) {
            SettingsGroup(title: L("外观与语言")) { AppearanceSettings().disabled(session.isDemo) }
            SettingsGroup(title: L("快捷键")) { shortcutRows.disabled(session.isDemo) }
            SettingsGroup(title: L("悬浮球")) {
                SwitchRow(title: L("显示悬浮球"), isOn: $floating).disabled(session.isDemo)
                HairlineDivider()
                FloatingBallShortcutChoice().disabled(session.isDemo)
            }
            AdvancedSection(summary: L("登录时打开、快捷指令、链接、专注模式"), initiallyOpen: route == "shortcuts") {
                SystemIntegrationSettings().disabled(session.isDemo)
            }
        }
    }

    private var shortcutRows: some View {
        let hotkeys = GlobalHotkeys.shared
        return VStack(alignment: .leading, spacing: 0) {
            ForEach(QuickAction.allCases) { action in
                SettingRow(title: action.title, detail: hotkeys.errors[action.rawValue]) {
                    MenuChoice(options: [(UInt32.max, L("关闭"))] + GlobalHotkeys.keys.map { ($0.1, "⇧⌘" + $0.0) },
                               selection: Binding(get: { hotkeys.bindings[action.rawValue]?.key ?? UInt32.max },
                                                  set: { hotkeys.configure(action, key: $0 == UInt32.max ? nil : $0) }))
                    SecondaryButton(title: L("运行")) {
                        NotificationCenter.default.post(name: .candidQuickAction, object: action)
                    }
                }
                HairlineDivider()
            }
            SettingRow(title: L("截取允许的窗口")) {
                SecondaryButton(title: L("运行"), action: session.captureNow).disabled(!session.isRecording)
            }
        }
    }
}

struct DiagnosticsSettingsPage: View {
    let session: DesktopSession
    let route: String
    @ViewState private var workflows = WorkflowControlModel()
    @ViewState private var models = ModelSettingsModel()

    var body: some View {
        SettingsPage(title: L("诊断"), note: L("出问题时看这里：哪一步卡住、花了多少电和钱、组件是否在线。")) {
            SettingsGroup(title: "") {
                if let failure = TimelineService.shared.coreFailure {
                    FoldRow(title: L("核心故障"), initiallyOpen: route == CoreInterruptionView.diagnosticsRoute) {
                        CoreFailureDetails(failure: failure)
                    }
                    HairlineDivider()
                }
                FoldRow(title: L("健康检查"), initiallyOpen: route == "health") {
                    HealthSettingsGroup()
                    DesktopSystemView(session: session)
                }
                HairlineDivider()
                FoldRow(title: L("链路账"), initiallyOpen: route == "ledger") { PipelineLedgerView() }
                HairlineDivider()
                FoldRow(title: L("处理资料"), initiallyOpen: route == "manual") { ManualWorkflowView(workflows: workflows) }
                HairlineDivider()
                FoldRow(title: L("屏幕片段"), initiallyOpen: route == "screen-processing") { ScreenProcessingView(showsHeading: false) }
                HairlineDivider()
                FoldRow(title: L("技能运行记录"), initiallyOpen: route == "runs") { AutomationRunsView() }
                HairlineDivider()
                FoldRow(title: L("用量与能耗"), initiallyOpen: route == "usage") {
                    BackgroundEnergyLine()
                    ModelUsageView(model: models)
                }
                HairlineDivider()
                FoldRow(title: L("组件与语音服务"), initiallyOpen: route == "components") {
                    ComponentsSettingsView(isDemo: session.isDemo)
                }
                HairlineDivider()
                SettingRow(title: L("日志")) {
                    QuietButton(title: L("在控制台中打开")) {
                        NSWorkspace.shared.openApplication(at: URL(fileURLWithPath: "/System/Applications/Utilities/Console.app"),
                                                         configuration: NSWorkspace.OpenConfiguration())
                    }
                    .disabled(session.isDemo)
                }
            }
        }
    }
}

private struct CoreFailureDetails: View {
    let failure: CoreSupervisor.Failure
    private let timeline = TimelineService.shared

    var body: some View {
        FunctionProblemView(title: CoreInterruptionView.title, available: CoreInterruptionView.available,
                            next: CoreInterruptionView.nextStep(failure),
                            actionTitle: failure.retryAt == nil && !timeline.coreRetryRequested ? L("重试核心") : nil,
                            action: timeline.retryCore)
        Text(failure.reason).typography(.caption).foregroundStyle(.secondary)
            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            .padding(.top, Space.xs)
            .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
                if QASnapshot.isActive, note.object as? String == "core retry" { timeline.retryCore() }
            }
    }
}

struct PrivacySettingsPage: View {
    let isDemo: Bool
    let route: String
    @ViewState private var workflows = WorkflowControlModel()
    @ViewState private var automation = AutomationModel()

    var body: some View {
        SettingsPage(title: L("隐私与访问"), note: L("哪些内容可以发给在线模型。外部 AI 工具能读什么，在「连接」里管理。")) {
            if !isDemo && TimelineService.shared.coreFailure != nil {
                CoreInterruptionView()
            } else {
                AIDataPermissionsView(workflows: workflows, automation: automation)
                    .disabled(isDemo)
                    .task(id: TimelineService.shared.channel?.socketPath) {
                        await workflows.refresh(includeActivity: false)
                        await automation.refresh(includeRuns: false)
                    }
            }
        }
    }
}

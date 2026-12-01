import AppKit
import AIProviders
import CandidLocalization
import SwiftUI

struct AdvancedSettingsPage: View {
    let session: DesktopSession
    let route: String
    @ViewState private var workflows = WorkflowControlModel()
    @ViewState private var models = ModelSettingsModel()
    @ViewState private var connectors: ConnectorsModel?
    @ViewState private var addingSource = false
    @ViewState private var selectedRole: ModelRoleInfo?
    @ViewState private var opensPrompt = false

    var body: some View {
        SettingsPage(title: L("高级")) {
            VStack(alignment: .leading, spacing: 0) {
                if route == "model-pricing" { pricing }
                FoldRow(title: L("模型"), initiallyOpen: route == "models") {
                    ModelSourcesView(model: models, addingSource: $addingSource)
                    NetworkProxyRow()
                    SettingsGroup(title: L("按任务指定模型")) {
                        taskModel("vision", L("读截图"))
                        taskModel("summary", L("整理与认识"))
                        taskModel("agent_chat", L("对话与写作"))
                        taskModel("asr", L("转写"))
                        taskModel("diarization", L("说话人"))
                    }
                }
                HairlineDivider()
                if route != "model-pricing" { pricing; HairlineDivider() }
                FoldRow(title: L("整理细节"), initiallyOpen: route == "recognition") {
                    if let error = workflows.error { InlineMessage(kind: .error, text: error) }
                    WorkflowSettingsView(model: workflows, models: models, recognition: session.recognition, openRole: showRole)
                        .task(id: TimelineService.shared.channel?.socketPath) { await workflows.refresh(includeActivity: false) }
                }
                HairlineDivider()
                FoldRow(title: L("采集细节"), initiallyOpen: route == "sampling" || route == "windows") {
                    CaptureDetailSettings(session: session)
                    SettingsGroup(title: L("窗口与会话")) { WindowSourceConnections(session: session).disabled(session.isDemo) }
                    if let connectors { BrowserConnectorPane(model: connectors) }
                }
                HairlineDivider()
                FoldRow(title: L("邮件规则"), initiallyOpen: route == "mail-rules") {
                    if let connectors {
                        MailRulesPanel(model: connectors)
                            .task { await connectors.refresh(); await connectors.loadScope() }
                    }
                }
                HairlineDivider()
                FoldRow(title: L("语音"), initiallyOpen: route == "people") {
                    taskModel("asr", L("转写"))
                    taskModel("diarization", L("说话人"))
                    VoiceLibraryView()
                }
                HairlineDivider()
                FoldRow(title: L("外观"), initiallyOpen: route == "appearance") { AppearanceSettings().disabled(session.isDemo) }
                HairlineDivider()
                FoldRow(title: L("快捷键与系统集成"), initiallyOpen: route == "shortcuts") {
                    shortcutRows.disabled(session.isDemo)
                    SystemIntegrationSettings().disabled(session.isDemo)
                }
                HairlineDivider()
                FoldRow(title: L("技能"), initiallyOpen: route == "skills") {
                    SkillSettingsView(isDemo: session.isDemo, openRole: showRole)
                }
            }
            if let error = models.error { InlineMessage(kind: .error, text: error) }
        }
        .task { if connectors == nil { connectors = ConnectorsModel(demo: session.isDemo); await connectors?.refresh() } }
        .onReceive(NotificationCenter.default.publisher(for: ModelSettingsModel.configChanged)) { _ in models.reload() }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard let line = note.object as? String else { return }
            if line == "modeladd" { addingSource = true }
            if line.hasPrefix("modelprompt ") { opensPrompt = true; selectedRole = ModelRoleInfo.info(String(line.dropFirst(12))) }
        }
        .sheet(item: $selectedRole) { info in // style-exempt: focused editor on top of settings
            AIWorkspaceSheet(title: info.title) {
                if let error = models.error { InlineMessage(kind: .error, text: error) }
                ModelRoleEditor(model: models, info: info, promptOpen: opensPrompt).disabled(session.isDemo)
            }
        }
    }

    private var pricing: some View {
        FoldRow(title: L("模型报价与上下文"), initiallyOpen: route == "model-pricing") {
            ModelPricingSettings(models: models, isDemo: session.isDemo, showsDemoEditor: route == "model-pricing")
        }
    }

    private func showRole(_ id: String) {
        opensPrompt = false
        selectedRole = ModelRoleInfo.info(id)
    }

    private func taskModel(_ id: String, _ title: String) -> some View {
        SettingRow(title: title, detail: models.taskModelLabel(id)) {
            QuietButton(title: L("管理")) {
                opensPrompt = false
                if var info = ModelRoleInfo.info(id) {
                    info.title = title
                    selectedRole = info
                }
            }
            .accessibilityLabel(L("管理 %@", title))
            if models.config.assignment(id)?.model != nil || models.config.assignment(id)?.engine != nil {
                QuietButton(title: L("自动")) { models.useAutomaticModel(for: id) }.disabled(session.isDemo)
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
            }
            SettingRow(title: L("截取允许的窗口")) {
                SecondaryButton(title: L("运行"), action: session.captureNow).disabled(!session.isRecording)
            }
        }
    }
}

struct DiagnosticsSettingsPage: View {
    let session: DesktopSession
    var deviceSettings: AnyView?
    let route: String
    @ViewState private var workflows = WorkflowControlModel()
    @ViewState private var models = ModelSettingsModel()

    var body: some View {
        SettingsPage(title: L("诊断")) {
            VStack(alignment: .leading, spacing: 0) {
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
                FoldRow(title: L("组件与语音服务"), initiallyOpen: route == "components" || route == "console") {
                    ComponentsSettingsView(isDemo: session.isDemo)
                    if let deviceSettings { deviceSettings }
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

struct PrivacySettingsPage: View {
    let isDemo: Bool
    let route: String
    @ViewState private var workflows = WorkflowControlModel()
    @ViewState private var automation = AutomationModel()

    var body: some View {
        SettingsPage(title: L("隐私与访问")) {
            TimelineAccessView(isDemo: isDemo, embedded: true)
            FoldRow(title: L("发给模型服务的内容"), initiallyOpen: route == "permissions") {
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

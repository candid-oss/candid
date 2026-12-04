import AIProviders
import CandidLocalization
import DesktopCore
import SwiftUI

/// Settings → AI: every model setting in one page. Services on top (local and online, set up in place), then which
/// model does each job, then organizing and spending. Prompts, fallbacks and the rest fold into the page's 高级.
struct AIFunctionSettingsView: View {
    static let open = Notification.Name("Candid.openAIFunctionSettings")
    /// Older routes that now land inside this page's 高级.
    static let advancedRoutes: Set<String> = ["recognition", "people", "skills"]

    @ViewState private var models: ModelSettingsModel
    @ViewState private var budget = ModelBudgetModel()
    @ViewState private var workflows = WorkflowControlModel()
    @ViewState private var selectedRole: ModelRoleInfo?
    @ViewState private var opensPrompt = false
    private let organization = OrganizationControl.shared
    var isDemo: Bool
    var route = "ai"
    var recognition: DesktopRecognitionSession?
    private let refreshOnAppear: Bool

    init(models: ModelSettingsModel = ModelSettingsModel(), refreshOnAppear: Bool = true, isDemo: Bool = false,
         route: String = "ai", recognition: DesktopRecognitionSession? = nil) {
        _models = ViewState(initialValue: models)
        self.isDemo = isDemo
        self.route = route
        self.recognition = recognition
        self.refreshOnAppear = refreshOnAppear
    }

    var body: some View {
        SettingsPage(title: "AI", note: L("先连上模型服务，再给每件事选一个模型。所有模型设置都在这一页。")) {
            if !isDemo { CoreInterruptionView() }
            modelConfigurationProblem
            ProviderCards(model: models, isDemo: isDemo, probesOnAppear: refreshOnAppear)
            SettingsGroup(title: L("用在哪")) {
                TaskModelRow(model: models, role: "vision", title: L("读截图"),
                             detail: L("把截图整理成文字"), destination: screenshotDestination, chosen: allowRemote)
                HairlineDivider()
                TaskModelRow(model: models, role: "summary", title: L("整理与认识"),
                             detail: L("活动、待办和人物；「今天」和「关于我」靠它"),
                             destination: organizationDestination, chosen: allowRemote)
                HairlineDivider()
                TaskModelRow(model: models, role: "agent_chat", title: L("对话与写作"),
                             detail: L("回答问题、起草回复；需要支持工具调用"),
                             destination: AIDataDestination.label(AIDataDestination.provider(in: models.config, roles: ["agent_chat"])),
                             chosen: allowRemote)
            }
            .disabled(isDemo)
            SpeechSettingsView(isDemo: isDemo, workflows: workflows)
            SettingsGroup(title: L("整理与花费")) {
                organizationSetting
                if organization.enabled == true { OrganizationStatusRow() }
                HairlineDivider()
                ModelBudgetSettings(model: budget, isDemo: isDemo)
                HairlineDivider()
                SettingRow(title: L("今天"), detail: nil) { BackgroundEnergyLine(cost: cost) }
            }
            BackgroundPaceSettings(showsEnergy: false).disabled(isDemo)
            AdvancedSection(summary: L("网络、提示词与回退、整理细节、声纹库、技能"),
                            initiallyOpen: Self.advancedRoutes.contains(route)) {
                SettingsGroup(title: L("网络")) { NetworkProxyRow() }
                SettingsGroup(title: L("提示词与回退")) { roleRows }
                if let error = workflows.error, TimelineService.shared.coreFailure == nil {
                    FunctionProblemView(title: L("整理设置操作未完成"), available: L("仍可记录和回看已有资料。"),
                                        actionTitle: L("重新读取")) { Task { await workflows.refresh(includeActivity: false) } }.help(error)
                }
                WorkflowSettingsView(model: workflows, models: models, recognition: recognition, openRole: showRole)
                SettingsGroup(title: L("声纹库")) { VoiceLibraryView() }
                SkillSettingsView(isDemo: isDemo, openRole: showRole)
            }
        }
        .task(id: TimelineService.shared.channel?.socketPath) {
            guard refreshOnAppear else { return }
            async let setting: Void = organization.refresh()
            async let flows: Void = workflows.refresh(includeActivity: false)
            await models.loadUsage(days: 1)
            await setting
            await flows
        }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard let command = note.object as? String else { return }
            if command.hasPrefix("modelprompt ") { opensPrompt = true; selectedRole = ModelRoleInfo.info(String(command.dropFirst(12))) }
            guard isDemo, QASnapshot.isActive, command == "organization on" || command == "organization off" else { return }
            Task { await organization.setEnabled(command == "organization on") }
        }
        .onReceive(NotificationCenter.default.publisher(for: ModelSettingsModel.configChanged)) { _ in
            models.reload()
            guard refreshOnAppear, !isDemo else { return }
            Task {
                try? await AIRuntime.shared.syncCore()
                await workflows.refresh(includeActivity: false)
            }
        }
        .sheet(item: $selectedRole) { info in // style-exempt: focused prompt editor on top of settings
            AIWorkspaceSheet(title: info.title) {
                modelConfigurationProblem
                ModelRoleEditor(model: models, info: info, promptOpen: opensPrompt).disabled(isDemo)
            }
        }
    }

    @ViewBuilder private var modelConfigurationProblem: some View {
        if let error = models.error {
            FunctionProblemView(title: L("模型设置操作未完成"), available: L("仍可记录和回看已有资料。"),
                                actionTitle: L("重新读取")) { models.error = nil; models.reload() }.help(error)
        }
    }

    private var screenshotDestination: String {
        let provider = AIDataDestination.provider(in: models.config, roles: ["vision"])
        let excerpt = timelineDestination("screen-excerpt", provider: provider, kind: "mac.desktop")
        guard recognition != nil, provider != nil else { return excerpt }
        return [L("屏幕摘录 · %@", excerpt), L("手动整理截图 · %@", AIDataDestination.label(provider))].joined(separator: "\n")
    }

    private var organizationDestination: String {
        let summary = AIDataDestination.provider(in: models.config, roles: ["summary"])
        let episodes = AIDataDestination.provider(in: models.config, roles: ["episode", "summary", "title"])
        let recognition = organization.enabled == false ? L("已关闭") :
            timelineDestination(nil, provider: summary)
        return [L("认识 · %@", recognition), L("活动块 · %@", timelineDestination("screen-episodes", provider: episodes, kind: "mac.desktop"))]
            .joined(separator: "\n")
    }

    private func timelineDestination(_ feature: String?, provider: AIProvider?, kind: String? = nil) -> String {
        let policy = feature.flatMap { workflows.featureSettings.items[$0] }
        if policy?.enabled == false { return L("已关闭") }
        guard let provider, !AIDataDestination.isLocal(provider) else {
            return AIDataDestination.label(provider)
        }
        if policy?.allow_remote == false { return AIDataDestination.label(provider, allowRemote: false) }
        if feature == nil, !provider.baseURL.hasPrefix("https://") { return L("远程认识模型需要 HTTPS 地址") }
        if provider.destination == .onDevice { return AIDataDestination.label(provider) }
        guard workflows.destinationPoliciesLoaded else { return L("去向：等待读取权限") }
        let sources = AIDataDestination.timelineScope(workflows, selected: policy?.sources ?? ["*"], kind: kind)
        return AIDataDestination.label(provider, approvedSources: sources)
    }

    /// Choosing a model on another machine for a job is the consent for that job's content to go there.
    private func allowRemote(_ role: String, _ provider: AIProvider?) {
        guard let provider, !AIDataDestination.isLocal(provider), provider.destination != .onDevice else { return }
        Task { await workflows.allowRemote(forRole: role) }
    }

    private var roleRows: some View {
        let roles: [(String, String)] = [("vision", L("读截图")), ("summary", L("整理与认识")), ("agent_chat", L("对话与写作")),
                                         ("title", L("标题")), ("episode", L("活动块"))]
        return ForEach(Array(roles.enumerated()), id: \.element.0) { index, role in
            if index > 0 { HairlineDivider() }
            SettingRow(title: role.1, detail: models.taskModelLabel(role.0)) {
                QuietButton(title: L("提示词与回退")) {
                    opensPrompt = false
                    if var info = ModelRoleInfo.info(role.0) { info.title = role.1; selectedRole = info }
                }
                .accessibilityLabel(L("管理 %@", role.1))
            }
        }
    }

    private func showRole(_ id: String) {
        opensPrompt = false
        selectedRole = ModelRoleInfo.info(id)
    }

    @ViewBuilder private var organizationSetting: some View {
        let title = L("让 Candid 整理")
        let detail = L("把记录整理成「今天」和「关于我」。关闭后照常记录，等你再打开。")
        if let confirmed = organization.enabled {
            SwitchRow(title: title, detail: detail, isOn: Binding(
                get: { organization.enabled ?? confirmed },
                set: { enabled in
                    Task {
                        // One switch for the whole chain: turning it on also turns on the steps older libraries kept off.
                        if await organization.setEnabled(enabled), enabled, !workflows.organizationOff.isEmpty {
                            await workflows.enableOrganization()
                        }
                    }
                }
            ))
            .disabled(organization.busy)
            .accessibilityIdentifier("candid.settings.organization")
        } else {
            SettingRow(title: title, detail: detail) {
                if organization.busy {
                    ProgressView().controlSize(.small)
                } else {
                    QuietButton(title: L("重试")) { Task { await organization.refresh() } }
                }
            }
        }
        if let problem = organization.problem, TimelineService.shared.coreFailure == nil {
            FunctionProblemView(title: L("整理状态暂时无法更新"), available: L("仍可记录和回看已有资料。"),
                                actionTitle: organization.enabled != nil ? L("重新读取") : nil) {
                Task { await organization.refresh() }
            }.help(problem)
        }
    }

    private var cost: String {
        let totals = UsageSummary.totals(models.calls)
        let money = totals.reportedCost.merging(totals.estimatedCost, uniquingKeysWith: +)
        let known = money.keys.sorted().map { currency in
            (money[currency] ?? 0).formatted(.currency(code: currency).precision(.fractionLength(2...4)))
        }.joined(separator: " · ")
        if totals.unknownCostCalls > 0 {
            return known.isEmpty ? L("费用未知") : L("%@（部分费用未知）", known)
        }
        if known.isEmpty { return L("没有费用记录") }
        return totals.estimatedCost.isEmpty ? known : L("%@（含估算）", known)
    }
}

/// One job and the model that does it, chosen from a menu of the models that can do it.
struct TaskModelRow: View {
    let model: ModelSettingsModel
    let role: String
    let title: String
    var detail: String?
    var destination: String
    /// Called after the user picks a model, with the service it runs on.
    var chosen: (String, AIProvider?) -> Void = { _, _ in }

    private var info: ModelRoleInfo? { ModelRoleInfo.info(role) }
    private var assignment: RoleAssignment? { model.config.assignment(role) }

    var body: some View {
        SettingRow(title: title, detail: [detail, destination].compactMap { $0 }.joined(separator: "\n")) {
            if let info { menu(info) }
        }
    }

    private var current: String {
        if let ref = assignment?.model { return model.config.model(ref)?.displayName ?? ref.modelID }
        if let info, let engine = model.builtinEngine(for: info) { return engine.title }
        return L("未选择")
    }

    private func menu(_ info: ModelRoleInfo) -> some View {
        let providers = model.config.providers.filter(\.enabled)
        return Menu {
            if ModelSettingsModel.quickRoles.contains(role) {
                Button(L("自动选择")) { model.useAutomaticModel(for: role) }
            } else if info.engines.isEmpty {
                Button(L("不使用")) { model.assign(role: role, to: nil) }
            }
            ForEach(info.engines) { engine in
                Button { model.useEngine(role: role, engine) } label: {
                    check(engine.title, assignment?.model == nil && model.builtinEngine(for: info)?.id == engine.id)
                }
            }
            ForEach(providers) { provider in
                let options = model.config.models(of: provider.providerID).filter {
                    RoleModelMatch.reason($0, role: info, provider: provider) == nil && $0.modalities.contains("text")
                }
                if !options.isEmpty {
                    Section(provider.name) {
                        ForEach(options) { option in
                            Button {
                                model.assign(role: role, to: option.ref)
                                chosen(role, provider)
                            } label: { check(option.displayName ?? option.modelID, assignment?.model == option.ref) }
                        }
                    }
                }
            }
        } label: {
            MenuCapsuleLabel(title: current)
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        .accessibilityLabel(L("%@使用的模型", title))
        .accessibilityValue(current)
    }

    @ViewBuilder private func check(_ title: String, _ selected: Bool) -> some View {
        if selected { Label(title, systemImage: "checkmark") } else { Text(title) }
    }
}

/// The same one-step setup in first run. Settings uses the provider cards on the AI page.
struct ModelServiceSetup: View {
    let models: ModelSettingsModel
    let isDemo: Bool
    var connectingChanged: (Bool) -> Void = { _ in }
    var setupChanged: (Bool) -> Void = { _ in }
    @ViewState private var presetID = "siliconflow"
    @ViewState private var key = ""
    @ViewState private var connecting = false

    private var presets: [ProviderPreset] { ProviderPreset.all.filter { $0.id != "custom" && $0.id != "vllm" } }
    private var preset: ProviderPreset { presets.first { $0.id == presetID } ?? presets[0] }
    private var ready: [AIProvider] {
        models.config.providers.filter { provider in
            provider.enabled && models.config.models(of: provider.providerID).contains { $0.modalities.contains("text") } &&
            (provider.secretRef == nil || models.keyPresent.contains(provider.providerID))
        }
    }

    var body: some View {
        SettingsGroup(title: L("模型服务")) {
            if !ready.isEmpty {
                SettingRow(title: L("已连接"), detail: ready.map(\.name).joined(separator: " · ")) { EmptyView() }
            }
            SettingRow(title: L("服务商"), detail: preset.hint) {
                MenuChoice(options: presets.map { ($0.id, $0.name) }, selection: $presetID)
            }
            if preset.needsKey {
                QuietField(title: L("API 密钥"), text: $key,
                           placeholder: L("仅保存在钥匙串"), secure: true)
            }
            if let error = models.error { InlineMessage(kind: .error, text: error) }
            HStack(spacing: Space.xs) {
                Spacer()
                if connecting { ProgressView().controlSize(.small) }
                PrimaryButton(title: connecting ? L("连接中…") : L("连接模型服务")) {
                    connecting = true
                    connectingChanged(true)
                    let selected = preset
                    Task {
                        let saved = await models.connect(selected, key: key)
                        if saved { key = ""; setupChanged(true) }
                        connecting = false
                        connectingChanged(false)
                    }
                }
                .disabled(preset.needsKey && key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
                          !models.keyPresent.contains(models.quickProvider(for: preset).providerID))
            }
            .padding(.vertical, Space.s)
        }
        .disabled(isDemo || connecting)
        .onChange(of: presetID) { _, _ in key = ""; models.error = nil }
        .onChange(of: ready.isEmpty, initial: true) { _, empty in setupChanged(!empty) }
    }
}

struct BackgroundEnergyLine: View {
    var cost: String?
    private let power = BackgroundPower.shared

    var body: some View {
        Text(cost.map { L("花费 %@ · 后台计算 %@ 分钟", $0, minutes) }
             ?? L("今天后台计算 %@ 分钟，等待 %@ 项", minutes, power.waiting))
            .typography(.secondary).foregroundStyle(.secondary)
            .accessibilityIdentifier("background-energy-line")
            .task(id: TimelineService.shared.channel?.socketPath) { await power.refresh() }
    }

    private var minutes: Int { Int((power.todayCPUSeconds / 60).rounded(.up)) }
}

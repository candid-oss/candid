import AIProviders
import CandidLocalization
import SwiftUI

struct AIFunctionSettingsView: View {
    static let open = Notification.Name("Candid.openAIFunctionSettings")

    @ViewState private var models: ModelSettingsModel
    @ViewState private var budget = ModelBudgetModel()
    private let power = BackgroundPower.shared
    private let organization = OrganizationControl.shared
    private let onOpenPricing: () -> Void
    var isDemo: Bool
    private let refreshOnAppear: Bool

    init(models: ModelSettingsModel = ModelSettingsModel(), refreshOnAppear: Bool = true, isDemo: Bool = false,
         onOpenPricing: @escaping () -> Void = {}) {
        _models = ViewState(initialValue: models)
        self.isDemo = isDemo
        self.refreshOnAppear = refreshOnAppear
        self.onOpenPricing = onOpenPricing
    }

    var body: some View {
        SettingsPage(title: "AI") {
            ModelServiceSetup(models: models, isDemo: isDemo)
            if power.waitingForModelQuote > 0 || models.hasIncompleteRemoteAssignments {
                SettingRow(title: L("补全模型报价与上下文"), detail: recoveryDetail) {
                    QuietButton(title: L("查看报价设置"), emphasized: true, action: onOpenPricing)
                }
            }
            organizationSetting
            ModelBudgetSettings(model: budget, isDemo: isDemo)
            BackgroundPaceSettings(showsEnergy: false).disabled(isDemo)
            BackgroundEnergyLine(cost: cost)
        }
        .task(id: TimelineService.shared.channel?.socketPath) {
            guard refreshOnAppear else { return }
            async let setting: Void = organization.refresh()
            await models.loadUsage(days: 1)
            await setting
        }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard isDemo, QASnapshot.isActive, let command = note.object as? String,
                  command == "organization on" || command == "organization off" else { return }
            Task { await organization.setEnabled(command == "organization on") }
        }
        .onReceive(NotificationCenter.default.publisher(for: ModelSettingsModel.configChanged)) { _ in models.reload() }
        .refresh(on: TimelineService.shared.jobsVersion, debounce: .seconds(2)) {
            if refreshOnAppear { await power.refresh() }
        }
    }

    @ViewBuilder private var organizationSetting: some View {
        let title = L("让 Candid 整理")
        let detail = L("关闭后继续记录，自动整理等你再次开启。你仍可手动处理。")
        if let confirmed = organization.enabled {
            SwitchRow(title: title, detail: detail, isOn: Binding(
                get: { organization.enabled ?? confirmed },
                set: { enabled in Task { await organization.setEnabled(enabled) } }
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
        if let problem = organization.problem { InlineMessage(kind: .error, text: problem) }
    }

    private var recoveryDetail: String {
        if power.waitingForModelQuote > 0 {
            return L("%@ 项在等待费用核算。检查报价和上下文长度；如果已有未知金额的调用，等到次日或改用本机模型。", power.waitingForModelQuote)
        }
        return L("远端模型调用需要美元报价；截图等媒体请求还需要上下文长度。")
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

/// The same one-step setup in Settings and first run. Advanced handles custom endpoints and model overrides.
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
            .padding(.top, Space.s)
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
        Text(cost.map { L("今天花费 %@ · 后台计算 %@ 分钟", $0, minutes) }
             ?? L("今天后台计算 %@ 分钟，等待 %@ 项", minutes, power.waiting))
            .typography(.secondary).foregroundStyle(.secondary)
            .accessibilityIdentifier("background-energy-line")
            .task(id: TimelineService.shared.channel?.socketPath) { await power.refresh() }
    }

    private var minutes: Int { Int((power.todayCPUSeconds / 60).rounded(.up)) }
}

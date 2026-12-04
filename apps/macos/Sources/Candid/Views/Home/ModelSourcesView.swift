import AIProviders
import CandidLocalization
import CandidShared
import SwiftUI

/// Model services as cards in two groups, on this machine and online: the ones you use with their state, and the common ones
/// you have not connected yet. Everything is set up in place under its row.
struct ProviderCards: View {
    let model: ModelSettingsModel
    var isDemo = false
    var probesOnAppear = true
    /// providerID, "preset:<id>" or "new"; one panel open at a time.
    @ViewState private var editing: String?
    @ViewState private var key = ""
    @ViewState private var connecting: String?
    @ViewState private var problems: [String: String] = [:]
    @ViewState private var newDraft = ProviderPreset.all.first { $0.id == "custom" }!.makeProvider()

    private static let localPresets = ["lmstudio", "ollama", "vllm"]
    private static let onlinePresets = ["siliconflow", "openrouter", "openai", "anthropic"]

    var body: some View {
        VStack(alignment: .leading, spacing: Space.l) {
            group(L("本机"), local: true)
            group(L("在线"), local: false)
        }
        .disabled(isDemo)
        .animation(Motion.snappy, value: editing)
        .task(id: TimelineService.shared.channel?.socketPath) {
            // Only services on this machine or your own servers are checked on their own; online ones are checked
            // when you test them, so opening the page never calls a third party.
            guard probesOnAppear else { return }
            for provider in model.config.providers where provider.enabled && provider.destination != .cloud && provider.api.isImplemented {
                await model.check(provider)
            }
        }
    }

    private func preset(_ id: String) -> ProviderPreset? { ProviderPreset.all.first { $0.id == id } }

    private func connected(_ preset: ProviderPreset) -> Bool {
        model.config.providers.contains {
            (AIRuntime.sameEndpoint($0.baseURL, preset.baseURL) && $0.api == preset.api) || $0.name == preset.name
        }
    }

    private func group(_ title: String, local: Bool) -> some View {
        let providers = model.config.providers.filter { ($0.destination != .cloud) == local }
        let presets = (local ? Self.localPresets : Self.onlinePresets).compactMap(preset).filter { !connected($0) }
        return SettingsGroup(title: title) {
            if !local && editing == "new" {
                InlinePanel {
                    ProviderForm(model: model, initial: newDraft, isNew: true, showsPresets: false) { editing = nil }
                }
                .id(newDraft.providerID)
                .padding(.vertical, Space.s)
            }
            ForEach(Array(providers.enumerated()), id: \.element.providerID) { index, provider in
                if index > 0 { HairlineDivider() }
                ProviderRow(model: model, provider: provider, open: editing == provider.providerID) {
                    editing = editing == provider.providerID ? nil : provider.providerID
                }
                if editing == provider.providerID {
                    InlinePanel { ProviderForm(model: model, initial: provider, isNew: false) { editing = nil } }
                        .id(provider.providerID)
                        .padding(.bottom, Space.s)
                }
            }
            ForEach(Array(presets.enumerated()), id: \.element.id) { index, preset in
                if index > 0 || !providers.isEmpty { HairlineDivider() }
                presetRow(preset)
            }
        } accessory: {
            if !local {
                QuietButton(title: L("＋ 其他服务")) {
                    newDraft = ProviderPreset.all.first { $0.id == "custom" }!.makeProvider()
                    editing = editing == "new" ? nil : "new"
                }
            }
        }
    }

    private func presetRow(_ preset: ProviderPreset) -> some View {
        let id = "preset:" + preset.id
        let open = editing == id
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Space.s) {
                ProviderDot(color: .secondary, hollow: true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(preset.name).typography(.body, .medium)
                    Text(preset.hint).typography(.secondary).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer(minLength: Space.s)
                if connecting == preset.id { ProgressView().controlSize(.small) }
                QuietButton(title: open ? L("收起") : L("连接"), emphasized: !open) {
                    problems[preset.id] = nil
                    if preset.needsKey { key = ""; editing = open ? nil : id } else { connect(preset) }
                }
                .disabled(connecting != nil)
                .accessibilityLabel(L("连接 %@", preset.name))
            }
            .padding(.vertical, Space.row)
            .frame(minHeight: ControlHeight.row + Space.xs)
            if open {
                InlinePanel {
                    HStack(alignment: .bottom, spacing: Space.s) {
                        QuietField(title: L("API 密钥"), text: $key, placeholder: L("仅保存在钥匙串"), secure: true)
                        PrimaryButton(title: connecting == preset.id ? L("连接中…") : L("连接"), isDefault: true) { connect(preset) }
                            .disabled(key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || connecting != nil)
                    }
                }
                .padding(.bottom, Space.s)
            }
            if let problem = problems[preset.id] {
                FunctionProblemView(title: L("连不上 %@", preset.name), available: L("仍可记录和回看已有资料。"),
                                    next: preset.needsKey ? L("检查 API 密钥后再连接。") : L("检查服务是否已启动，再连接。"))
                    .help(problem).padding(.bottom, Space.s)
            }
        }
    }

    private func connect(_ preset: ProviderPreset) {
        connecting = preset.id
        let typed = key
        Task {
            let saved = await model.connect(preset, key: typed)
            if saved {
                key = ""
                editing = nil
                problems[preset.id] = nil
            } else {
                problems[preset.id] = model.error ?? L("连不上这个服务")
                model.error = nil
            }
            connecting = nil
        }
    }
}

/// The state of a service at a glance: filled when it answers, hollow when it is not set up.
struct ProviderDot: View {
    let color: Color
    var hollow = false
    var body: some View {
        Circle()
            .strokeBorder(color.opacity(hollow ? 0.6 : 0), lineWidth: Surface.cardEdgeWidth)
            .background(Circle().fill(hollow ? Color.clear : color))
            .frame(width: Space.xs, height: Space.xs)
            .accessibilityHidden(true)
    }
}

/// The app-wide proxy choice. It sits with the model sources because that is where an unreachable endpoint shows up.
struct NetworkProxyRow: View {
    @AppStorage(NetworkProxy.defaultsKey) private var mode = NetworkProxy.system.rawValue

    var body: some View {
        SettingRow(title: L("网络")) {
            CapsuleChoice(options: [(NetworkProxy.system.rawValue, L("系统代理")), (NetworkProxy.direct.rawValue, L("不走代理"))], selection: $mode)
        }
    }
}

private struct ProviderRow: View {
    let model: ModelSettingsModel
    let provider: AIProvider
    let open: Bool
    let toggle: () -> Void

    private var state: ModelSettingsModel.ProbeState { model.probes[provider.providerID] ?? .idle }
    private var count: Int { model.config.models(of: provider.providerID).count }
    private var host: String {
        guard let url = URL(string: provider.baseURL), let host = url.host(percentEncoded: false) else { return provider.baseURL }
        return host + (url.port.map { ":\($0)" } ?? "")
    }
    private var missingKey: Bool { provider.destination == .cloud && !model.keyPresent.contains(provider.providerID) }
    /// The jobs this service currently does, which is what you want to know before touching it.
    private var uses: String? {
        let names: [(String, String)] = [("vision", L("读截图")), ("summary", L("整理")), ("agent_chat", L("对话"))]
        let used = names.filter { model.config.assignment($0.0)?.model?.providerID == provider.providerID }.map(\.1)
        return used.isEmpty ? nil : L("用于%@", used.joined(separator: L("、")))
    }

    var body: some View {
        HStack(spacing: Space.s) {
            Button(action: toggle) {
                HStack(spacing: Space.s) {
                    ProviderDot(color: dotColor)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: Space.xs) {
                            Text(provider.name).typography(.body, .medium).lineLimit(1)
                            if provider.destination == .selfHosted { DestinationTag(destination: provider.destination) }
                        }
                        Text([host, L("%@ 个模型", count), uses].compactMap { $0 }.joined(separator: " · "))
                            .typography(.secondary).foregroundStyle(.secondary).lineLimit(1)
                    }
                    Spacer(minLength: Space.xs)
                    status
                    Image(systemName: "chevron.down").typography(.caption, .bold).foregroundStyle(.secondary)
                        .rotationEffect(.degrees(open ? 180 : 0)).accessibilityHidden(true)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(L("设置 %@", provider.name))
            .accessibilityValue(open ? L("已展开") : L("已收起"))
            Toggle(L("启用 %@", provider.name), isOn: Binding(get: { provider.enabled }, set: { model.setEnabled(provider, $0) }))
                .labelsHidden().toggleStyle(.switch).controlSize(.small)
        }
        .padding(.vertical, Space.row)
        .frame(minHeight: ControlHeight.row + Space.xs)
    }

    private var dotColor: Color {
        guard provider.enabled else { return .secondary }
        if missingKey { return Palette.warning }
        switch state {
        case .ok: return Palette.success
        case .failed: return Palette.danger
        case .idle, .testing: return provider.destination == .cloud ? Palette.success : .secondary
        }
    }

    @ViewBuilder private var status: some View {
        if !provider.enabled {
            Text(L("已停用")).typography(.secondary).foregroundStyle(.secondary)
        } else if missingKey {
            Text(L("缺少密钥")).typography(.secondary).foregroundStyle(Palette.warning)
        } else if !provider.api.isImplemented {
            // Services Candid starts itself (the voice service) only run while there is work for them.
            Text(L("需要时启动")).typography(.secondary).foregroundStyle(.secondary)
        } else {
            switch state {
            case .idle: Text(provider.destination == .cloud ? L("已保存密钥") : L("未检测")).typography(.secondary).foregroundStyle(.secondary)
            case .testing: ProgressView().controlSize(.small)
            case .ok(let ms, _): Text(L("已连接 · %@ ms", ms)).typography(.secondary, digits: true).foregroundStyle(.secondary)
            case .failed(let message): Text(L("连不上")).typography(.secondary).foregroundStyle(Palette.danger).help(message)
            }
        }
    }
}

/// Capsule choices in the page's own language, instead of system pickers.
private struct ProviderForm: View {
    let model: ModelSettingsModel
    let isNew: Bool
    var showsPresets = true
    let close: () -> Void
    @ViewState private var provider: AIProvider
    @ViewState private var key = ""
    @ViewState private var preset = "lmstudio"
    @ViewState private var trial: ProbeResult?
    @ViewState private var testing = false
    @ViewState private var selectedModels: Set<String> = []
    @ViewState private var assignSuggested = false

    init(model: ModelSettingsModel, initial: AIProvider, isNew: Bool, showsPresets: Bool = true, close: @escaping () -> Void) {
        self.model = model; self.isNew = isNew; self.showsPresets = showsPresets; self.close = close
        _provider = ViewState(initialValue: initial)
    }

    private var hasSavedKey: Bool { model.keyPresent.contains(provider.providerID) }
    private var needsKey: Bool { provider.destination == .cloud || provider.secretRef != nil || !key.isEmpty }
    private var isLocalHost: Bool {
        let h = URL(string: provider.baseURL)?.host(percentEncoded: false) ?? ""
        return ["localhost", "127.0.0.1", "::1"].contains(h) || h.hasSuffix(".localhost")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            if isNew {
                Text(L("添加模型来源")).typography(.section)
            }
            if isNew && showsPresets {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 168), spacing: 8)], alignment: .leading, spacing: 8) {
                    ForEach(ProviderPreset.all) { p in PresetTile(preset: p, selected: p.id == preset) { applyPreset(p) } }
                }
            }
            HStack(alignment: .top, spacing: 14) {
                QuietField(title: L("名称"), text: $provider.name)
                QuietField(title: L("地址"), text: $provider.baseURL, placeholder: "http://localhost:1234/v1", mono: true)
            }
            HStack(alignment: .top, spacing: 22) {
                VStack(alignment: .leading, spacing: 6) {
                    Text(L("接口类型")).typography(.secondary, .medium).foregroundStyle(.secondary)
                    CapsuleChoice(options: [(ProviderAPI.openaiChat, L("OpenAI 兼容")), (.anthropicMessages, "Anthropic"), (.ollama, "Ollama")],
                                  selection: $provider.api)
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text(L("内容发往")).typography(.secondary, .medium).foregroundStyle(.secondary)
                    CapsuleChoice(options: Destination.allCases.map { ($0, $0.label) }, selection: $provider.destination)
                }
            }
            if provider.destination == .onDevice && !isLocalHost {
                Text(L("地址不是本机；如果它在另一台机器上，请改选「自建」。")).typography(.secondary).foregroundStyle(.orange)
            }
            if provider.destination == .cloud { Text(L("选择云端后，用到这个来源的内容会发往第三方服务。")).typography(.secondary).foregroundStyle(.secondary) }
            QuietField(title: provider.destination == .onDevice ? L("API 令牌（服务开启鉴权时填写）") : L("API 密钥"), text: $key,
                       placeholder: hasSavedKey ? L("已保存在钥匙串；留空则保持不变") : L("仅保存在钥匙串"), secure: true)
            if let trial {
                HStack(spacing: 6) {
                    Image(systemName: trial.reachable ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                    Text(trial.reachable ? L("已连接 · %@ ms · 读到 %@ 个模型，%@ 个能看图", trial.latencyMs ?? 0, trial.models.count, trial.models.filter { $0.supportsImages == true }.count) : (trial.error ?? L("失败")))
                }
                .typography(.secondary).foregroundStyle(trial.reachable ? Color.green : Color.red)
                .transition(.opacity)
            }
            if isNew, let trial, trial.reachable {
                Text(L("确认模型")).typography(.headline)
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 190), spacing: Space.xs)], alignment: .leading) {
                    ForEach(trial.models) { item in
                        ToggleChip(title: item.displayName ?? item.modelID, isOn: Binding(get: { selectedModels.contains(item.modelID) }, set: { on in
                            if on { selectedModels.insert(item.modelID) } else { selectedModels.remove(item.modelID) }
                        }))
                    }
                }
                ToggleChip(title: L("为未配置的角色按能力分配模型"), isOn: $assignSuggested)
            }
            HStack(spacing: 8) {
                if !isNew {
                    ConfirmButton(title: L("删除…"), confirmTitle: L("删除来源和密钥")) { model.delete(provider); close() }
                        .help(L("使用它的角色会变成未选择；已记录的调用保留。"))
                }
                Spacer()
                if testing { ProgressView().controlSize(.small) }
                QuietButton(title: L("测试连接")) { runTrial() }.disabled(testing)
                QuietButton(title: L("取消"), action: close)
                PrimaryButton(title: isNew ? L("添加") : L("保存"), isDefault: true) { commit() }
                    .disabled(provider.name.isEmpty || provider.baseURL.count < 8 || (isNew && trial?.reachable != true))
            }
        }
        .animation(Motion.snappy, value: trial?.reachable)
        .onChange(of: provider.baseURL) { _, _ in trial = nil }
        .onChange(of: provider.api) { _, _ in trial = nil }
        .onChange(of: key) { _, _ in trial = nil }
    }

    private func applyPreset(_ p: ProviderPreset) {
        preset = p.id
        var next = p.makeProvider()
        next.providerID = provider.providerID
        if next.secretRef != nil { next.secretRef = "provider.\(provider.providerID)" }
        withAnimation(Motion.snappy) { provider = next; trial = nil }
    }

    private func runTrial() {
        testing = true; trial = nil
        let p = provider, k = key
        Task {
            let result = await model.trial(p, key: k)
            if provider.baseURL == p.baseURL && provider.api == p.api && key == k { trial = result; selectedModels = Set(result.models.map(\.modelID)) }
            testing = false
        }
    }

    private func commit() {
        var p = provider
        p.baseURL = p.baseURL.trimmingCharacters(in: .whitespaces)
        if needsKey, p.secretRef == nil { p.secretRef = "provider.\(p.providerID)" }
        model.save(p, key: key)
        if model.error == nil {
            if var trial, trial.reachable {
                if isNew { trial.models.removeAll { !selectedModels.contains($0.modelID) } }
                model.acceptProbe(trial, for: p)
                if isNew && assignSuggested { model.assignSuggestions(from: p) }
            }
            else { model.test(p) }
            close()
        }
    }
}

/// A selectable tile in a small grid of starting points.
struct PresetTile: View {
    let preset: ProviderPreset
    let selected: Bool
    let action: () -> Void
    @ViewState private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: preset.destination.symbol).typography(.body, .medium)
                    .foregroundStyle(preset.destination.tint)
                    .frame(width: 28, height: 28)
                    .background(Circle().fill(preset.destination.tint.opacity(0.12)))
                VStack(alignment: .leading, spacing: 2) {
                    Text(preset.name).typography(.body, selected ? .semibold : .medium).foregroundStyle(.primary)
                    Text(preset.hint).typography(.caption, .regular).foregroundStyle(.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 0)
            }
            .padding(10)
            .frame(maxWidth: .infinity, minHeight: 70, alignment: .topLeading)
            .panelSurface(radius: Radius.medium, level: selected ? .selected : hovering ? .hover : .wash)
            .contentShape(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous))
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .animation(Motion.snappy, value: hovering)
        .animation(Motion.snappy, value: selected)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

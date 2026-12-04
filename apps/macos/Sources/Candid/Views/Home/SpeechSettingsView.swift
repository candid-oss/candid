import AIProviders
import CandidClient
import CandidLocalization
import SwiftUI

/// Settings → AI → 语音: the built-in speech models the core downloads and runs (ADR-026), which one transcribes
/// recordings, or an external transcription service instead. Everything shown comes from `POST /local/speech`.
@MainActor @Observable
final class SpeechSettingsModel {
    struct Model: Decodable, Identifiable, Equatable {
        let id: String
        let name: String
        let speakers: Bool
        let sizeBytes: Int64
        let downloadBytes: Int64
        let state: String
        let doneBytes: Int64?
        let totalBytes: Int64?
        let error: String?
        let selected: Bool
    }
    struct Settings: Decodable, Equatable {
        struct External: Decodable, Equatable { let providerId: String; let modelId: String }
        let use: String
        let model: String
        let external: External?
        let source: String?
    }
    struct Status: Decodable, Equatable {
        let supported: Bool
        let models: [Model]
        let settings: Settings
        struct Source: Decodable, Equatable, Identifiable { let id: String; let name: String }
        let voiceInputModel: String?
        let diskBytes: Int64
        let sources: [Source]
        let source: String
    }

    private(set) var status: Status?
    var error: String?
    var externalProvider = ""
    var externalModel = ""

    private var channel: LocalChannel? { TimelineService.shared.channel }

    func refresh() async {
        await send(["action": "status"])
        // Nobody has chosen a source yet and the Mac is set to Chinese: ModelScope is much faster there than Hugging
        // Face (measured), so start with it. The choice stays the user's to change.
        if let status, (status.settings.source ?? "").isEmpty, Locale.current.language.languageCode?.identifier == "zh",
           status.sources.contains(where: { $0.id == "modelscope" }) {
            await chooseSource("modelscope")
        }
    }
    func download(_ id: String) async { await send(["action": "download", "model": id]) }
    func cancel(_ id: String) async { await send(["action": "cancel", "model": id]) }
    func delete(_ id: String) async { await send(["action": "delete", "model": id]) }
    func chooseSource(_ id: String) async { await send(["action": "source", "source": id]) }
    func choose(_ id: String) async { await send(["action": "select", "use": "builtin", "model": id]) }
    func useExternal() async {
        await send(["action": "select", "use": "external", "model": status?.settings.model ?? "moss",
                    "external": ["provider_id": externalProvider, "model_id": externalModel.trimmingCharacters(in: .whitespaces)]])
    }

    private func send(_ body: [String: Any]) async {
        guard let channel else { return }
        do {
            let data = try await channel.send("POST", "/local/speech", body: JSONSerialization.data(withJSONObject: body)).checked()
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            status = try decoder.decode(Status.self, from: data)
            if let external = status?.settings.external, externalProvider.isEmpty {
                externalProvider = external.providerId; externalModel = external.modelId
            }
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }

    /// What each model is good at, in a few words.
    static func detail(_ id: String) -> String {
        switch id {
        case "sensevoice": L("快，认中文、英文、日文、韩文和粤语；只出文字")
        case "qwen3-asr": L("最快，悬浮球语音输入首选；只出文字")
        case "qwen3-asr-1.7b-8bit": L("更准，口音、方言和人名更稳；占用更大；只出文字")
        case "qwen3-asr-1.7b-6bit": L("比 8-bit 小一点，准确度接近；只出文字")
        case "moss": L("分得出谁在说话，适合会议和多人对话")
        default: ""
        }
    }

    static func size(_ bytes: Int64) -> String { ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file) }
}

struct SpeechSettingsView: View {
    @ViewState private var model = SpeechSettingsModel()
    var isDemo = false
    let workflows: WorkflowControlModel

    var body: some View {
        SettingsGroup(title: L("语音")) {
            if let error = model.error {
                FunctionProblemView(title: L("语音模型操作未完成"), available: L("仍可录音，录音会先留在本机。"),
                                    actionTitle: L("重新读取")) { Task { await model.refresh() } }.help(error)
            }
            if let status = model.status {
                if !status.supported {
                    InlineMessage(kind: .note, text: L("内置语音模型需要 Apple 芯片的 Mac；可以用下面的外部转写服务。"))
                }
                SettingRow(title: L("录音转写"), detail: recordingDestination(status)) { EmptyView() }
                HairlineDivider()
                ForEach(Array(status.models.enumerated()), id: \.element.id) { index, item in
                    if index > 0 { HairlineDivider() }
                    row(item, status: status)
                }
                HairlineDivider()
                sourceRow(status)
                HairlineDivider()
                externalRow(status)
                HairlineDivider()
                SettingRow(title: L("悬浮球语音输入"), detail: voiceInputLine(status)) { EmptyView() }
            } else {
                SettingRow(title: L("正在读取语音模型…")) { ProgressView().controlSize(.small) }
            }
        }
        .disabled(isDemo)
        .task(id: TimelineService.shared.speechVersion) { if !isDemo { await model.refresh() } }
        .task(id: TimelineService.shared.channel?.socketPath) { if !isDemo { await model.refresh() } }
        .accessibilityIdentifier("candid.settings.speech")
    }

    private func recordingDestination(_ status: SpeechSettingsModel.Status) -> String {
        let policy = workflows.featureSettings.items["transcribe"]
        if policy?.enabled == false { return L("已关闭") }
        if status.settings.use == "builtin" { return L("去向：仅本机") }
        let config = AIRuntime.shared.config()
        let provider = status.settings.external.flatMap { config.provider($0.providerId) }.flatMap { $0.enabled ? $0 : nil }
        guard let provider, !AIDataDestination.isLocal(provider), provider.destination != .onDevice, policy?.allow_remote != false else {
            return AIDataDestination.label(provider, allowRemote: policy?.allow_remote ?? true)
        }
        guard let policy, workflows.destinationPoliciesLoaded else { return L("去向：等待读取权限") }
        return AIDataDestination.label(provider, approvedSources: AIDataDestination.mediaScope(workflows, provider: provider, selected: policy.sources))
    }

    @ViewBuilder private func row(_ item: SpeechSettingsModel.Model, status: SpeechSettingsModel.Status) -> some View {
        let recordings = status.settings.use == "builtin" && status.settings.model == item.id
        VStack(alignment: .leading, spacing: Space.xs) {
            SettingRow(title: item.name, detail: SpeechSettingsModel.detail(item.id)) {
                HStack(spacing: Space.s) {
                    switch item.state {
                    case "ready":
                        if recordings { Tag(text: L("转写录音用"), tint: Palette.accent) }
                        else { QuietButton(title: L("用来转写录音")) { Task { await model.choose(item.id) } } }
                        QuietButton(title: L("删除"), role: .destructive) { Task { await model.delete(item.id) } }
                    case "downloading", "verifying":
                        QuietButton(title: L("取消")) { Task { await model.cancel(item.id) } }
                    default:
                        if recordings { Tag(text: L("转写录音用")) }
                        SecondaryButton(title: item.state == "failed" ? L("重试下载") : L("下载 %@", SpeechSettingsModel.size(item.downloadBytes))) {
                            Task { await model.download(item.id) }
                        }
                            .disabled(!status.supported)
                    }
                }
            }
            if item.state == "downloading" || item.state == "verifying", let total = item.totalBytes, total > 0 {
                let done = item.doneBytes ?? 0
                ProgressView(value: Double(done), total: Double(total))
                Text(item.state == "verifying" ? L("正在校验…") : L("已下载 %@ / %@", SpeechSettingsModel.size(done), SpeechSettingsModel.size(total)))
                    .typography(.caption).foregroundStyle(.secondary)
            } else if item.state == "failed", let error = item.error {
                FunctionProblemView(title: L("模型下载未完成"), available: L("仍可录音，录音会先留在本机。"),
                                    next: L("用上方的「重试下载」继续。")).help(error)
            } else if item.state == "ready" {
                Text(L("已下载 · 占用 %@", SpeechSettingsModel.size(item.sizeBytes))).typography(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(.bottom, Space.xs)
    }

    private func pickSource(_ id: String) {
        guard id != model.status?.source else { return }
        Task { await model.chooseSource(id) }
    }

    @ViewBuilder private func sourceRow(_ status: SpeechSettingsModel.Status) -> some View {
        SettingRow(title: L("下载源"), detail: L("下载慢或连不上时换一个；文件内容一样，都会逐个校验。")) {
            MenuChoice(options: status.sources.map { ($0.id, $0.name) },
                       selection: Binding(get: { status.source }, set: { pickSource($0) }),
                       placeholder: L("选择下载源"))
        }
    }

    @ViewBuilder private func externalRow(_ status: SpeechSettingsModel.Status) -> some View {
        let candidates = CloudVoiceTarget.candidates(AIRuntime.shared.config())
        let using = status.settings.use == "external"
        SettingRow(title: L("外部转写服务"), detail: L("用你在上面连上的服务转写录音（OpenAI 兼容的转写接口）；录音会发往该服务，只出文字。")) {
            if using { Tag(text: L("转写录音用"), tint: Palette.accent) }
        }
        if !candidates.isEmpty {
            HStack(spacing: Space.s) {
                MenuChoice(options: candidates.map { ($0.providerID, $0.name) }, selection: $model.externalProvider, placeholder: L("选择服务"))
                TextField(L("模型名，例如 whisper-1"), text: $model.externalModel).textFieldStyle(.roundedBorder).frame(maxWidth: 200)
                QuietButton(title: L("用来转写录音")) { Task { await model.useExternal() } }
                    .disabled(model.externalProvider.isEmpty || model.externalModel.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            .padding(.bottom, Space.xs)
        }
    }

    private func voiceInputLine(_ status: SpeechSettingsModel.Status) -> String {
        guard FloatingPreferences.voiceEnabled() else { return L("已关闭") }
        let config = AIRuntime.shared.config()
        let providerID = FloatingPreferences.cloudProvider()
        let target = CloudVoiceTarget.resolve(providerID: providerID, model: FloatingPreferences.cloudModel(), config: config)
        let routes = VoiceEngines.order(FloatingPreferences.engine()).compactMap { engine -> String? in
            switch engine {
            case .local:
                guard let id = status.voiceInputModel, let model = status.models.first(where: { $0.id == id }) else { return nil }
                return L("本机 · %@", model.name)
            case .cloud:
                guard target != nil else { return nil }
                return AIDataDestination.label(config.provider(providerID))
            case .system:
                return L("macOS 语音识别（视系统能力，可能由 Apple 处理）")
            }
        }
        return routes.joined(separator: " → ")
    }
}

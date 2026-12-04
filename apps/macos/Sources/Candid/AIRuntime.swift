import AIProviders
import CandidClient
import CandidLocalization
import DesktopPlatform
import Foundation

/// The one model client, configuration and usage log the whole app shares: settings edit it, recognition and
/// later the agent call through it, so every call is recorded in the same place. Created on first use only.
@MainActor final class AIRuntime {
    /// Tests and demo launches use in-memory model stores. First-run demos start
    /// without a provider so the real guide shows its recording-only action.
    static let shared: AIRuntime = {
        let arguments = ProcessInfo.processInfo.arguments
        let demo = arguments.contains("--mock")
        let emptyQA = !demo && arguments.contains("--qa-snapshot-dir")
        if isTesting || emptyQA || (demo && arguments.contains("--onboarding")) {
            return AIRuntime(store: InMemoryProviderConfigStore(ProviderConfig()),
                             secrets: InMemorySecretStore(), sink: InMemoryUsageSink())
        }
        if demo {
            return AIRuntime(store: InMemoryProviderConfigStore(syntheticSample),
                             secrets: InMemorySecretStore(), sink: InMemoryUsageSink())
        }
        return AIRuntime()
    }()

    /// Clearly synthetic: one local source with one vision model, used only by the self-test copy.
    static var syntheticSample: ProviderConfig {
        let p = AIProvider(providerID: "sample-lm", name: L("LM Studio（合成样例）"), api: .openaiChat, baseURL: "http://localhost:1234/v1", destination: .onDevice)
        var vlm = AIModel(providerID: p.providerID, modelID: "sample/vision-4b", modalities: ["text", "image"], supportsTools: true, probedMs: 1)
        vlm.modalitiesDeclared = true
        let text = AIModel(providerID: p.providerID, modelID: "sample/text-8b", supportsTools: true, probedMs: 1)
        var config = ProviderConfig(providers: [p], models: [vlm, text])
        try? config.setAssignment(RoleAssignment(role: "vision", model: vlm.ref))
        return config
    }

    static var isTesting: Bool { NSClassFromString("XCTestCase") != nil || ProcessInfo.processInfo.environment["XCTestSessionIdentifier"] != nil }

    static let pendingCoreConfig = "ai.models.pendingCoreConfig.v1"
    private var coreInitialized: String?
    let store: ProviderConfigStore
    let secrets: SecretStore
    let sink: AIUsageSink & AIUsageSource
    private let coreChannel: @MainActor () -> LocalChannel?
    lazy var client = AIClient(configStore: store, coreComplete: { [weak self] request, model, context in
        guard let self else { throw AIError.network(L("时间线库尚未打开")) }
        return try await self.coreComplete(request, model: model, context: context)
    })

    init(store: ProviderConfigStore = JSONFileProviderConfigStore(), secrets: SecretStore = KeychainSecretStore(),
         sink: AIUsageSink & AIUsageSource = JSONLUsageSink(),
         coreChannel: @escaping @MainActor () -> LocalChannel? = { TimelineService.shared.channel }) {
        self.store = store; self.secrets = secrets; self.sink = sink
        self.coreChannel = coreChannel
    }

    func config() -> ProviderConfig { (try? store.load()) ?? ProviderConfig() }

    func assignment(_ role: String) -> RoleAssignment? { config().assignment(role) }

    /// The model chosen for a role, if any (a built-in engine is not a model).
    func model(for role: String) -> ModelRef? { assignment(role)?.model }

    func prompt(for role: String) -> String {
        let custom = assignment(role)?.prompt?.trimmingCharacters(in: .whitespacesAndNewlines)
        return (custom?.isEmpty == false ? custom : nil) ?? PromptCatalog.defaultPrompt(role)
    }

    /// Saves the user's prompt for a role; the default text (or empty) clears the override.
    func setPrompt(_ text: String?, for role: String) throws {
        var config = config()
        var a = config.assignment(role) ?? RoleAssignment(role: role)
        let trimmed = text?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        a.prompt = trimmed.isEmpty || trimmed == PromptCatalog.defaultPrompt(role).trimmingCharacters(in: .whitespacesAndNewlines) ? nil : trimmed
        try config.setAssignment(a)
        try store.save(config)
        if !Self.isTesting { UserDefaults.standard.set(true, forKey: Self.pendingCoreConfig) }
    }

    // MARK: One-time move of the old recognition settings

    static let legacyMigrationKey = "ai.migrated.desktopVision.v1"

    /// Earlier builds kept their own vision endpoint, model and prompt in user defaults. Move them onto the
    /// 「图像理解」 role once: reuse a source with the same address (localhost and 127.0.0.1 count as one),
    /// otherwise add one. The old token was never stored, so a source that needs a key asks for it in settings.
    func migrateLegacyVision(defaults: UserDefaults = .standard) {
        guard !defaults.bool(forKey: Self.legacyMigrationKey) else { return }
        defer { defaults.set(true, forKey: Self.legacyMigrationKey) }
        var config = config()
        let model = (defaults.string(forKey: "desktop.vision.model") ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        var vision = config.assignment("vision") ?? RoleAssignment(role: "vision")
        if let legacyPrompt = defaults.string(forKey: "desktop.vision.prompt")?.trimmingCharacters(in: .whitespacesAndNewlines),
           !legacyPrompt.isEmpty, vision.prompt == nil,
           legacyPrompt != DesktopVisionClient.defaultPrompt.trimmingCharacters(in: .whitespacesAndNewlines) {
            vision.prompt = legacyPrompt
        }
        if vision.model == nil, !model.isEmpty {
            let endpoint = defaults.string(forKey: "desktop.vision.endpoint") ?? DesktopVisionClient.defaultEndpoint
            let provider: AIProvider
            if let existing = config.providers.first(where: { Self.sameEndpoint($0.baseURL, endpoint) }) {
                provider = existing
            } else {
                let host = URL(string: endpoint)?.host(percentEncoded: false) ?? ""
                let local = ["localhost", "127.0.0.1", "::1"].contains(host)
                provider = AIProvider(name: L("视觉服务（来自识别设置）"), api: .openaiChat, baseURL: endpoint,
                                      destination: local ? .onDevice : .selfHosted)
                guard (try? config.upsert(provider)) != nil else { return }
            }
            config.ensureModel(AIModel(providerID: provider.providerID, modelID: model))
            vision.model = ModelRef(providerID: provider.providerID, modelID: model)
        }
        guard vision != (config.assignment("vision") ?? RoleAssignment(role: "vision")) else { return }
        guard (try? config.setAssignment(vision)) != nil else { return }
        try? store.save(config)
    }

    static func sameEndpoint(_ a: String, _ b: String) -> Bool {
        func norm(_ s: String) -> String {
            var v = s.trimmingCharacters(in: .whitespaces).lowercased()
            while v.hasSuffix("/") { v.removeLast() }
            return v.replacingOccurrences(of: "://127.0.0.1", with: "://localhost").replacingOccurrences(of: "://[::1]", with: "://localhost")
        }
        return norm(a) == norm(b)
    }
}


extension AIRuntime {
    /// Reconcile once when a core starts, then on each model action. Keys only cross the private socket in memory.
    func syncCore() async throws {
        guard let channel = coreChannel() else { return }
        try await syncCore(channel)
    }

    private func syncCore(_ channel: LocalChannel) async throws {
        let first = coreInitialized != channel.socketPath
        if first && !UserDefaults.standard.bool(forKey: Self.pendingCoreConfig) {
            if let remote: ProviderConfig = try? await channel.post("/local/models", body: ["action": "get"]), !remote.providers.isEmpty, !UserDefaults.standard.bool(forKey: Self.pendingCoreConfig) { try store.save(remote) }
        }
        var config = config()
        // Transcription is the core's built-in engine now (ADR-026): the `asr` role earlier versions pointed at the
        // external voice service on 127.0.0.1:8767 goes once. Its source and `diarization` role stay only while
        // voiceprints still live in that service (docs/specs/speech.md#open); nothing new is added.
        if first, config.roles.contains(where: { $0.role == "asr" && $0.model?.providerID == "candid-local-voice" }) {
            config.roles.removeAll { $0.role == "asr" && $0.model?.providerID == "candid-local-voice" }
            try store.save(config)
        }
        let body = try JSONSerialization.data(withJSONObject: ["action": "save", "config": JSONSerialization.jsonObject(with: JSONEncoder().encode(config))])
        _ = try await channel.send("POST", "/local/models", body: body).checked()
        // Keychain reads run off the main thread and never prompt: a pending system dialog must not freeze the App.
        let refs = config.providers.compactMap(\.secretRef), secrets = self.secrets
        let (keys, blocked) = await Task.detached(priority: .utility) { () -> ([String: String], Bool) in
            var keys: [String: String] = [:], blocked = false
            for ref in refs {
                do { if let key = try secrets.secretWithoutPrompt(for: ref) { keys[ref] = key } } catch { blocked = true }
            }
            return (keys, blocked)
        }.value
        if blocked {
            NotificationCenter.default.post(name: .candidActionError, object: L("模型密钥需要钥匙串授权：在 AI 页用一次模型，弹出提示时选「始终允许」"))
        }
        _ = try await channel.send("POST", "/local/models/authorize", body: JSONSerialization.data(withJSONObject: ["secrets": keys])).checked()
        let calls = first ? await sink.calls(from: 0, to: nowMs() + 1) : []
        if !calls.isEmpty {
            let body = try JSONSerialization.data(withJSONObject: ["action": "import_usage", "calls": JSONSerialization.jsonObject(with: JSONEncoder().encode(calls))])
            _ = try await channel.send("POST", "/local/models", body: body).checked()
        }
        if !Self.isTesting { UserDefaults.standard.set(false, forKey: Self.pendingCoreConfig) }
        coreInitialized = channel.socketPath
    }

    func coreComplete(_ request: ChatRequest, model: ModelRef, context: CallContext) async throws -> ChatResponse {
        let channel = try await modelChannel()
        let messages: [[String: Any]] = request.messages.map { message in
            var parts: [[String: Any]] = [["type": "text", "text": message.content]]
            for image in message.images ?? [] { parts.append(["type": "image_url", "image_url": ["url": "data:" + image.mimeType + ";base64," + image.data.base64EncodedString()]]) }
            return ["role": message.role.rawValue, "content": parts]
        }
        var payload: [String: Any] = ["model": ["provider_id": model.providerID, "model_id": model.modelID], "feature": context.feature, "role": context.modelRole ?? context.feature, "messages": messages, "max_tokens": request.maxTokens ?? 1024, "temperature": request.temperature ?? 0, "json_mode": request.jsonMode]
        if let runID = context.runID { payload["run_id"] = runID }
        let body = try JSONSerialization.data(withJSONObject: payload)
        let data = try await channel.send("POST", "/local/models/complete", body: body, timeout: 150).checked()
        struct Response: Decodable { var text: String; var call_id: String; var usage: Usage?
            var finish_reason: String?; var served_model: String?
            struct Usage: Decodable { var prompt_tokens: Int?; var completion_tokens: Int? } }
        let response = try JSONDecoder().decode(Response.self, from: data)
        return ChatResponse(text: response.text, usage: TokenUsage(input: response.usage?.prompt_tokens, output: response.usage?.completion_tokens),
                            finishReason: response.finish_reason, servedModel: response.served_model, callID: response.call_id)
    }

    func transcribeVoice(_ wav: Data, model: ModelRef) async throws -> String {
        let channel = try await modelChannel()
        var path = URLComponents()
        path.path = "/local/speech/transcribe"
        path.queryItems = [.init(name: "engine", value: "external"),
                           .init(name: "provider_id", value: model.providerID),
                           .init(name: "model_id", value: model.modelID)]
        path.percentEncodedQuery = path.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        guard let url = path.string else { throw VoiceInputError.unavailable(L("没有选云端来源")) }
        struct Response: Decodable { var text: String }
        let data = try await channel.send("POST", url, body: wav, timeout: 70).checked()
        try Task.checkCancellation()
        return try JSONDecoder().decode(Response.self, from: data).text
    }

    private func modelChannel() async throws -> LocalChannel {
        try Task.checkCancellation()
        guard let channel = coreChannel() else { throw AIError.network(L("时间线库尚未打开")) }
        try await syncCore(channel)
        try Task.checkCancellation()
        return channel
    }
}

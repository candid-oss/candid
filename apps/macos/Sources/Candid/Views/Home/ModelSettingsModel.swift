import AIProviders
import CandidLocalization
import Foundation
import Observation

/// State behind the 「模型」 settings section. Persistence goes through the AIProviders protocols, so swapping the
/// temporary JSON/JSONL implementations for the SQLite-backed ones is a change to `init` only.
@MainActor @Observable final class ModelSettingsModel {
    enum ProbeState: Equatable { case idle, testing, ok(latencyMs: Int, models: Int), failed(String) }

    private(set) var config = ProviderConfig()
    private(set) var probes: [String: ProbeState] = [:]
    private(set) var calls: [AICallRecord] = []
    private(set) var keyPresent: Set<String> = []
    var error: String?

    let client: AIClient
    private let store: ProviderConfigStore
    private let secrets: SecretStore
    private let sink: AIUsageSink & AIUsageSource

    static let configChanged = Notification.Name("Candid.aiConfigChanged")

    /// Shares the app-wide runtime, so what is saved here is what recognition and the agent use.
    init(runtime: AIRuntime = .shared) {
        store = runtime.store; secrets = runtime.secrets; sink = runtime.sink; client = runtime.client
        reload()
    }

    func reload() {
        do { config = try store.load() } catch { self.error = L("读取模型配置失败：%@", error.localizedDescription) }
        keyPresent = Set(config.providers.compactMap { p in
            guard let ref = p.secretRef, (try? secrets.hasSecret(for: ref)) == true else { return nil }
            return p.providerID
        })
    }

    @discardableResult
    private func commit(_ change: (inout ProviderConfig) throws -> Void) -> Bool {
        do {
            var next = try store.load()
            try change(&next); try store.save(next); config = next; error = nil
            NotificationCenter.default.post(name: Self.configChanged, object: nil)
            if !AIRuntime.isTesting {
                UserDefaults.standard.set(true, forKey: AIRuntime.pendingCoreConfig)
                Task { do { try await AIRuntime.shared.syncCore() } catch { self.error = L("模型设置等待核心恢复后同步") } }
            }
            return true
        } catch {
            self.error = L("保存失败：%@", error)
            return false
        }
    }

    // MARK: Providers

    func save(_ provider: AIProvider, key: String?) {
        var p = provider
        let trimmed = key?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmed.isEmpty {
            let ref = p.secretRef ?? "provider.\(p.providerID)"
            do { try secrets.setSecret(trimmed, for: ref); p.secretRef = ref; keyPresent.insert(p.providerID) }
            catch { self.error = L("钥匙串写入失败：%@", error); return }
        }
        commit { try $0.upsert(p) }
    }

    func delete(_ provider: AIProvider) {
        if let ref = provider.secretRef { try? secrets.deleteSecret(for: ref) }
        keyPresent.remove(provider.providerID); probes[provider.providerID] = nil
        commit { $0.remove(providerID: provider.providerID) }
    }

    func setEnabled(_ provider: AIProvider, _ on: Bool) {
        var p = provider; p.enabled = on
        commit { try $0.upsert(p) }
    }

    /// Probes a saved provider and stores the discovered models.
    func test(_ provider: AIProvider) {
        probes[provider.providerID] = .testing
        let probe = CapabilityProbe(secrets: secrets)
        Task {
            let result = await probe.probe(provider)
            if result.reachable {
                probes[provider.providerID] = .ok(latencyMs: result.latencyMs ?? 0, models: result.models.count)
                commit { $0.merge(probed: result.models, for: provider.providerID) }
            } else { probes[provider.providerID] = .failed(result.error ?? L("失败")) }
        }
    }

    func acceptProbe(_ result: ProbeResult, for provider: AIProvider) {
        guard result.reachable else { return }
        probes[provider.providerID] = .ok(latencyMs: result.latencyMs ?? 0, models: result.models.count)
        commit { $0.merge(probed: result.models, for: provider.providerID) }
    }

    /// Only fills empty text/image roles after the user's explicit choice; existing assignments stay intact.
    func assignSuggestions(from provider: AIProvider) {
        commit { config in
            let available = config.models(of: provider.providerID)
            for id in ["agent_chat", "vision", "title", "summary"] {
                guard let role = ModelRoleInfo.info(id), config.assignment(id)?.model == nil,
                      config.assignment(id)?.engine == nil else { continue }
                guard let choice = available.first(where: { m in
                    (!role.needsImages || m.supportsImages == true) && (!role.needsTools || m.supportsTools == true)
                        && m.modalities.contains("text")
                }) else { continue }
                var assignment = config.assignment(id) ?? RoleAssignment(role: id)
                assignment.model = choice.ref
                try config.setAssignment(assignment)
            }
        }
    }

    /// Probes an unsaved draft with the key typed in the sheet; nothing is stored.
    func trial(_ provider: AIProvider, key: String) async -> ProbeResult {
        var secretStore: SecretStore = secrets
        if !key.isEmpty {
            let temp = InMemorySecretStore([provider.secretRef ?? "draft": key])
            secretStore = temp
        }
        var p = provider
        if !key.isEmpty, p.secretRef == nil { p.secretRef = "draft" }
        return await CapabilityProbe(secrets: secretStore).probe(p)
    }

    static let quickRoles = ["vision", "summary", "agent_chat", "episode", "title"]

    func quickProvider(for preset: ProviderPreset) -> AIProvider {
        var provider = config.providers.first {
            AIRuntime.sameEndpoint($0.baseURL, preset.baseURL) && $0.api == preset.api && $0.destination == preset.destination
        } ?? preset.makeProvider()
        provider.enabled = true
        return provider
    }

    /// Save only after discovery succeeds. A failed save must not replace the previous key.
    @discardableResult
    func connect(_ preset: ProviderPreset, key: String) async -> Bool {
        let key = key.trimmingCharacters(in: .whitespacesAndNewlines)
        var provider = quickProvider(for: preset)
        if let saved = config.provider(provider.providerID) {
            provider.secretRef = saved.secretRef
        }
        if !key.isEmpty, provider.secretRef == nil { provider.secretRef = "provider.\(provider.providerID)" }
        if preset.needsKey && key.isEmpty && !keyPresent.contains(provider.providerID) {
            error = L("还没有保存密钥")
            return false
        }
        let result = await trial(provider, key: key)
        guard !Task.isCancelled else { return false }
        guard result.reachable, !result.models.isEmpty else {
            error = result.error ?? L("这个模型服务没有可用模型")
            return false
        }
        var keyRollback: (() -> Void)?
        if !key.isEmpty, let ref = provider.secretRef {
            do {
                let previous = try secrets.secret(for: ref)
                try secrets.setSecret(key, for: ref)
                keyRollback = { [secrets] in
                    if let previous { try? secrets.setSecret(previous, for: ref) }
                    else { try? secrets.deleteSecret(for: ref) }
                }
            } catch {
                self.error = L("钥匙串写入失败：%@", error)
                return false
            }
        }
        let saved = commit { config in
            try config.upsert(provider)
            config.merge(probed: result.models, for: provider.providerID)
            for id in Self.quickRoles {
                var assignment = config.assignment(id) ?? RoleAssignment(role: id)
                guard assignment.engine == nil, assignment.model == nil else { continue }
                guard let model = Self.suggested(id, from: provider, in: config) else { continue }
                assignment.model = model
                assignment.fallback = config.allowedFallbacks(for: assignment)
                try config.setAssignment(assignment)
            }
        }
        if saved { reload() } else { keyRollback?() }
        return saved
    }

    private static func suggested(_ id: String, from provider: AIProvider, in config: ProviderConfig) -> ModelRef? {
        let models = config.models(of: provider.providerID)
        guard let task = ModelRoleInfo.info(id) else { return nil }
        if provider.baseURL == "https://api.siliconflow.cn/v1" {
            let model = id == "vision" ? "Qwen/Qwen3-VL-8B-Instruct" : "deepseek-ai/DeepSeek-V3.2"
            if let pick = models.first(where: { $0.modelID == model }) { return pick.ref }
        }
        return models.first {
            $0.modalities.contains("text") && (!task.needsImages || $0.supportsImages == true) &&
            (!task.needsTools || $0.supportsTools == true)
        }?.ref
    }

    func taskModelLabel(_ id: String) -> String {
        if let assignment = config.assignment(id), assignment.model != nil || assignment.engine != nil {
            return assignedName(for: id) ?? L("自动")
        }
        return L("自动")
    }

    func useAutomaticModel(for id: String) {
        commit { config in
            var assignment = config.assignment(id) ?? RoleAssignment(role: id)
            assignment.engine = nil
            assignment.model = Self.quickRoles.contains(id) ? config.providers.reversed().filter(\.enabled)
                .compactMap { Self.suggested(id, from: $0, in: config) }.first : nil
            assignment.fallback = config.allowedFallbacks(for: assignment)
            try config.setAssignment(assignment)
        }
    }

    // MARK: Roles

    func builtinEngine(for info: ModelRoleInfo) -> BuiltinEngine? {
        let assignment = config.assignment(info.id)
        guard assignment?.model == nil else { return nil }
        return info.engines.first { $0.id == assignment?.engine } ?? info.defaultEngine
    }

    func assignedName(for role: String) -> String? {
        if let ref = config.assignment(role)?.model {
            return config.model(ref)?.displayName ?? ref.modelID
        }
        return ModelRoleInfo.info(role).flatMap { builtinEngine(for: $0)?.title }
    }

    func assign(role: String, to ref: ModelRef?) {
        var a = config.assignment(role) ?? RoleAssignment(role: role)
        a.model = ref
        if ref != nil { a.engine = nil }
        commit { c in
            a.fallback = c.allowedFallbacks(for: a)
            try c.setAssignment(a)
        }
    }

    func addFallback(role: String, _ ref: ModelRef) {
        guard var a = config.assignment(role) else { return }
        if !a.fallback.contains(ref) { a.fallback.append(ref) }
        commit { try $0.setAssignment(a) }
    }

    func removeFallback(role: String, _ ref: ModelRef) {
        guard var a = config.assignment(role) else { return }
        a.fallback.removeAll { $0 == ref }
        commit { try $0.setAssignment(a) }
    }

    /// Picks a built-in engine for the role (e.g. system text recognition) instead of a model.
    func useEngine(role: String, _ engine: BuiltinEngine) {
        var a = config.assignment(role) ?? RoleAssignment(role: role)
        a.engine = engine.id; a.model = nil; a.fallback = []
        commit { try $0.setAssignment(a) }
    }

    func prompt(for role: String) -> String {
        let custom = config.assignment(role)?.prompt?.trimmingCharacters(in: .whitespacesAndNewlines)
        return (custom?.isEmpty == false ? custom : nil) ?? PromptCatalog.defaultPrompt(role)
    }

    func isCustomPrompt(_ role: String) -> Bool { config.assignment(role)?.prompt != nil }

    /// Saving the default text (or nothing) clears the override.
    func setPrompt(_ text: String, for role: String) {
        var a = config.assignment(role) ?? RoleAssignment(role: role)
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        a.prompt = trimmed.isEmpty || trimmed == PromptCatalog.defaultPrompt(role).trimmingCharacters(in: .whitespacesAndNewlines) ? nil : trimmed
        commit { try $0.setAssignment(a) }
    }

    func setLimits(role: String, _ limits: RoleLimits) {
        guard var a = config.assignment(role) else { return }
        a.limits = limits
        commit { try $0.setAssignment(a) }
    }

    var remoteModels: [AIModel] {
        config.models.filter { model in
            guard let provider = config.provider(model.providerID), provider.enabled else { return false }
            if provider.destination == .cloud { return true }
            let host = URL(string: provider.baseURL)?.host?.lowercased()
            return !["localhost", "127.0.0.1", "::1", "[::1]"].contains(host)
        }
    }

    func hasUSDQuote(_ model: AIModel) -> Bool {
        guard let cost = model.cost, cost.currency == "USD",
              let input = cost.perMtok.input, let output = cost.perMtok.output else { return false }
        return input.isFinite && output.isFinite && input >= 0 && output >= 0
    }

    var hasIncompleteRemoteAssignments: Bool {
        let remote = Dictionary(uniqueKeysWithValues: remoteModels.map { ($0.ref, $0) })
        return config.roles.contains { role in
            guard let ref = role.model, let model = remote[ref] else { return false }
            let needsContext = ModelRoleInfo.info(role.role)?.needsImages == true || model.supportsImages == true
            return !hasUSDQuote(model) || (needsContext && (model.contextWindow ?? 0) <= 0)
        }
    }

    @discardableResult
    func savePricing(for ref: ModelRef, input: Double, output: Double, contextWindow: Int?) -> Bool {
        guard input.isFinite, output.isFinite, input >= 0, output >= 0,
              contextWindow.map({ $0 > 0 }) ?? true else { return false }
        return commit { config in
            guard let index = config.models.firstIndex(where: { $0.ref == ref }) else { throw ConfigError.unknownModel(ref) }
            let existing = config.models[index].cost
            var prices = existing?.currency == "USD" ? existing?.perMtok ?? .init() : .init()
            prices.input = input
            prices.output = output
            config.models[index].cost = ModelCost(perMtok: prices, source: .manual)
            config.models[index].contextWindow = contextWindow
        }
    }

    // MARK: Usage

    func loadUsage(days: Int) async {
        let cal = Calendar.current
        let start = cal.date(byAdding: .day, value: -(days - 1), to: cal.startOfDay(for: Date())) ?? Date()
        if !AIRuntime.isTesting, let channel = TimelineService.shared.channel {
            struct Usage: Decodable { var calls: [AICallRecord] }
            if let result: Usage = try? await channel.post("/local/models", body: ["action": "usage"]) {
                calls = result.calls.filter { $0.startedMs >= Int64(start.timeIntervalSince1970 * 1000) }; return
            }
        }
        calls = await sink.calls(from: Int64(start.timeIntervalSince1970 * 1000), to: nowMs() + 1)
    }
}

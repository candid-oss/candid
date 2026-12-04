import Foundation
import Testing
@testable import AIProviders

private func config() -> ProviderConfig {
    let local = AIProvider(providerID: "local", name: "LM Studio", api: .openaiChat, baseURL: "http://localhost:1234/v1", destination: .onDevice)
    let nas = AIProvider(providerID: "nas", name: "NAS", api: .openaiChat, baseURL: "http://nas.local:8000/v1", destination: .selfHosted)
    let cloud = AIProvider(providerID: "cloud", name: "Anthropic", api: .anthropicMessages, baseURL: "https://api.anthropic.com", secretRef: "provider.cloud", destination: .cloud)
    return ProviderConfig(providers: [local, nas, cloud], models: [
        AIModel(providerID: "local", modelID: "qwen"), AIModel(providerID: "nas", modelID: "big"), AIModel(providerID: "cloud", modelID: "claude")
    ])
}

@Suite struct FallbackRuleTests {
    @Test func onDeviceRoleRefusesCloudAndSelfHostedFallback() throws {
        var c = config()
        let local = ModelRef(providerID: "local", modelID: "qwen")
        for bad in [ModelRef(providerID: "cloud", modelID: "claude"), ModelRef(providerID: "nas", modelID: "big")] {
            let assignment = RoleAssignment(role: "summary", model: local, fallback: [bad])
            #expect(throws: ConfigError.self) { try c.setAssignment(assignment) }
            #expect(c.allowedFallbacks(for: assignment).isEmpty)
        }
        #expect(c.roles.isEmpty)
    }

    @Test func cloudRoleMayFallBackToMoreLocal() throws {
        var c = config()
        let cloud = ModelRef(providerID: "cloud", modelID: "claude")
        try c.setAssignment(RoleAssignment(role: "agent_chat", model: cloud, fallback: [ModelRef(providerID: "nas", modelID: "big"), ModelRef(providerID: "local", modelID: "qwen")]))
        let assignment = try #require(c.assignment("agent_chat"))
        #expect(assignment.fallback == [ModelRef(providerID: "nas", modelID: "big"), ModelRef(providerID: "local", modelID: "qwen")])
        #expect(c.allowedFallbacks(for: assignment) == assignment.fallback)
    }

    @Test func changingDestinationDropsNowIllegalFallbacks() throws {
        var c = config()
        let nas = ModelRef(providerID: "nas", modelID: "big")
        try c.setAssignment(RoleAssignment(role: "summary", model: nas, fallback: [ModelRef(providerID: "local", modelID: "qwen")]))
        var local = try #require(c.provider("local")); local.destination = .cloud
        try c.upsert(local)
        #expect(c.assignment("summary")?.fallback.isEmpty == true)
    }
}

@Suite struct PersistenceTests {
    @Test func secretsNeverReachConfigFileOrUsageLog() async throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "aip-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let store = JSONFileProviderConfigStore(url: dir.appending(path: "config.json"))
        let secrets = InMemorySecretStore()
        let secret = "sk-ant-VERY-SECRET-VALUE"
        var c = config()
        let ref = try #require(c.provider("cloud")?.secretRef)
        try secrets.setSecret(secret, for: ref)
        try store.save(c)
        let text = try String(contentsOf: store.url, encoding: .utf8)
        #expect(!text.contains(secret) && text.contains("provider.cloud"))
        #expect(try store.load() == c)
        let mode = try FileManager.default.attributesOfItem(atPath: store.url.path)[.posixPermissions] as? Int
        #expect(mode == 0o600)

        let log = JSONLUsageSink(url: dir.appending(path: "calls.jsonl"))
        await log.record(AICallRecord(startedMs: 1000, feature: "t", providerID: "cloud", modelID: "claude", destination: .cloud, status: .ok))
        await log.record(AICallRecord(startedMs: 2000, feature: "t", providerID: "cloud", modelID: "claude", destination: .cloud, status: .error, errorCode: "http_500"))
        let reread = JSONLUsageSink(url: dir.appending(path: "calls.jsonl"))
        #expect(await reread.calls(from: 0, to: 3000).count == 2)
        #expect(await reread.calls(from: 1500, to: 3000).first?.errorCode == "http_500")
        c.providers[0].enabled = false
        try store.save(c)
        #expect(try store.load().providers[0].enabled == false)
    }

    @Test func rejectsCredentialsInProviderFields() throws {
        func make(_ url: String = "https://api.example.com/v1", headers: [String: String] = [:]) -> AIProvider {
            AIProvider(name: "x", api: .openaiChat, baseURL: url, destination: .cloud, headers: headers)
        }
        #expect(throws: ConfigError.self) { try ProviderConfig.validate(make(headers: ["Authorization": "Bearer abc"])) }
        #expect(throws: ConfigError.self) { try ProviderConfig.validate(make(headers: ["x-api-key": "abc"])) }
        #expect(throws: ConfigError.self) { try ProviderConfig.validate(make("https://user:pw@api.example.com/v1")) }
        #expect(throws: ConfigError.self) { try ProviderConfig.validate(make("https://api.example.com/v1?api_key=abc")) }
        #expect(throws: ConfigError.self) { try ProviderConfig.validate(make("not a url")) }
        #expect(throws: Never.self) { try ProviderConfig.validate(make(headers: ["HTTP-Referer": "https://candid.local"])) }
        // The file store refuses to write them too.
        let store = JSONFileProviderConfigStore(url: FileManager.default.temporaryDirectory.appending(path: "aip-\(UUID().uuidString).json"))
        #expect(throws: ConfigError.self) { try store.save(ProviderConfig(providers: [make(headers: ["Authorization": "x"])])) }
    }

    @Test func rowEncodesWithTableColumnNamesAndNoContent() throws {
        let row = AICallRecord(startedMs: 5, feature: "f", client: .pi, providerID: "p", modelID: "m", destination: .selfHosted,
                               inputTokens: 1, costSource: .unknown, status: .cancelled)
        let o = bodyJSON(try JSONEncoder().encode(row))
        let expected: Set<String> = ["call_id", "started_ms", "feature", "client", "provider_id", "model_id", "destination", "input_tokens", "cost_source", "status"]
        #expect(expected.isSubset(of: Set(o.keys)))
        #expect(o["client"] as? String == "pi" && o["destination"] as? String == "self_hosted" && o["status"] as? String == "cancelled")
        #expect(!o.keys.contains { $0.contains("prompt") || $0.contains("response_text") || $0.contains("content") })
    }

    @Test func probeMergeKeepsManualCostAndReferencedModels() throws {
        var c = config()
        c.models[0].cost = ModelCost(perMtok: .init(input: 7, output: 9), source: .manual)
        try c.setAssignment(RoleAssignment(role: "summary", model: ModelRef(providerID: "local", modelID: "qwen")))
        c.merge(probed: [AIModel(providerID: "local", modelID: "qwen", cost: ModelCost(perMtok: .init(input: 1, output: 1), source: .catalog)),
                         AIModel(providerID: "local", modelID: "new")], for: "local")
        #expect(c.model(ModelRef(providerID: "local", modelID: "qwen"))?.cost?.perMtok.input == 7)
        #expect(c.models(of: "local").count == 2)
        c.merge(probed: [AIModel(providerID: "local", modelID: "new")], for: "local")
        #expect(c.model(ModelRef(providerID: "local", modelID: "qwen")) != nil, "role still references it")
    }
}

@Suite struct UsageSummaryTests {
    @Test func separatesReportedEstimatedAndUnknown() {
        func row(_ ms: Int64, _ feature: String, _ src: CostSource?, _ cost: Double?, status: CallStatus = .ok) -> AICallRecord {
            AICallRecord(startedMs: ms, feature: feature, providerID: "p", modelID: "m", destination: .cloud, inputTokens: 10, outputTokens: 5,
                         cacheReadTokens: 2, cost: cost, currency: cost == nil ? nil : "USD", costSource: src, status: status)
        }
        let day = Int64(86_400_000)
        let calls = [row(0, "a", .provider, 1.0), row(1, "a", .estimated, 0.5), row(day * 3, "b", .unknown, nil), row(day * 3, "b", .unknown, nil, status: .error)]
        var cal = Calendar(identifier: .gregorian); cal.timeZone = TimeZone(identifier: "UTC")!
        let t = UsageSummary.totals(calls)
        #expect(t.calls == 4 && t.failed == 1 && t.inputTokens == 40 && t.outputTokens == 20 && t.cacheTokens == 8)
        #expect(t.reportedCost == ["USD": 1.0] && t.estimatedCost == ["USD": 0.5] && t.unknownCostCalls == 1)
        #expect(UsageSummary.grouped(calls, by: .day, calendar: cal).map(\.key) == ["1970-01-01", "1970-01-04"])
        #expect(UsageSummary.grouped(calls, by: .feature).first?.key == "a" || UsageSummary.grouped(calls, by: .feature).count == 2)
    }
}

import AIProviders
import DesktopPlatform
import Foundation
import Testing
@testable import Candid

@MainActor @Test func modelBridgeCallsALoopbackModelThroughTheCoreAndReadsItsLedger() async throws {
    let root = URL(fileURLWithPath: "/tmp", isDirectory: true)
        .appendingPathComponent("cb-" + String(UUID().uuidString.prefix(8)), isDirectory: true)
    defer { TestCore.finish(root) }
    let channel = try #require(try await TestCore.ready(root, cutover: false).channel)
    let node = try #require(PiAgentTests.nodeForTests)
    let (stub, port) = try PiAgentTests.startMockModel(node)
    defer { if stub.isRunning { stub.terminate() } }
    let provider = AIProvider(providerID: "bridge-fixture", name: "SYNTHETIC bridge", api: .openaiChat,
                              baseURL: "http://127.0.0.1:\(port)/v1", destination: .onDevice)
    let model = AIModel(providerID: provider.providerID, modelID: "test-vision")
    let config = ProviderConfig(providers: [provider], models: [model],
                                roles: [RoleAssignment(role: "vision", model: model.ref)])
    let runtime = AIRuntime(store: InMemoryProviderConfigStore(config), secrets: InMemorySecretStore(),
                            sink: InMemoryUsageSink(), coreChannel: { channel })
    let request = ChatRequest(messages: [.init(.user, "SYNTHETIC image",
                                                images: [.init(data: Data([0xFF, 0xD8, 0xFF]))])])
    let response = try await runtime.client.complete(request, role: "vision", context: .init(feature: "vision"))
    #expect(response.text == "好的。")
    #expect(response.usage.input == 10)
    #expect(response.finishReason == "stop" && response.servedModel == model.modelID)
    struct Usage: Decodable { let calls: [AICallRecord] }
    let ledger: Usage = try await channel.post("/local/models", body: ["action": "usage"])
    #expect(ledger.calls.count == 1)
    let call = try #require(ledger.calls.first)
    #expect(call.callID == response.callID)
    #expect(call.providerID == provider.providerID && call.modelID == model.modelID)
    #expect(call.status == .ok && call.feature == "vision" && call.client == .app)

    let image = Data([0xFF, 0xD8, 0xFF])
    let prepared = try DesktopVisionClient.prepare(image, prompt: "[截断] SYNTHETIC image")
    let truncated = try await runtime.client.complete(
        ChatRequest(messages: [.init(.user, prepared.instruction, images: [.init(data: prepared.image)])]),
        role: "vision", context: .init(feature: "vision"))
    #expect(truncated.finishReason == "length")
    #expect(throws: DesktopRecognitionError.incompleteLayout) {
        try DesktopVisionClient.finish(truncated.text, finishReason: truncated.finishReason,
                                       source: truncated.servedModel ?? "vision", prepared: prepared)
    }
}

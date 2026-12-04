public struct CallContext: Sendable {
    public var feature: String
    public var runID: String?
    public var modelRole: String?

    public init(feature: String, runID: String? = nil) {
        self.feature = feature
        self.runID = runID
    }
}

/// Sends the user's model choice through the private bridge. The core owns transport, policy and accounting.
public final class AIClient: Sendable {
    public typealias CoreComplete = @Sendable (ChatRequest, ModelRef, CallContext) async throws -> ChatResponse
    private let configStore: ProviderConfigStore
    private let coreComplete: CoreComplete

    public init(configStore: ProviderConfigStore, coreComplete: @escaping CoreComplete) {
        self.configStore = configStore
        self.coreComplete = coreComplete
    }

    public func complete(_ request: ChatRequest, model: ModelRef, context: CallContext) async throws -> ChatResponse {
        try await coreComplete(request, model, context)
    }

    public func complete(_ request: ChatRequest, role: String, context: CallContext) async throws -> ChatResponse {
        let config = try configStore.load()
        guard let model = config.assignment(role)?.model else { throw AIError.roleUnassigned(role) }
        var routed = context
        routed.modelRole = role
        return try await complete(request, model: model, context: routed)
    }
}

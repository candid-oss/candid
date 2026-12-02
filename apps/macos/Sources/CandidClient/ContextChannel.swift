import Foundation

public struct ContextRead<Response: Decodable & Sendable>: Encodable, Sendable {
    private let action: String
    private var date: String?
    private var id: String?
    private var cursor: String?
    private var owner: ContextOwner?
    private var state: String?
    private var entries: [String]?
    private var level: ContextEntryLevel?
    private var kind: String?
    private var revision: Int?
    private var revision_fingerprint: String?
    private var span: ReferenceSpan?

    private struct ReferenceSpan: Encodable, Sendable {
        let start: Int
        let end: Int
        let unit: String?
        let field: String?
        let chunk_ord: Int?
    }

    private init(action: String) { self.action = action }

    public static func today(_ date: String) -> Self where Response == ContextToday {
        var request = Self(action: "today")
        request.date = date
        return request
    }

    public static func dayBlocks(_ date: String, cursor: String? = nil) -> Self where Response == ContextPage<ContextBlock> {
        var request = Self(action: "day_blocks")
        request.date = date
        request.cursor = cursor
        return request
    }

    /// Every block of a local date as the timeline draws it: names, main lines and sentences, no references. App only.
    public static func dayTimeline(_ date: String, cursor: String? = nil) -> Self where Response == ContextTimelinePage {
        var request = Self(action: "day_timeline")
        request.date = date
        request.cursor = cursor
        return request
    }

    public static func workThread(_ id: String) -> Self where Response == ContextThread {
        var request = Self(action: "work_thread")
        request.id = id
        return request
    }

    public static func loops(owner: ContextOwner, cursor: String? = nil) -> Self where Response == ContextPage<ContextLoop> {
        var request = Self(action: "loops")
        request.owner = owner
        request.state = ContextLoopState.open.rawValue
        request.cursor = cursor
        return request
    }

    public static func workThreads(cursor: String? = nil) -> Self where Response == ContextPage<ContextThread> {
        var request = Self(action: "work_threads")
        request.state = "active"
        request.cursor = cursor
        return request
    }

    public static func aboutMe(
        entries: [String]? = nil, level: ContextEntryLevel = .line, cursor: String? = nil
    ) -> Self where Response == ContextPage<ContextEntry> {
        var request = Self(action: "about_me")
        request.entries = entries
        request.level = level
        request.cursor = cursor
        return request
    }

    public static func reference(_ ref: ContextRef) -> Self where Response == ContextReferenceResult {
        var request = Self(action: "context_reference")
        request.id = ref.id
        request.kind = ref.kind
        request.revision = ref.revision
        request.revision_fingerprint = ref.revisionFingerprint
        if let span = ref.span {
            request.span = ReferenceSpan(start: span.start, end: span.end, unit: span.unit,
                                         field: span.field, chunk_ord: span.chunkOrd)
        }
        return request
    }

    public func decode(_ data: Data) throws -> Response {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Response.self, from: data)
    }
}

extension ContextRead where Response == ContextNow {
    public static var now: Self { Self(action: "now") }
}

extension ContextRead where Response == ContextStatusGlance {
    public static var glance: Self { Self(action: "status_glance") }
}

extension ContextRead where Response == ContextColdStart {
    public static var coldStart: Self { Self(action: "coldstart") }
}

extension ContextRead where Response == ContextPage<ContextAttention> {
    public static var attention: Self { Self(action: "attention") }
}

extension ContextRead where Response == ContextCollaborationProfile {
    public static var collaborationProfile: Self { Self(action: "collaboration_profile") }
}

public enum ContextWrite: Encodable, Equatable, Sendable {
    case note(content: String, target: String?)
    case correct(target: String, text: String)
    case deny(target: String)
    case audience(target: String, level: ContextAudience)
    case completeLoop(id: String)
    case abandonLoop(id: String)
    case undo(changeNote: String)
    case answer(question: String, version: Int, choice: String)
    case mute(kind: String)

    private enum CodingKeys: String, CodingKey {
        case action, target, kind, content, text, level, id, state, question, choice, version
        case changeNote = "change_note"
    }

    public func encode(to encoder: any Encoder) throws {
        var body = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .note(content, target):
            try body.encode("note", forKey: .action)
            try body.encode("statement", forKey: .kind)
            try body.encode(content, forKey: .content)
            try body.encodeIfPresent(target, forKey: .target)
        case let .correct(target, text):
            try body.encode("correct", forKey: .action)
            try body.encode(target, forKey: .target)
            try body.encode(text, forKey: .text)
        case let .deny(target):
            try body.encode("deny", forKey: .action)
            try body.encode(target, forKey: .target)
        case let .audience(target, level):
            try body.encode("audience", forKey: .action)
            try body.encode(target, forKey: .target)
            try body.encode(level, forKey: .level)
        case .completeLoop(let id), .abandonLoop(let id):
            try body.encode("loop_state", forKey: .action)
            try body.encode(id, forKey: .id)
            try body.encode(self == .completeLoop(id: id) ? ContextLoopState.completed : .abandoned, forKey: .state)
        case .undo(let changeNote):
            try body.encode("undo", forKey: .action)
            try body.encode(changeNote, forKey: .changeNote)
        case let .answer(question, version, choice):
            try body.encode("answer", forKey: .action)
            try body.encode(question, forKey: .question)
            try body.encode(version, forKey: .version)
            try body.encode(choice, forKey: .choice)
        case .mute(let kind):
            try body.encode("mute", forKey: .action)
            try body.encode(kind, forKey: .kind)
        }
    }
}

/// Live and synthetic App surfaces share encoding, decoding and write error handling.
public struct ContextChannel: Sendable {
    private let exchange: @Sendable (Data) async throws -> Data

    public init(exchange: @escaping @Sendable (Data) async throws -> Data) {
        self.exchange = exchange
    }

    public func read<Response>(_ request: ContextRead<Response>) async throws -> Response {
        try request.decode(try await exchange(JSONEncoder().encode(request)))
    }

    public func publishCollaborationProfile(preview: String, expectedVersion: Int) async throws {
        struct Publish: Encodable {
            let action = "publish_collaboration_profile"
            var preview_key: String
            var expected_version: Int
        }
        _ = try await exchange(JSONEncoder().encode(Publish(preview_key: preview, expected_version: expectedVersion)))
    }

    public func write(_ request: ContextWrite) async throws {
        _ = try await exchange(JSONEncoder().encode(request))
    }
}

extension LocalChannel {
    public var context: ContextChannel {
        ContextChannel { body in
            try await send("POST", "/local/context", body: body).checked()
        }
    }
}

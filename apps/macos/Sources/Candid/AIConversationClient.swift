import CandidClient
import CandidLocalization
import Foundation

/// The App's conversation protocol. This client is ready for the core storage route and uses the existing local socket.
struct AIConversationClient: Sendable {
    static let path = "/local/ai-conversations"
    static let maxBodyBytes = 1 << 20

    struct Header: Decodable, Sendable, Identifiable {
        let id: UUID
        let title: String
        let created: Date
        let updated: Date
        let revision: UInt64
        let message_count: Int
        let preview: String
        let reference_count: Int
    }

    struct List: Decodable, Sendable {
        let conversations: [Header]
        let next_cursor: String?
    }

    struct Page: Decodable, Sendable {
        let conversation: Header
        let messages: [AIChatMessage]
        let next_cursor: String?
    }

    private struct Revision: Decodable { let revision: UInt64 }
    private struct Deleted: Decodable { let deleted: UUID }

    struct ImportReceipt: Decodable {
        let id: UUID
        let messages: Int
        let imported: Bool
    }

    private enum Action: String, Encodable {
        case list, read, create, update, rename, delete
        case importLegacy = "import_legacy"
        case compactManagedPi = "compact_managed_pi"
    }

    private struct Request: Encodable {
        let action: Action
        var id: UUID? = nil
        var title: String? = nil
        var created: Date? = nil
        var query: String? = nil
        var cursor: String? = nil
        var limit: Int? = nil
        var expected_revision: UInt64? = nil
        var messages: [AIChatMessage]? = nil
        var upsert: [AIChatMessage]? = nil
        var remove: [UUID]? = nil
        var staging_id: UUID? = nil
        var expected_id: UUID? = nil
    }

    private let send: @Sendable (String, String, Data) async throws -> Data

    init(channel: LocalChannel) {
        self.init { method, path, body in
            // Allow room for HTTP headers while bounding the transport buffer.
            try await channel.send(method, path, body: body, maxResponseBytes: Self.maxBodyBytes + 16 * 1024).checked()
        }
    }

    /// Shared by the real socket and the local protocol tests.
    init(send: @escaping @Sendable (String, String, Data) async throws -> Data) {
        self.send = send
    }

    func list(query: String? = nil, cursor: String? = nil, limit: Int? = nil) async throws -> List {
        try await post(Request(action: .list, query: query, cursor: cursor, limit: limit))
    }

    func read(_ id: UUID, cursor: String? = nil, limit: Int? = nil) async throws -> Page {
        let page: Page = try await post(Request(action: .read, id: id, cursor: cursor, limit: limit))
        guard page.conversation.id == id else { throw CoreError.badResponse }
        return page
    }

    func create(_ id: UUID, title: String, created: Date, messages: [AIChatMessage]) async throws -> UInt64 {
        let result: Revision = try await post(Request(action: .create, id: id, title: title, created: created, messages: messages))
        return result.revision
    }

    func update(_ id: UUID, revision: UInt64, upsert: [AIChatMessage], remove: [UUID]) async throws -> UInt64 {
        let result: Revision = try await post(Request(action: .update, id: id, expected_revision: revision, upsert: upsert, remove: remove))
        return result.revision
    }

    func rename(_ id: UUID, revision: UInt64, title: String) async throws -> UInt64 {
        let result: Revision = try await post(Request(action: .rename, id: id, title: title, expected_revision: revision))
        return result.revision
    }

    func delete(_ id: UUID, revision: UInt64) async throws {
        let result: Deleted = try await post(Request(action: .delete, id: id, expected_revision: revision))
        guard result.deleted == id else { throw CoreError.badResponse }
    }

    func importLegacy(staged id: UUID, expected: UUID) async throws -> ImportReceipt {
        try await post(Request(action: .importLegacy, staging_id: id, expected_id: expected))
    }

    func compactManagedPi(staged id: UUID) async throws -> Bool {
        struct Result: Decodable { let compacted: Bool }
        let result: Result = try await post(Request(action: .compactManagedPi, staging_id: id))
        return result.compacted
    }

    private func post<Response: Decodable>(_ request: Request) async throws -> Response {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .custom { date, output in
            var value = output.singleValueContainer()
            try value.encode(date.formatted(Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
        }
        let body = try encoder.encode(request)
        guard body.count <= Self.maxBodyBytes else {
            throw CoreError.service(status: 413, code: "too_large", message: L("时间线核心返回 %@", 413))
        }
        let response = try await send("POST", Self.path, body)
        guard response.count <= Self.maxBodyBytes else { throw CoreError.badResponse }

        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .custom { input in
            let value = try input.singleValueContainer()
            let text = try value.decode(String.self)
            if let date = try? Date.ISO8601FormatStyle(includingFractionalSeconds: true).parse(text) { return date }
            return try Date.ISO8601FormatStyle().parse(text)
        }
        return try decoder.decode(Response.self, from: response)
    }
}

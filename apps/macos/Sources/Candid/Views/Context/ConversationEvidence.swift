import CandidClient
import CandidLocalization
import Foundation

/// Resolves an existing Pi event citation through the App's authorized
/// get_event read. Versioned context references use their own I4 projection.
enum ConversationEvidence {
    private struct Request: Encodable {
        let event_id: String
        let include = ["text"]
    }

    private struct Response: Decodable {
        struct Event: Decodable {
            struct App: Decodable { let name: String }
            let event_id: String
            let kind: String
            let start: String?
            let title: String?
            let app: App?
        }

        struct Paragraph: Decodable {
            let event_id: String
            let text: String
        }

        let event: Event
        let paragraphs: [Paragraph]
    }

    static func read(_ id: String, via channel: LocalChannel) async throws -> ContextEvidenceRecord? {
        let response: Response
        do {
            response = try await channel.post("/v1/get_event", body: Request(event_id: id))
        } catch CoreError.service(403, _, _) {
            return nil
        } catch CoreError.service(404, _, _) {
            return nil
        }
        guard response.event.event_id == id, let time = AgendaDate.parse(response.event.start) else { return nil }
        let body = response.paragraphs.lazy.filter { $0.event_id == id }.prefix(3).map(\.text).joined(separator: "\n\n")
        let source = response.event.kind.split(separator: ".").first.map(String.init) ?? response.event.kind
        return ContextEvidenceRecord(ref: ContextRef(id: id, kind: response.event.kind, revision: 1),
                                     source: source, title: response.event.title ?? response.event.app?.name ?? L("记录"),
                                     excerpt: body.isEmpty ? nil : String(body.prefix(1_200)), time: time,
                                     availability: .original)
    }

    static func access(via channel: LocalChannel) -> ContextEvidenceAccess {
        ContextEvidenceAccess(rechecksOnDataChange: true) { ref in
            if ref.revisionFingerprint != nil || ["observation", "note"].contains(ref.kind) {
                return try await ContextEvidenceAccess.versioned(via: channel.context).resolve(ref)
            }
            guard ref.revision == 1, ref.span == nil else { return nil }
            return try await read(ref.id, via: channel)
        }
    }

    @MainActor static func openLink(_ url: URL, using model: AIPageModel) -> Bool {
        guard url.scheme == AIMarkdown.recordScheme, let id = url.host() else { return false }
        Task { await model.openRecord(id) }
        return true
    }
}

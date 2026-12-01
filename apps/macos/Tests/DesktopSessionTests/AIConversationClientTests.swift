import CandidClient
import Foundation
import Testing
@testable import Candid

struct AIConversationClientTests {
    private let id = UUID(uuidString: "7076C3B8-7B23-46D0-AE43-A262989A3B2B")!

    @Test func sendsTypedRequestsAndReadsTheCoreFixture() async throws {
        let fixture = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../core/fixtures/ai-chats/read-page.json").standardizedFileURL
        let pageResponse = try Data(contentsOf: fixture)
        let chatID = id
        let client = AIConversationClient { method, path, body in
            #expect(method == "POST" && path == "/local/ai-conversations")
            let fields = try #require(try JSONSerialization.jsonObject(with: body) as? [String: Any])
            let action = try #require(fields["action"] as? String)
            if action != "list" {
                #expect((fields["id"] as? String).flatMap(UUID.init(uuidString:)) == chatID)
            }
            switch action {
            case "list":
                #expect(fields["query"] as? String == "合成")
                return Data(#"{"conversations":[],"next_cursor":null}"#.utf8)
            case "read":
                #expect(fields["limit"] as? Int == 1)
                #expect(fields["cursor"] as? String == "synthetic-cursor")
                return pageResponse
            case "create":
                #expect(fields["title"] as? String == "合成")
                #expect(fields["created"] as? String == "2026-11-03T09:00:00.125Z")
                #expect((fields["messages"] as? [Any])?.count == 1)
                return Data(#"{"revision":1}"#.utf8)
            case "update":
                #expect(fields["expected_revision"] as? Int == 1)
                #expect((fields["upsert"] as? [Any])?.count == 1)
                #expect((fields["remove"] as? [Any])?.isEmpty == true)
                return Data(#"{"revision":2}"#.utf8)
            case "rename":
                #expect(fields["title"] as? String == "合成改名")
                #expect(fields["expected_revision"] as? Int == 2)
                return Data(#"{"revision":3}"#.utf8)
            case "delete":
                #expect(fields["expected_revision"] as? Int == 3)
                return Data("{\"deleted\":\"\(chatID.uuidString)\"}".utf8)
            default:
                Issue.record("unexpected synthetic action \(action)")
                throw CoreError.badResponse
            }
        }
        #expect(try await client.list(query: "合成").conversations.isEmpty)
        let page = try await client.read(id, cursor: "synthetic-cursor", limit: 1)
        #expect(page.conversation.id == id && page.conversation.revision == 2)
        #expect(page.conversation.message_count == 5 && page.next_cursor == "synthetic-next-page")
        let message = try #require(page.messages.first)
        #expect(message.summaryOnly == true && message.references == ["synthetic-meeting"])

        let draft = AIChatMessage(role: .user, text: "合成")
        #expect(try await client.create(id, title: "合成", created: page.conversation.updated, messages: [draft]) == 1)
        #expect(try await client.update(id, revision: 1, upsert: [draft], remove: []) == 2)
        #expect(try await client.rename(id, revision: 2, title: "合成改名") == 3)
        try await client.delete(id, revision: 3)
    }

    @Test func checksBodySizeBeforeWritingToTheSocket() async {
        let client = AIConversationClient { _, _, _ in
            Issue.record("an oversized request reached the transport")
            return Data()
        }
        let draft = AIChatMessage(role: .user, text: String(repeating: "甲", count: AIConversationClient.maxBodyBytes))
        await #expect(throws: CoreError.self) {
            _ = try await client.create(id, title: "合成", created: Date(), messages: [draft])
        }
    }
}

extension AIConversationClientTests {
    @MainActor @Test(arguments: [false, true])
    func migratedHistoryReadsFromCoreAndRetiresTheVerifiedFile(wasPreviouslySummarized: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("e6-test-" + UUID().uuidString.prefix(8))
        defer { TestCore.finish(root); try? FileManager.default.removeItem(at: root) }
        let legacy = root.appendingPathComponent("legacy", isDirectory: true)
        try FileManager.default.createDirectory(at: legacy, withIntermediateDirectories: true)
        let fixture = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../core/fixtures/ai-chats/legacy/7076C3B8-7B23-46D0-AE43-A262989A3B2B.json").standardizedFileURL
        let old = legacy.appendingPathComponent(fixture.lastPathComponent)
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        var archived = try decoder.decode(AIConversation.self, from: Data(contentsOf: fixture))
        archived.messages[1].at = Date().addingTimeInterval(-31 * 86_400)
        if wasPreviouslySummarized {
            archived.messages[1].text = "【合成】会议确定了样例交付日期。[[s…"
            archived.messages[1].summaryOnly = true
            archived.messages[1].references = ["synthetic-meeting"]
        }
        try AIConversationStore(directory: legacy).save(archived)
        let channel = try #require(try await TestCore.ready(root, cutover: false).channel)
        let history = AIConversationHistory(legacyDirectory: legacy)
        try await history.refresh(channel, allowStandardMigration: false)
        let conversation = try await history.open(id, channel: channel)
        try #require(conversation.messages.count == 5)
        let summary = conversation.messages[1]
        #expect(summary.summaryOnly == true)
        #expect(summary.text == "【合成】会议确定了样例交付日期。")
        #expect(summary.references == ["synthetic-meeting"])
        let rendered = AIMarkdownView.styled(AIMarkdown.citations(summary.replyMarkdown) { _ in "合成会议" })
        #expect(String(rendered.characters).contains(summary.text))
        #expect(!String(rendered.characters).contains("[["))
        #expect(rendered.runs.compactMap(\.link).map(\.absoluteString) == ["candid-record://synthetic-meeting"])
        #expect(!FileManager.default.fileExists(atPath: old.path))
        try await history.rename(id, title: "【合成】已修改", channel: channel)
        #expect(try await history.open(id, channel: channel).title == "【合成】已修改")
        try await history.delete(id, channel: channel)
        #expect(history.conversations.isEmpty)
    }
}

import Foundation
import Testing
@testable import Candid

struct AIConversationMigrationFixtureTests {
    @Test func legacyFixtureOpensWithStableIdentityAndToolMetadata() throws {
        let directory = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../../../core/fixtures/ai-chats/legacy", isDirectory: true)
            .standardizedFileURL
        let conversations = AIConversationStore(directory: directory).list()
        #expect(conversations.count == 1)

        let conversation = try #require(conversations.first)
        #expect(conversation.id.uuidString == "7076C3B8-7B23-46D0-AE43-A262989A3B2B")
        try #require(conversation.messages.map(\.role) == [.user, .assistant, .note, .user, .assistant])
        #expect(conversation.messages[0].context.map(\.id) == ["record:synthetic-meeting"])
        #expect(conversation.messages[1].calls == nil)
        #expect(conversation.messages[1].stopped == nil)

        let last = try #require(conversation.messages.last)
        #expect(last.id.uuidString == "5B7BBE4D-4521-49D3-8CCE-71921BC8D367")
        #expect(last.at.timeIntervalSince(conversation.messages[1].at) == 259_198)
        #expect(last.actions.first?.id == "synthetic-write")
        #expect(last.calls?.first?.records.first?.eventID == "synthetic-note")
        #expect(last.stopped == true)
        #expect(conversation.recordCount == 2)
    }
}

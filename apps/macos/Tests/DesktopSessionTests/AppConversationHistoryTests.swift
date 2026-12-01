import CandidClient
import Foundation
import Testing
@testable import Candid

@MainActor @Suite struct AppConversationHistoryTests {
    @Test func sharedAppModelListsAndReopensHistoryFromItsCore() async throws {
        let root = URL(fileURLWithPath: "/tmp/i3history-" + UUID().uuidString.prefix(8), isDirectory: true)
        defer { TestCore.finish(root) }
        let core = try await TestCore.ready(root, cutover: false)
        let channel = try #require(core.channel)
        let session = DesktopSession(isDemo: true, dataRoot: root.appendingPathComponent("capture"), core: core)
        let saved = AIConversation(title: "SYNTHETIC App history", messages: [
            AIChatMessage(role: .user, text: "SYNTHETIC question from an earlier launch"),
            AIChatMessage(role: .assistant, text: "SYNTHETIC earlier answer")
        ])
        _ = try await AIConversationClient(channel: channel).create(saved.id, title: saved.title, created: saved.created,
                                                                    messages: saved.messages)

        let model = FloatingAssistant.makeModel(session: session, channel: { channel })
        await model.refresh()
        let history = AIHistoryGroups.make(model.history, now: Date(), query: "earlier answer")
        let listed = try #require(history.groups.flatMap(\.items).first)
        #expect(listed.id == saved.id)
        await model.open(listed)
        #expect(model.conversation.messages.map(\.text) == saved.messages.map(\.text))
        #expect(!FileManager.default.fileExists(atPath: root.appendingPathComponent("capture/AI/conversations").path))
    }
}

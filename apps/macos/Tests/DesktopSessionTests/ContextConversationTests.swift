import CandidClient
import Foundation
import Testing
@testable import Candid

@MainActor @Suite struct ContextConversationTests {
    @Test func todayAndFloatingUseCoreHistoryWithoutSharingUnsentInput() async throws {
        let root = temporaryRoot()
        defer { TestCore.finish(root) }
        let channel = try #require(try await TestCore.ready(root, cutover: false).channel)
        let session = DesktopSession(isDemo: true, dataRoot: root.appendingPathComponent("capture"))
        let media = MediaWorkspaceStore(profile: root.appendingPathComponent("media"), demoRecords: [])
        let agent = FakeChatAgent()
        agent.script = [.assistantMessage("SYNTHETIC answer"), .settled(aborted: false)]
        let model = FloatingAssistant.makeModel(session: session, channel: { channel }, agent: agent)
        let assistant = FloatingAssistant(session: session, media: media, ai: model)

        let selectedDay = try #require(Calendar.current.date(byAdding: .day, value: -2, to: Date()))
        let dayKey = ContextDates.key(selectedDay)
        let currentDayItem = AIContextItem(id: "record:synthetic-today", kind: "Record", title: "SYNTHETIC attachment")
        model.ask(currentDayItem)
        model.draft = "SYNTHETIC question"
        await model.send(in: .day(selectedDay))
        let id = model.conversation.id
        #expect(agent.prompts.first?.contains(dayKey) == true)
        #expect(model.conversation.messages.first?.text == "SYNTHETIC question")
        #expect(model.conversation.messages.first?.context.map(\.id) == [currentDayItem.id, "conversation-day:" + dayKey])

        let unsent = AIContextItem(id: "record:unsent", kind: "Record", title: "SYNTHETIC unsent attachment")
        model.ask(unsent)
        model.draft = "SYNTHETIC unsent draft"
        assistant.draft = "SYNTHETIC question"
        await assistant.ask()
        #expect(model.draft == "SYNTHETIC unsent draft")
        #expect(model.context == [unsent])
        #expect(assistant.draft.isEmpty)
        let exchange = try #require(assistant.exchange)
        #expect(exchange.question.id != model.conversation.messages.first?.id)
        #expect(exchange.answer?.text == "SYNTHETIC answer")
        let moment = try #require(exchange.question.context.first)
        #expect(exchange.question.context.count == 1 && moment.id.hasPrefix("conversation-now:"))
        #expect(agent.prompts.last?.contains(moment.title) == true)
        #expect(agent.prompts.last?.contains("record:unsent") == false)

        #expect(await model.newConversation())
        let client = AIConversationClient(channel: channel)
        let saved = try await client.read(id)
        #expect(saved.messages.map(\.role) == [.user, .assistant, .user, .assistant])
        #expect(saved.messages.first?.context.last?.title == dayKey)
        #expect(saved.messages[2].context == [moment])
        let listed = try #require(model.history.first(where: { $0.id == id }))
        await model.open(listed)
        #expect(model.conversation.messages == saved.messages)
        #expect(!FileManager.default.fileExists(atPath: root.appendingPathComponent("capture/AI/conversations").path))
    }

    @Test func selectedLocalDayIncludesAClockChange() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try #require(TimeZone(identifier: "America/Los_Angeles"))
        let day = try #require(calendar.date(from: DateComponents(year: 2026, month: 3, day: 8, hour: 12)))
        let selection = ConversationContext.day(day).turn(at: day, calendar: calendar)
        #expect(selection.item.id == "conversation-day:2026-03-08")
        #expect(selection.instruction.contains("2026-03-08T00:00:00-08:00"))
        #expect(selection.instruction.contains("2026-03-09T00:00:00-07:00"))
        let moment = ConversationContext.now.turn(at: day, calendar: calendar)
        #expect(moment.instruction.contains("2026-03-08T12:00:00-07:00"))
    }

    @Test func openingAnOldCitationRereadsTheOriginalAndObeysDeletion() async throws {
        let root = temporaryRoot()
        defer { TestCore.finish(root) }
        let channel = try #require(try await TestCore.ready(root).channel)
        let source = try await channel.registerSource(kind: "mac.desktop", name: "Synthetic citation",
                                                      policy: SourcePolicy(store_text: true, store_media: false))
        var event = IngestEvent(source_key: "synthetic-citation", kind: "screen.text",
                                start_ms: Int64(Date().timeIntervalSince1970 * 1_000))
        event.title = "SYNTHETIC cited window"
        event.text = [IngestText(field: "body", content: "SYNTHETIC citation body")]
        let inserted = try await channel.ingest(IngestBatch(source_id: source, events: [event]))
        #expect(inserted.inserted == 1)
        let search = try await channel.tool("search", arguments: Data(#"{"q":"citation"}"#.utf8))
        let refs = PiToolResult.records("<candid_data>" + String(decoding: search, as: UTF8.self) + "</candid_data>")
        let id = try #require(refs.first?.eventID)
        let model = AIPageModel(agenda: FakeAgenda(), channel: { channel }, agent: FakeChatAgent())
        var opened: (ContextEvidenceRecord, ContextEvidenceAccess)?
        model.showCitationInTimeline = { opened = ($0, $1) }
        await model.openRecord(id)
        let (record, access) = try #require(opened)
        #expect(record.ref.id == id && record.excerpt == event.text.first?.content)
        #expect(try await access.resolve(record.ref) == record)
        #expect(try await channel.deleteDesktop(eventIDs: [id], reason: "user") == 1)

        opened = nil
        await model.openRecord(id)
        #expect(opened == nil && model.citationProblem != nil)
        #expect(try await access.resolve(record.ref) == nil)
    }

    private func temporaryRoot() -> URL {
        URL(fileURLWithPath: "/tmp/i3chat-" + UUID().uuidString.prefix(8), isDirectory: true)
    }
}

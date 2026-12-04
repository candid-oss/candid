import Foundation
import Testing
@testable import CandidClient

@Suite struct ContextChannelTests {
    @Test(arguments: [
        ("not_started", ContextBackfillPhase.notStarted), ("processing_recent", .processingRecent),
        ("preliminary", .preliminary), ("backfilling", .backfilling), ("complete", .complete)
    ])
    func decodesEachBackfillPhaseAndUnknownTotal(wireState: String, phase: ContextBackfillPhase) throws {
        let data = Data("""
            {"state":"\(wireState)","sources":[{"source":"synthetic.mail","processed":3,"total":null,
            "phase":"waiting","reason":"power","needs_user_action":false}]}
            """.utf8)
        let response = try ContextRead.coldStart.decode(data)
        #expect(response.state == phase)
        #expect(response.sources.first?.processed == 3)
        #expect(response.sources.first?.total == nil)
        #expect(response.sources.first?.needsUserAction == false)
    }

    @Test func historicalDatesDoNotRequireCurrentOnlySections() throws {
        let read = ContextRead.today("2026-12-01")
        let response = try read.decode(Data("""
            {"date":"2026-12-01","schedule":[],"threads":[],"changes":[],"gaps":[]}
            """.utf8))
        #expect(response.date == "2026-12-01")
        #expect(response.now == nil)
        #expect(response.waitingOnYou == nil)
        #expect(response.nearMeetings == nil)
        #expect(try fields(read) == ["action":"today", "date":"2026-12-01"])
    }

    @Test func missingCollectionsAndUnknownReaderScopesFailDecoding() throws {
        #expect(throws: DecodingError.self) { try ContextRead.today("2026-12-01").decode(Data("{}".utf8)) }
        let entry = Data("""
            {"items":[{"id":"A2","question":"Synthetic question","line":"Synthetic description",
            "status":"stable","audience":"unknown","version":1,"updated_at":0}]}
            """.utf8)
        #expect(throws: DecodingError.self) { try ContextRead.aboutMe().decode(entry) }
    }

    @Test func writesSendOnlyTheIntendedActionAndIdentifiers() throws {
        #expect(try fields(ContextWrite.completeLoop(id: "synthetic-commitment")) ==
                ["action":"loop_state", "id":"synthetic-commitment", "state":"done"])
        #expect(try fields(ContextWrite.correct(target: "A2", text: "Synthetic rewrite")) ==
                ["action":"correct", "target":"A2", "text":"Synthetic rewrite"])
        #expect(try fields(ContextWrite.audience(target: "A2", level: .onlyMe)) ==
                ["action":"audience", "target":"A2", "level":"self"])
        #expect(try fields(ContextWrite.note(content: "Synthetic statement", target: nil)) ==
                ["action":"note", "kind":"statement", "content":"Synthetic statement"])
    }

    private func fields(_ request: some Encodable) throws -> NSDictionary {
        try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(request)) as? NSDictionary)
    }
}

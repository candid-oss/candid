import CandidClient
import Foundation
import Testing

@Suite struct SharedContextWireTests {
    private func fixtureData(_ path: String) throws -> Data {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .appendingPathComponent("../../../../../../core/fixtures")
            .appendingPathComponent(path)
            .standardizedFileURL
        return try Data(contentsOf: url)
    }

    private func fixture(_ name: String, _ key: String) throws -> NSDictionary {
        let data = try fixtureData("context-tools/app-wire.json")
        let cases = try #require(JSONSerialization.jsonObject(with: data) as? NSDictionary)
        let example = try #require(cases[name] as? NSDictionary)
        return try #require(example[key] as? NSDictionary)
    }

    private func compareRequest(_ request: some Encodable, _ name: String) throws {
        let encoded = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(request)) as? NSDictionary)
        #expect(encoded == (try fixture(name, "request")))
    }

    private func read<Response>(_ request: ContextRead<Response>, _ name: String) throws -> Response {
        try compareRequest(request, name)
        return try request.decode(JSONSerialization.data(withJSONObject: fixture(name, "response")))
    }

    @Test func todayDistinguishesAnEmptyListFromUnavailableHistory() throws {
        let today = try read(.today("2026-12-02"), "today")
        #expect(today.waitingOnYou?.isEmpty == true)
        #expect(today.waitingOnYouTotal == 0)
        let gap = try #require(today.gaps.first)
        #expect(gap.start == 1_796_169_600_000)
        #expect(gap.end == nil)
        #expect(gap.step == 1 && gap.reasonCode == "source_offline" && !gap.filled)
        #expect(gap.needsUserAction == true)

        let history = try read(.today("2026-12-01"), "history")
        #expect(history.waitingOnYou == nil && history.waitingOnYouTotal == nil)
        #expect(history.review == "Synthetic day review")
        let block = try #require(history.activityBlocks?.items.first)
        #expect(block.id == "block:synthetic-unread" && block.main == nil)
        #expect(history.reviewRefs == block.refs)
    }

    @Test func threadAndLoopKeepEvidenceAndUnknownTimes() throws {
        let thread = try read(.workThread("thread:synthetic"), "work_thread")
        #expect(thread.state == .active && thread.detail == "Synthetic detail")
        let block = try #require(thread.blocks?.first)
        let ref = try #require(block.refs.first)
        #expect(ref.revision == 2 && ref.span?.start == 4 && ref.span?.end == 11)
        let fingerprintRef = try #require(block.refs.last)
        #expect(fingerprintRef.id == "msg:synthetic-fingerprint" && fingerprintRef.revision == 1)
        #expect(fingerprintRef.revisionFingerprint == "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        let withoutFingerprint = ContextRef(id: fingerprintRef.id, kind: fingerprintRef.kind, revision: 1)
        #expect(Set([fingerprintRef, withoutFingerprint]).count == 2)
        let reply = try read(.reference(fingerprintRef), "context_reference")
        #expect(reply.status == .unavailable && reply.reason == "reference_unavailable")
        #expect(reply.excerpt == nil)

        let loops = try read(.loops(owner: .other, cursor: "synthetic-page-one"), "loops")
        let loop = try #require(loops.items.first)
        #expect(loop.owner == .other && loop.state == .open)
        #expect(loop.since == nil && loop.due == nil)
        #expect(loop.refs.first == ref)
        #expect(loops.nextCursor == "synthetic-page-two")
    }

    @Test func coldStartAndEntriesDecodeProgressAudienceAndEvidence() throws {
        let coldStart = try read(.coldStart, "coldstart")
        #expect(coldStart.state == .processingRecent)
        let source = try #require(coldStart.sources.first)
        #expect(source.processed == 3 && source.total == nil && source.needsUserAction)

        let entries = try read(.aboutMe(entries: ["A2"], level: .evidence), "about_me")
        let entry = try #require(entries.items.first)
        #expect(entry.audience == .localAI && entry.status == .stable)
        #expect(entry.version == 3 && entry.refs?.first?.revision == 1)
        #expect(entry.validTo == nil && entries.nextCursor == nil)
    }

    @Test func anAnswerUsesThePublishedQuestionVersionAndOptionID() throws {
        let page = try read(.attention, "attention")
        let question = try #require(page.items.first)
        let version = try #require(question.questionVersion)
        let choice = try #require(question.options?.first?.id)
        try compareRequest(ContextWrite.answer(question: question.id, version: version, choice: choice), "answer")
        let empty = try read(.attention, "attention_empty")
        #expect(empty.items.isEmpty && empty.nextCursor == nil)
    }

    @Test func readsTheCoreGeneratedCaptureAndEvidence() throws {
        let data = try fixtureData("contract/local-capture-and-access.json")
        let cases = try #require(JSONSerialization.jsonObject(with: data) as? [NSDictionary])
        func item(_ name: String, _ field: String) throws -> NSDictionary {
            let example = try #require(cases.first { $0["case"] as? String == name })
            return try #require(example[field] as? NSDictionary)
        }
        func read<Response>(_ request: ContextRead<Response>, _ name: String) throws -> Response {
            let encoded = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(request)) as? NSDictionary)
            #expect(encoded == (try item(name, "request")))
            return try request.decode(JSONSerialization.data(withJSONObject: item(name, "response")))
        }

        let ingestRequest = try JSONSerialization.data(withJSONObject: item("ingest_capture", "request"))
        let batch = try JSONDecoder().decode(IngestBatch.self, from: ingestRequest)
        #expect(batch.on_missing_parent == "detach" && batch.merge_text == false)
        #expect(batch.events.first?.source_key == "synthetic-capture")
        #expect(batch.events.first?.text.first?.content == "SYNTHETIC release checklist")
        let ingestReply = try JSONSerialization.data(withJSONObject: item("ingest_capture", "response"))
        let admitted = try JSONDecoder().decode(IngestResult.self, from: ingestReply)
        #expect(admitted.inserted == 1 && admitted.duplicates == 0)

        let day = try read(.dayBlocks("2027-01-15"), "read_day_blocks")
        let block = try #require(day.items.first)
        let ref = try #require(block.refs.first)
        let evidence = try read(.reference(ref), "open_evidence")
        #expect(evidence.status == .available && evidence.excerpt == "SYNTHETIC release checklist")
        let today = try read(.today("2027-01-15"), "today")
        #expect(today.activityBlocks?.items.first?.id == block.id)
        let entries = try read(.aboutMe(), "about_me")
        #expect(entries.items.isEmpty)
    }
}

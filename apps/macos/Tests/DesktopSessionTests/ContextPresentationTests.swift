import CandidClient
import Foundation
import Testing
@testable import Candid

@Suite @MainActor struct ContextPresentationTests {
    @Test(arguments: ContextSamples.Scenario.allCases)
    func sixScenariosKeepReadErrorAndModelAvailabilityIndependent(scenario: ContextSamples.Scenario) async throws {
        let client = ContextSamples(scenario).channel
        let state = ContextLoad<ContextToday>()
        if case .loading = state.phase {} else { Issue.record("Must start with a loading state") }

        let progress = try await client.read(.coldStart)
        let loaded = await state.load { try await client.read(.today(ContextSamples.day)) }
        #expect(scenario.modelConfigured == (scenario != .noModel))
        #expect(scenario.recordingStarted == (scenario != .cold))
        switch scenario {
        case .cold:
            let day = try #require(state.value)
            #expect(loaded && day.threads.isEmpty && progress.state == .notStarted)
        case .preliminary:
            #expect(loaded && progress.state == .preliminary && progress.sources.first?.total == nil)
            let entries = try await client.read(.aboutMe())
            #expect(entries.items.first?.status == .preliminary)
        case .normal, .noModel:
            #expect(loaded && progress.state == .complete && state.value?.threads.count == 1)
        case .gap:
            let day = try #require(state.value)
            #expect(loaded && progress.state == .backfilling)
            #expect(day.gaps.first?.needsUserAction == true && day.gaps.first?.end == nil && day.threads.count == 1)
        case .error:
            #expect(!loaded && progress.state == .complete && state.value == nil)
            if case .failed = state.phase {} else { Issue.record("A failed request must not render an empty day") }
        }
    }

    @Test func glanceKeepsCoreOrderCapsRowsAndSuppressesCurrentSectionsOnPastDates() throws {
        let response = try ContextRead.today("2026-12-02").decode(Data("""
            {"date":"2026-12-02","waiting_on_you_total":6,
            "waiting_on_you":[
              {"id":"3","owner":"self","what":"Synthetic three","state":"open","refs":[]},
              {"id":"2","owner":"self","what":"Synthetic two","state":"open","refs":[]},
              {"id":"1","owner":"self","what":"Synthetic one","state":"open","refs":[]},
              {"id":"4","owner":"self","what":"Synthetic four","state":"open","refs":[]}
            ],
            "near_meetings":[{"id":"one","title":"Synthetic one","start":1,"refs":[]}],
            "schedule":[{"id":"one","title":"Synthetic one","start":1,"refs":[]},
                        {"id":"two","title":"Synthetic two","start":2,"refs":[]}],
            "threads":[],"changes":[],"gaps":[
              {"id":"active","start":0,"end":null,"step":1,"reason_code":"permission_denied","filled":false},
              {"id":"repaired","start":0,"end":1,"step":1,"reason_code":"permission_denied","filled":true}
            ]}
            """.utf8))
        let glance = ContextDaySections(response, today: "2026-12-02")
        #expect(glance.waiting.map(\.id) == ["3", "2", "1"])
        #expect(glance.waitingTotal == 6)
        #expect(glance.schedule.map(\.id) == ["two"])
        #expect(glance.gaps.map(\.id) == ["active"])
        let historical = ContextDaySections(response, today: "2026-12-03")
        #expect(historical.waiting.isEmpty && historical.meetings.isEmpty && historical.waitingTotal == 0)
        #expect(historical.schedule.map(\.id) == ["one", "two"])
    }

    @Test func viewEvidenceBeforeCompletingAnOpenLoop() async throws {
        let client = ContextSamples(.normal).channel
        let list = ContextLoad<ContextPage<ContextLoop>>()
        let read = { await list.load { try await client.read(.loops(owner: .me)) } }
        #expect(await read())
        let loop = try #require(list.value?.items.first)
        #expect(loop.refs.first?.id == ContextSamples.refID)
        let mutation = ContextMutation()
        #expect(await mutation.submit(.completeLoop(id: loop.id), via: client) { _ = await read() })
        #expect(list.value?.items.isEmpty == true)
    }

    @Test func correctionRereadsAfterFailureAndKeepsTheSameTarget() async throws {
        let fixture = ContextSamples(.normal)
        let client = fixture.channel
        let entries = ContextLoad<ContextPage<ContextEntry>>()
        let read = { await entries.load { try await client.read(.aboutMe(level: .evidence)) } }
        #expect(await read())
        let entry = try #require(entries.value?.items.first)
        #expect(entry.refs?.first?.span?.end == 14)
        let mutation = ContextMutation()
        let draft = "Synthetic revised statement"
        let write = ContextWrite.correct(target: entry.id, text: draft)
        await fixture.failNextWrite()
        #expect(await !mutation.submit(write, via: client) { _ = await read() })
        #expect(mutation.failed && entries.value?.items.first?.line == entry.line)
        #expect(await mutation.submit(write, via: client) { _ = await read() })
        #expect(entries.value?.items.first?.line == draft)
        #expect(entries.value?.items.first?.status == .corrected)
        #expect(await mutation.submit(.audience(target: entry.id, level: .onlyMe), via: client) { _ = await read() })
        #expect(entries.value?.items.first?.audience == .onlyMe)
        #expect(await mutation.submit(.deny(target: entry.id), via: client) { _ = await read() })
        #expect(entries.value?.items.isEmpty == true)
    }

    @Test func anOldReadCannotReplaceTheNewlySelectedDay() async throws {
        let result = ContextLoad<String>()
        let (started, start) = AsyncStream<Void>.makeStream()
        let (response, reply) = AsyncStream<String>.makeStream()
        let oldRead = Task {
            await result.load {
                start.yield(())
                var pending = response.makeAsyncIterator()
                return try #require(await pending.next())
            }
        }
        for await _ in started { break }
        #expect(await result.load { "new day" })
        reply.yield("old day")
        reply.finish()
        #expect(await oldRead.value == false)
        #expect(result.value == "new day")
    }

    @Test func theDemoGuideStartsRecordingWithoutInventingDerivedResults() async throws {
        let preview = ContextPreview(arguments: ["--mock", "--onboarding"], day: ContextDates.timestamp(1796192460000))
        #expect(preview.samples.scenario == .cold)
        preview.didStartRecording()
        let channel = preview.samples.channel
        #expect(!preview.samples.scenario.modelConfigured)
        #expect(try await channel.read(.today(preview.todayKey)).threads.isEmpty)
        #expect(try await channel.read(.aboutMe()).items.isEmpty)
        preview.select(.normal)
        #expect(try await preview.samples.channel.read(.today(preview.todayKey)).threads.count == 1)
        #expect(try await preview.samples.channel.read(.today("2026-11-29")).threads.isEmpty)
    }

    @Test func sharedGapDecodesTheRealLedgerOutput() async throws {
        let directory = URL(fileURLWithPath: "/tmp/cxt-" + UUID().uuidString.prefix(8), isDirectory: true)
        defer { TestCore.finish(directory) }
        let core = try await TestCore.ready(directory)
        let channel = try #require(core.channel)
        let source = try await channel.registerSource(kind: "mac.desktop", name: "Synthetic ledger gap",
                                                      policy: SourcePolicy(store_text: true, store_media: false))
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        var event = IngestEvent(source_key: "synthetic-permission-gap", kind: "coverage.gap", start_ms: now)
        event.payload = ["reason_code": "permission_denied"]
        let ingest = try await channel.ingest(IngestBatch(source_id: source, events: [event]))
        #expect(ingest.inserted == 1)
        struct Ledger: Decodable {
            struct Step: Decodable { let gaps: [ContextGap] }
            let steps: [Step]
        }
        let data = try await channel.tool("ledger")
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let response = try decoder.decode(Ledger.self, from: data)
        let gap = try #require(response.steps.flatMap(\.gaps).first)
        #expect(gap.step == 1)
        #expect(gap.reasonCode == "permission_denied" && !gap.filled)
        #expect(gap.end == nil)
    }

    @Test func theRawEvidencePreviewRemainsAvailableWithoutAModel() async throws {
        let scenario = ContextSamples.Scenario.noModel
        let sample = ContextSamples(scenario)
        #expect(!scenario.modelConfigured)
        let loop = try #require(try await sample.channel.read(.loops(owner: .me)).items.first)
        let ref = try #require(loop.refs.first)
        let record = try #require(try await sample.evidence.resolve(ref))
        #expect(record.ref == ref)
        #expect(record.availability == .original)
        #expect(record.excerpt?.isEmpty == false)
    }

    @Test func questionUsesStableChoiceAndRejectsAStaleVersion() async throws {
        let client = ContextSamples(.noModel).channel
        let question = try #require(try await client.read(.attention).items.first)
        let choice = try #require(question.options?.first)
        let version = try #require(question.questionVersion)
        await #expect(throws: CoreError.self) {
            try await client.write(.answer(question: question.id, version: version - 1, choice: choice.id))
        }
        #expect(try await client.read(.attention).items.count == 1)
        try await client.write(.answer(question: question.id, version: version, choice: choice.id))
        #expect(try await client.read(.attention).items.isEmpty)
    }
}

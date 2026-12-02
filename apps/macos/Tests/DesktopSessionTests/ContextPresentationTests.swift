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

    /// While recording, change events arrive faster than a slow page loads. A refresh must not discard the
    /// request still in flight: the first answer shows, and later answers replace it in order.
    @Test func refreshesDuringASlowLoadStillShowTheFirstAnswer() async throws {
        let result = ContextLoad<String>()
        let (started, start) = AsyncStream<Void>.makeStream()
        let (response, reply) = AsyncStream<String>.makeStream()
        let slow = Task {
            await result.load {
                start.yield(())
                var pending = response.makeAsyncIterator()
                return try #require(await pending.next())
            }
        }
        for await _ in started { break }
        // A change event during the slow first load issues a newer request that has not answered yet.
        let (laterStarted, laterStart) = AsyncStream<Void>.makeStream()
        let (laterResponse, laterReply) = AsyncStream<String>.makeStream()
        let later = Task {
            await result.load(preservingCurrent: true) {
                laterStart.yield(())
                var pending = laterResponse.makeAsyncIterator()
                return try #require(await pending.next())
            }
        }
        for await _ in laterStarted { break }
        reply.yield("first")
        reply.finish()
        #expect(await slow.value)
        #expect(result.value == "first")
        laterReply.yield("second")
        laterReply.finish()
        #expect(await later.value)
        #expect(result.value == "second")
    }

    /// A block without a reading names its end, sources, length and record count instead of "processing".
    @Test func todayRowsAreReadableAndRunsOfOneWindowMerge() throws {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        func block(_ id: String, _ start: Int64, main: String? = nil, label: String? = nil, app: String = "SYNTHETIC App") throws -> ContextBlock {
            let fields: [String: Any?] = ["id": id, "start": start, "end": start + 60_000, "main": main, "label": label,
                                          "refs": [], "sources": ["screen"], "ref_count": 4,
                                          "apps": [["name": app, "seconds": 60]]]
            let data = try JSONSerialization.data(withJSONObject: fields.mapValues { $0 ?? NSNull() })
            return try decoder.decode(ContextBlock.self, from: data)
        }
        let rows = ContextTodayView.blockRows([
            try block("a", 0, label: "SYNTHETIC App · build"),
            try block("b", 60_000, label: "SYNTHETIC App · build"),
            try block("c", 120_000, main: "SYNTHETIC reviewed the settings page"),
        ])
        #expect(rows.map(\.title) == ["SYNTHETIC reviewed the settings page", "SYNTHETIC App · build"], "newest first, one-minute runs merged")
        #expect(rows[1].apps.first?.seconds == 120)
        for row in rows { #expect(!row.title.contains("条记录") && !row.title.contains("records")) }
        #expect(ContextTodayView.appLine(rows[1].apps)?.contains(TimeInterval(120).spokenDuration) == true)
    }

    @Test func heroLineSaysTheDayInOneSentence() throws {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let glance = try decoder.decode(ContextGlance.self, from: Data(#"{"screen_seconds":22320,"apps":[{"name":"Ghostty","seconds":9600},{"name":"Chrome","seconds":5700}],"prompts":38,"mails":12}"#.utf8))
        let line = try #require(ContextTodayView.heroLine(glance, isToday: true, recording: true, waiting: 3))
        #expect(line.contains("Ghostty") && line.contains("Chrome") && line.contains(TimeInterval(22320).spokenDuration))
        #expect(ContextTodayView.heroLine(nil, isToday: false, recording: true, waiting: 0) == nil)
    }

    @Test func aFailedRefreshKeepsWhatIsOnScreen() async throws {
        let result = ContextLoad<String>()
        #expect(await result.load { "shown" })
        struct Offline: Error {}
        #expect(await !result.load(preservingCurrent: true) { throw Offline() })
        #expect(result.value == "shown")
    }

    @Test func refreshCoalescesEventsIntoOneFollowUpRead() async throws {
        let result = ContextLoad<Int>()
        let reads = Counter()
        let (started, start) = AsyncStream<Void>.makeStream()
        let (response, reply) = AsyncStream<Void>.makeStream()
        let first = Task {
            await result.refresh(minInterval: .zero) {
                start.yield(())
                var pending = response.makeAsyncIterator()
                _ = await pending.next()
                return await reads.next()
            }
        }
        for await _ in started { break }
        for _ in 0..<5 { await result.refresh(minInterval: .zero) { await reads.next() } }
        reply.yield(())
        reply.finish()
        await first.value
        #expect(await reads.value == 2, "five events while busy make one follow-up read")
        #expect(result.value == 2)
    }

    private actor Counter {
        var value = 0
        func next() -> Int { value += 1; return value }
    }

    @Test func theDemoGuideStartsRecordingWithoutInventingDerivedResults() async throws {
        let preview = ContextPreview(arguments: ["--mock", "--onboarding"], day: ContextDates.timestamp(1796192460000))
        #expect(preview.samples?.scenario == .cold)
        preview.didStartRecording()
        let sample = try #require(preview.samples)
        let channel = sample.channel
        #expect(!sample.scenario.modelConfigured)
        #expect(try await channel.read(.today(preview.todayKey)).threads.isEmpty)
        #expect(try await channel.read(.aboutMe()).items.isEmpty)
        preview.select(.normal)
        let normal = try #require(preview.samples).channel
        #expect(try await normal.read(.today(preview.todayKey)).threads.count == 1)
        #expect(try await normal.read(.today("2026-11-29")).threads.isEmpty)

        let live = ContextPreview(arguments: ["--qa-snapshot-dir", "synthetic-path"])
        live.select(.normal)
        live.didStartRecording()
        #expect(live.samples == nil)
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

    @Test func theCoreProjectsTheExactReferenceAndInvalidatesItAfterDeletion() async throws {
        let directory = URL(fileURLWithPath: "/tmp/i3block-" + UUID().uuidString.prefix(8), isDirectory: true)
        defer { TestCore.finish(directory) }
        let core = try await TestCore.ready(directory)
        let channel = try #require(core.channel)
        let source = try await channel.registerSource(kind: "mac.desktop", name: "Synthetic block proof",
                                                      policy: SourcePolicy(store_text: true, store_media: false))
        let _: CoreJSON = try await channel.post("/local/power", body: [
            "action": CoreJSON.string("report"), "external_power": .bool(true)
        ])
        let calendar = Calendar.current
        let date = try #require(calendar.date(byAdding: .day, value: -2, to: Date()))
        let start = calendar.startOfDay(for: date).addingTimeInterval(12 * 60 * 60)
        let ms = Int64(start.timeIntervalSince1970 * 1_000)
        let key = "synthetic-block-focus"
        let event: [String: CoreJSON] = [
            "source_key": .string(key), "kind": .string("app.focus"), "time_basis": .string("observed"),
            "start_ms": .int(ms), "end_ms": .int(ms + 60_000), "app_bundle_id": .string("test.synthetic.block"),
            "text": .array([.object(["field": .string("body"), "content": .string("SYNTHETIC foreground evidence")])])
        ]
        struct Receipt: Decodable { let event_ids: [String: String] }
        let inserted: Receipt = try await channel.post("/local/ingest", body: [
            "source_id": CoreJSON.string(source), "events": .array([.object(event)])
        ])
        let id = try #require(inserted.event_ids[key])
        let request = ContextRead.dayBlocks(ContextDates.key(start))
        func publishedBlock(where matches: (ContextRef) -> Bool) async throws -> ContextBlock? {
            let deadline = ContinuousClock.now.advanced(by: .seconds(10))
            repeat {
                let page = try await channel.context.read(request)
                if let block = page.items.first(where: { $0.refs.contains(where: matches) }) { return block }
                try await Task.sleep(for: .milliseconds(30))
            } while ContinuousClock.now < deadline
            return nil
        }

        #expect(try await channel.context.read(.aboutMe()).items.isEmpty)
        #expect(try await channel.context.readIfPublished(.attention)?.items.isEmpty != false)

        let published = try #require(try await publishedBlock { $0.id == id })
        let projection = try await channel.context.dayProjection(ContextDates.key(start))
        guard case .published(let day, let blocks) = projection else {
            Issue.record("The integrated core should provide the full day including activity blocks")
            return
        }
        #expect(day.date == ContextDates.key(start) && day.gaps.isEmpty)
        #expect(blocks?.items.contains(where: { $0.id == published.id }) == true)
        let exact = try #require(published.refs.first(where: { $0.id == id }))
        #expect(published.main == nil)
        #expect(exact.revision == 1 && exact.revisionFingerprint?.isEmpty == false)
        let access = ContextEvidenceAccess.versioned(via: channel.context)
        let opened = try #require(try await access.resolve(exact))
        #expect(opened.ref == exact && opened.excerpt == "SYNTHETIC foreground evidence")
        #expect(opened.time == start)

        struct RevisionReceipt: Decodable { let revised: Int }
        let updated: RevisionReceipt = try await channel.post("/local/ingest", body: [
            "source_id": CoreJSON.string(source), "events": .array([]),
            "payload_revisions": .array([.object(["source_key": .string(key), "payload": .object(["marker": .string("SYNTHETIC update")])])])
        ])
        #expect(updated.revised == 1)
        let republished = try #require(try await publishedBlock { $0.id == id && $0.revisionFingerprint != exact.revisionFingerprint })
        let replacement = try #require(republished.refs.first(where: { $0.id == id }))
        #expect(replacement.revisionFingerprint?.isEmpty == false && replacement != exact)
        #expect(replacement.revision == exact.revision)  // The first numbered revision and the fallback both use 1.
        #expect(try await access.resolve(exact) == nil)
        #expect(try await access.resolve(replacement)?.ref == replacement)
        let missingFingerprint = ContextRef(id: replacement.id, kind: replacement.kind, revision: replacement.revision)
        #expect(try await access.resolve(missingFingerprint) == nil)

        #expect(try await channel.deleteDesktop(eventIDs: [id], reason: "user") == 1)
        let current = try await channel.context.read(request)
        #expect(!current.items.flatMap(\.refs).contains(where: { $0.id == exact.id }))
        #expect(try await access.resolve(replacement) == nil)
    }

    @Test func aRevokedSourceAndAClippedRecordingUseCurrentPermissions() async throws {
        let directory = URL(fileURLWithPath: "/tmp/i3source-" + UUID().uuidString.prefix(8), isDirectory: true)
        defer { TestCore.finish(directory) }
        let core = try await TestCore.ready(directory)
        let channel = try #require(core.channel)
        let mail = directory.appendingPathComponent("synthetic-mail", isDirectory: true)
        try FileManager.default.createDirectory(at: mail, withIntermediateDirectories: true)
        struct Source: Decodable { let source_id: String }
        let connected: Source = try await channel.post("/local/connectors", body: [
            "action": CoreJSON.string("authorize"), "kind": .string("mail.apple"),
            "config": .object(["mail_root": .string(mail.path), "import_confirmed": .bool(false)])
        ])
        let _: CoreJSON = try await channel.post("/local/power", body: [
            "action": CoreJSON.string("report"), "external_power": .bool(true)
        ])
        let calendar = Calendar.current
        let date = try #require(calendar.date(byAdding: .day, value: -2, to: Date()))
        let start = calendar.startOfDay(for: date).addingTimeInterval(12 * 60 * 60)
        let ms = Int64(start.timeIntervalSince1970 * 1_000)
        struct Receipt: Decodable { let event_ids: [String: String] }
        let mailReceipt: Receipt = try await channel.post("/local/ingest", body: [
            "source_id": CoreJSON.string(connected.source_id),
            "events": .array([.object([
                "source_key": .string("synthetic-mail"), "kind": .string("mail.message"), "start_ms": .int(ms),
                "actor": .string("self"), "payload": .object(["direction": .string("sent")]),
                "text": .array([.object(["field": .string("body"), "content": .string("SYNTHETIC authorized mail")])])
            ])])
        ])
        let rawMailID = try #require(mailReceipt.event_ids["synthetic-mail"])
        let mailID = "ev:" + rawMailID  // The shared curation layer publishes the mail message reference.

        let audio = try await channel.registerSource(kind: "mac.desktop", name: "Synthetic audio proof",
                                                     policy: SourcePolicy(store_text: true, store_media: false))
        let audioAt = ms + 3_600_000
        let recording: Receipt = try await channel.post("/local/ingest", body: [
            "source_id": CoreJSON.string(audio),
            "events": .array([.object([
                "source_key": .string("synthetic-audio"), "kind": .string("audio.recording"),
                "start_ms": .int(audioAt), "end_ms": .int(audioAt + 5_000)
            ])])
        ])
        let recordingID = try #require(recording.event_ids["synthetic-audio"])
        let segment: Receipt = try await channel.post("/local/ingest", body: [
            "source_id": CoreJSON.string(audio),
            "events": .array([.object([
                "source_key": .string("synthetic-speech"), "kind": .string("speech.segment"),
                "actor": .string("self"), "start_ms": .int(audioAt + 1_000), "end_ms": .int(audioAt + 4_000),
                "payload": .object(["recording_event_id": .string(recordingID), "start_seconds": .int(1)]),
                "text": .array([.object(["field": .string("transcript"), "content": .string("SYNTHETIC recording transcript")])])
            ])])
        ])
        let segmentID = try #require(segment.event_ids["synthetic-speech"])
        let request = ContextRead.dayBlocks(ContextDates.key(start))
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        var refs: [ContextRef] = []
        repeat {
            refs = try await channel.context.read(request).items.flatMap(\.refs)
            if refs.contains(where: { $0.id == mailID }) && refs.contains(where: { $0.id == segmentID }) { break }
            try await Task.sleep(for: .milliseconds(30))
        } while ContinuousClock.now < deadline
        let access = ContextEvidenceAccess.versioned(via: channel.context)
        let sent = try #require(refs.first(where: { $0.id == mailID }))
        let whole = try #require(refs.first(where: { $0.id == segmentID }))
        let mailRecord = try #require(try await access.resolve(sent))
        #expect(mailRecord.excerpt == "SYNTHETIC authorized mail")
        #expect(whole.span?.unit == "audio_ms")
        #expect(try await access.resolve(whole)?.excerpt == "SYNTHETIC recording transcript")
        let range = try JSONDecoder().decode(ContextRef.Span.self, from: Data(#"{"start":2000,"end":3500,"unit":"audio_ms"}"#.utf8))
        let clipped = ContextRef(id: whole.id, kind: whole.kind, revision: whole.revision,
                                 revisionFingerprint: whole.revisionFingerprint, span: range)
        let selection = try #require(try await access.resolve(clipped))
        #expect(selection.time == ContextDates.timestamp(audioAt + 2_000))
        #expect(selection.excerpt == nil)

        let _: CoreJSON = try await channel.post("/local/connectors", body: [
            "action": CoreJSON.string("revoke"), "source_id": .string(connected.source_id), "delete_stored": .bool(false)
        ])
        #expect(try await access.resolve(sent) == nil)
        #expect(try await access.resolve(clipped) == selection)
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

    @Test func evidenceNeverSubstitutesTheLatestRecordForAnOlderFingerprint() async throws {
        let sample = ContextSamples(.normal)
        let loop = try #require(try await sample.channel.read(.loops(owner: .me)).items.first)
        let ref = try #require(loop.refs.first)
        let latest = try #require(try await sample.evidence.resolve(ref))
        let differentFingerprint = ContextRef(id: ref.id, kind: ref.kind, revision: ref.revision,
                                             revisionFingerprint: "synthetic-older", span: ref.span)
        let access = ContextEvidenceAccess { _ in latest }
        #expect(try await access.resolve(ref) == latest)
        #expect(try await access.resolve(differentFingerprint) == nil)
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

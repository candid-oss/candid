import CandidClient
import Foundation
import Testing
import TimelineConnectors
@testable import Candid

private actor SyntheticCalendar: CalendarDataSource {
    private let calendarAccess: ConnectorAuthState
    private let remindersAccess: ConnectorAuthState
    private var rows: [CalendarEventRecord]
    private let tasks: [ReminderRecord]
    private(set) var reads = 0

    init(calendarAccess: ConnectorAuthState = .authorized, remindersAccess: ConnectorAuthState = .authorized,
         rows: [CalendarEventRecord] = [], tasks: [ReminderRecord] = []) {
        self.calendarAccess = calendarAccess
        self.remindersAccess = remindersAccess
        self.rows = rows
        self.tasks = tasks
    }

    nonisolated func eventsAuthorization() -> ConnectorAuthState { calendarAccess }
    nonisolated func remindersAuthorization() -> ConnectorAuthState { remindersAccess }
    func requestEventsAccess() async throws -> ConnectorAuthState {
        Issue.record("Import must never request Calendar access")
        return calendarAccess
    }
    func requestRemindersAccess() async throws -> ConnectorAuthState {
        Issue.record("Import must never request Reminders access")
        return remindersAccess
    }

    func calendars() async throws -> [SourceCalendar] {
        reads += 1
        return [SourceCalendar(id: "synthetic-work", name: "SYNTHETIC Work"),
                SourceCalendar(id: "synthetic-private", name: "SYNTHETIC Private")]
    }

    func reminderLists() async throws -> [SourceCalendar] {
        reads += 1
        return [SourceCalendar(id: "synthetic-tasks", name: "SYNTHETIC Tasks")]
    }

    func events(calendarId: String, range: DateInterval) async throws -> [CalendarEventRecord] {
        rows.filter { $0.calendarId == calendarId && $0.start < range.end && $0.end > range.start }
    }

    func reminders(listId: String) async throws -> [ReminderRecord] { tasks.filter { $0.listId == listId } }
    func add(_ event: CalendarEventRecord) { rows.append(event) }
}

@MainActor @Test func calendarSyncImportsSyntheticEventsAndReminders() async throws {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent("calendar-synthetic-" + UUID().uuidString)
    try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    defer { TestCore.finish(root) }
    let channel = try #require(try await TestCore.ready(root, cutover: false).channel)
    let clock = Date(timeIntervalSince1970: 1_800_000_000)
    func event(_ id: String, _ day: Int, calendar: String = "synthetic-work", recurring: Bool = false) -> CalendarEventRecord {
        let start = clock.addingTimeInterval(Double(day) * 86_400)
        return CalendarEventRecord(itemId: id, occurrenceStart: recurring ? start : nil, calendarId: calendar,
                                   calendarName: "SYNTHETIC Calendar", title: "SYNTHETIC " + id,
                                   notes: "SYNTHETIC private note", start: start, end: start.addingTimeInterval(1800),
                                   timeZoneId: "Asia/Singapore",
                                   attendees: [AttendeeRecord(name: "SYNTHETIC Attendee", email: "synthetic@example.invalid")],
                                   isRecurring: recurring)
    }
    let reminder = ReminderRecord(itemId: "synthetic-reminder", listId: "synthetic-tasks", listName: "SYNTHETIC Tasks",
                                  title: "SYNTHETIC reminder", notes: "SYNTHETIC private note",
                                  due: clock.addingTimeInterval(3600))
    let source = SyntheticCalendar(rows: [
        event("past", -89), event("outside-past", -91), event("series", 60, recurring: true),
        event("series", 61, recurring: true), event("outside-future", 91), event("excluded", 1, calendar: "synthetic-private")
    ], tasks: [reminder])
    let importer = CalendarTimelineImporter(source: source, now: { clock })

    struct Event: Decodable {
        var event_id: String
        var kind: String
        var title: String
        var start: String
        var end: String?
    }
    struct Timeline: Decodable {
        struct Entry: Decodable { var event: Event }
        var entries: [Entry]
    }
    struct Detail: Decodable {
        struct Thread: Decodable { var thread_id: String; var kind: String }
        var payload: [String: CoreJSON]
        var paragraphs: [CoreJSON]
        var thread: Thread?
    }
    struct SourceList: Decodable {
        struct Source: Decodable { var kind: String; var policy: SourcePolicy }
        var sources: [Source]
    }

    func imported() async throws -> [Event] {
        let data = try await channel.tool("timeline", arguments: JSONEncoder().encode([
            "start": clock.addingTimeInterval(-100 * 86_400).ISO8601Format(),
            "end": clock.addingTimeInterval(100 * 86_400).ISO8601Format()
        ]))
        return try JSONDecoder().decode(Timeline.self, from: data).entries.map(\.event)
    }

    let denied = SyntheticCalendar(calendarAccess: .notDetermined, remindersAccess: .denied)
    let deniedImporter = CalendarTimelineImporter(source: denied, now: { clock })
    #expect(await deniedImporter.sync(on: channel, manual: true) == false)
    #expect(await denied.reads == 0)
    let _: CoreJSON = try await channel.post("/local/power", body: ["action": "set_pace", "pace": "manual"])
    #expect(await importer.sync(on: channel) == true)
    #expect(await source.reads == 0)
    #expect(try await imported().isEmpty)

    let exclusions = ["synthetic-private"]
    let cpuStart = BackgroundPower.Mark.now()
    #expect(await importer.sync(on: channel, excluding: exclusions, manual: true) == false)
    let cpuMs = BackgroundPower.Mark.now().cpuMs - cpuStart.cpuMs
    print("SYNTHETIC app.calendar_sync first pass: \(cpuMs) ms app process CPU")
    struct Energy: Decodable {
        struct Day: Decodable {
            struct Kind: Decodable { var kind: String; var runs: Int }
            var kinds: [Kind]
        }
        var days: [Day]
    }
    let ledger: Energy = try await channel.app("energy_summary", ["start": "today"])
    #expect(ledger.days.flatMap(\.kinds).first { $0.kind == "app.calendar_sync" }?.runs == 1)
    let first = try await imported()
    #expect(first.map(\.title).sorted() == ["SYNTHETIC past", "SYNTHETIC reminder", "SYNTHETIC series", "SYNTHETIC series"])
    #expect(first.filter { $0.kind == "reminder.item" }.count == 1)

    var threadIDs = Set<String>()
    for occurrence in first.filter({ $0.title == "SYNTHETIC series" }) {
        let detail: Detail = try await channel.app("get_event", ["event_id": .string(occurrence.event_id)])
        let thread = try #require(detail.thread)
        #expect(thread.kind == "calendar_series")
        #expect(detail.payload["attendees"] == .array([.object(["name": .string("SYNTHETIC Attendee")])]))
        #expect(detail.paragraphs.isEmpty)
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let start = try #require(formatter.date(from: occurrence.start))
        let end = try #require(occurrence.end.flatMap(formatter.date(from:)))
        #expect(end.timeIntervalSince(start) == 1800)
        threadIDs.insert(thread.thread_id)
    }
    #expect(threadIDs.count == 1)
    let sources: SourceList = try await channel.get("/local/sources")
    let agendaSources = sources.sources.filter { ["calendar.system", "reminders.system"].contains($0.kind) }
    #expect(agendaSources.count == 2 && agendaSources.allSatisfy { !$0.policy.agent_visible })

    let restarted = CalendarTimelineImporter(source: source, now: { clock })
    #expect(await restarted.sync(on: channel, excluding: exclusions, manual: true) == false)
    #expect(try await imported().map(\.event_id) == first.map(\.event_id))
    await source.add(event("new", 70))
    #expect(await restarted.sync(on: channel, excluding: exclusions, manual: true) == false)
    #expect(try await imported().map(\.title).sorted() ==
            ["SYNTHETIC new", "SYNTHETIC past", "SYNTHETIC reminder", "SYNTHETIC series", "SYNTHETIC series"])
}

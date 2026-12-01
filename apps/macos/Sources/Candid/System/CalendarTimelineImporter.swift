import CandidClient
import Foundation
import OSLog
import TimelineConnectors

/// Reads through the platform adapter and delivers the connector's batches over the existing local channel.
actor CalendarTimelineImporter {
    private struct Batch: Encodable {
        var source_id: String
        var cursor_after: ConnectorCursor
        var threads: [ConnectorThread]
        var events: [ConnectorEvent]
    }

    private struct Occurrence: Encodable {
        var source_id: String
        var calendar_id: String
        var key: String
        var start: Int64
        var end: Int64
        var title: String
        var modified: Int64?
        var confirmed: Bool
        var all_day: Bool
        var attendees: [String]
    }

    private struct Snapshot: Encodable {
        let action = "calendar_snapshot"
        var request: Int64
        var items: [Occurrence]?
    }

    private struct Acknowledgement: Decodable { var ok: Bool }

    private static let logger = Logger(subsystem: "io.github.candid-oss.candid", category: "calendar-sync")
    private let source: any CalendarDataSource
    private let now: @Sendable () -> Date
    private var cursorsBySource: [String: [String: String]] = [:]
    private var snapshotRequest: Int64 = 0

    init(source: any CalendarDataSource, now: @escaping @Sendable () -> Date = { Date() }) {
        self.source = source
        self.now = now
    }

    @discardableResult func invalidateSchedule(on channel: LocalChannel) async -> Int64 {
        snapshotRequest = Int64(clamping: DispatchTime.now().uptimeNanoseconds)
        let request = snapshotRequest
        let _: Acknowledgement? = try? await channel.post("/local/context", body: Snapshot(request: request, items: nil))
        return request
    }

    /// Returns whether a change to the power gate should retry the import.
    func sync(on channel: LocalChannel, excluding: [String] = [], manual: Bool = false) async -> Bool {
        let request = await invalidateSchedule(on: channel)
        let eventsAllowed = source.eventsAuthorization() == .authorized
        let remindersAllowed = source.remindersAuthorization() == .authorized
        guard !Task.isCancelled, eventsAllowed || remindersAllowed else { return false }
        let work = AppBackgroundWork.calendarSync
        if await BackgroundPower.allows(work, on: channel, manual: manual) != nil { return true }
        guard !Task.isCancelled else { return false }

        let start = BackgroundPower.Mark.now()
        var policy = CalendarConnector.defaultPolicy
        policy.agentVisible = false
        policy.exclude.threads = excluding
        var options = CalendarConnectorOptions(policy: policy)
        options.pastWindowDays = 90
        options.now = now

        if eventsAllowed {
            if let id = await deliver(CalendarConnector(source: source, options: options), on: channel, policy: policy) {
                await publishSchedule(on: channel, request: request, sourceID: id, excluding: excluding)
            }
        }
        if remindersAllowed && !Task.isCancelled {
            _ = await deliver(RemindersConnector(source: source, options: options), on: channel, policy: policy)
        }

        let end = BackgroundPower.Mark.now()
        await BackgroundPower.account(work, on: channel, subject: "eventkit",
                                      cpuMs: end.cpuMs - start.cpuMs, wallMs: end.wallMs - start.wallMs)
        return false
    }

    private func deliver(_ connector: any Connector, on channel: LocalChannel, policy: ConnectorPolicy) async -> String? {
        let description = connector.describe()
        var sourcePolicy = SourcePolicy(store_text: policy.storeText, store_media: policy.storeMedia)
        sourcePolicy.agent_visible = policy.agentVisible
        do {
            try Task.checkCancellation()
            let id = try await channel.registerSource(kind: description.kind, name: description.displayName, policy: sourcePolicy)
            try Task.checkCancellation()
            let result = try await connector.sync(cursors: cursorsBySource[id] ?? [:], options: SyncOptions())
            var failures = result.issues.count
            for batch in result.batches {
                try Task.checkCancellation()
                do {
                    // A window miss alone is insufficient to tombstone an EventKit item.
                    let body = Batch(source_id: id, cursor_after: batch.cursorAfter, threads: batch.threads, events: batch.events)
                    let _: IngestResult = try await channel.post("/local/ingest", body: body, timeout: 120)
                    cursorsBySource[id, default: [:]][batch.cursorAfter.stream] = batch.cursorAfter.cursor
                } catch {
                    failures += 1
                }
            }
            if failures > 0 {
                Self.logger.error("Calendar sync encountered \(failures, privacy: .public) stream failures")
            }
            return id
        } catch is CancellationError {
            return nil
        } catch ConnectorError.notAuthorized {
            // System permission can be revoked between the initial check and the fetch.
            return nil
        } catch {
            Self.logger.error("Calendar sync failed for \(description.kind, privacy: .public)")
            return nil
        }
    }

    private func publishSchedule(on channel: LocalChannel, request: Int64, sourceID: String, excluding: [String]) async {
        let instant = now()
        let start = Calendar.current.startOfDay(for: instant)
        guard let end = Calendar.current.date(byAdding: .day, value: 1, to: start) else { return }
        let range = DateInterval(start: start, end: end)
        let ms: (Date) -> Int64 = { Int64(($0.timeIntervalSince1970 * 1000).rounded()) }
        do {
            let calendars = try await source.calendars().filter { !excluding.contains($0.id) }
            var items: [Occurrence] = []
            for calendar in calendars {
                try Task.checkCancellation()
                for row in try await source.events(calendarId: calendar.id, range: range) {
                    // A recurring instance without its original occurrence is ambiguous after a move.
                    guard row.status != "canceled", !row.isRecurring || row.occurrenceStart != nil else { continue }
                    let key = (row.isRecurring ? row.occurrenceStart : nil).map { "\(row.itemId)#\(ms($0))" } ?? row.itemId
                    let title = String(row.title.prefix(120))
                    items.append(Occurrence(source_id: sourceID, calendar_id: row.calendarId, key: key, start: ms(row.start), end: ms(row.end),
                        title: title, modified: row.lastModified.map(ms), confirmed: row.status == "confirmed",
                        all_day: row.isAllDay, attendees: row.attendees.compactMap(\.name).prefix(12).map { String($0.prefix(40)) }))
                }
            }
            try Task.checkCancellation()
            guard request == snapshotRequest, source.eventsAuthorization() == .authorized else { return }
            items.sort { ($0.start, $0.key) < ($1.start, $1.key) }
            let _: Acknowledgement = try await channel.post("/local/context",
                body: Snapshot(request: request, items: Array(items.prefix(128))))
        } catch { /* A partial or inaccessible calendar cannot attest to the current schedule. */ }
    }
}

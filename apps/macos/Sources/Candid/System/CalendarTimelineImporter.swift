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

    private static let logger = Logger(subsystem: "io.github.candid-oss.candid", category: "calendar-sync")
    private let source: any CalendarDataSource
    private let now: @Sendable () -> Date
    private var cursorsBySource: [String: [String: String]] = [:]

    init(source: any CalendarDataSource, now: @escaping @Sendable () -> Date = { Date() }) {
        self.source = source
        self.now = now
    }

    /// Returns whether a change to the power gate should retry the import.
    func sync(on channel: LocalChannel, excluding: [String] = [], manual: Bool = false) async -> Bool {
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
            await deliver(CalendarConnector(source: source, options: options), on: channel, policy: policy)
        }
        if remindersAllowed && !Task.isCancelled {
            await deliver(RemindersConnector(source: source, options: options), on: channel, policy: policy)
        }

        let end = BackgroundPower.Mark.now()
        await BackgroundPower.account(work, on: channel, subject: "eventkit",
                                      cpuMs: end.cpuMs - start.cpuMs, wallMs: end.wallMs - start.wallMs)
        return false
    }

    private func deliver(_ connector: any Connector, on channel: LocalChannel, policy: ConnectorPolicy) async {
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
        } catch is CancellationError {
            return
        } catch ConnectorError.notAuthorized {
            // System permission can be revoked between the initial check and the fetch.
            return
        } catch {
            Self.logger.error("Calendar sync failed for \(description.kind, privacy: .public)")
        }
    }
}

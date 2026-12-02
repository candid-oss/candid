import CandidClient
import Foundation
import Observation

/// An initial request, a successful empty response and a failed request are different
/// presentation states. Reloads discard the prior projection so a revoked row can disappear.
@MainActor @Observable final class ContextLoad<Value: Sendable> {
    enum Phase {
        case loading
        case loaded(Value)
        case failed
    }

    private(set) var phase: Phase = .loading
    /// Every request gets a number. A result shows if it is newer than the last one shown and was
    /// asked after the last `clear()` (a different day or entry). Refreshes never discard a request
    /// still in flight: while recording, change events arrive about once a second, and dropping
    /// in-flight results meant a page slower than that never appeared.
    private var issued = 0
    private var floor = 0
    private var shown = 0
    @ObservationIgnored private var refreshing = false
    @ObservationIgnored private var pending: (() async throws -> Value)?
    @ObservationIgnored private var lastRefresh: ContinuousClock.Instant?

    var value: Value? {
        if case .loaded(let value) = phase { return value }
        return nil
    }

    func clear() {
        issued += 1
        floor = issued
        phase = .loading
    }

    @discardableResult
    func load(preservingCurrent: Bool = false, _ read: () async throws -> Value) async -> Bool {
        if !preservingCurrent { clear() }
        issued += 1
        let attempt = issued
        do {
            let value = try await read()
            guard attempt >= floor, attempt > shown else { return false }
            shown = attempt
            phase = .loaded(value)
            return true
        } catch {
            guard attempt >= floor, attempt > shown else { return false }
            // A failed background refresh keeps what is on screen; only a first load shows the failure.
            if self.value == nil || !preservingCurrent { shown = attempt; phase = .failed }
            return false
        }
    }

    /// Refresh for a change event: at most one request in flight, at most one every `minInterval`,
    /// and the latest request asked meanwhile runs once when the current one returns.
    func refresh(minInterval: Duration = .seconds(3), _ read: @escaping () async throws -> Value) async {
        if refreshing { pending = read; return }
        refreshing = true
        defer { refreshing = false }
        var next: (() async throws -> Value)? = read
        while let current = next {
            if let last = lastRefresh {
                let waited = last.duration(to: .now)
                if waited < minInterval { try? await Task.sleep(for: minInterval - waited) }
            }
            lastRefresh = .now
            await load(preservingCurrent: true, current)
            next = pending
            pending = nil
        }
    }
}

/// A server acknowledgement gates the visible mutation. Re-read after failures too:
/// the write may have succeeded before its acknowledgement was lost.
@MainActor @Observable final class ContextMutation {
    private(set) var saving = false
    private(set) var failed = false

    func dismissError() { failed = false }

    @discardableResult
    func submit(_ request: ContextWrite, via channel: ContextChannel, refresh: () async -> Void) async -> Bool {
        guard !saving else { return false }
        saving = true
        failed = false
        defer { saving = false }
        do {
            try await channel.write(request)
            await refresh()
            return true
        } catch {
            await refresh()
            if !Task.isCancelled { failed = true }
            return false
        }
    }
}

struct ContextDaySections {
    let isToday: Bool
    let current: ContextThread?
    let waiting: [ContextLoop]
    let waitingTotal: Int
    let meetings: [ContextSchedule]
    let schedule: [ContextSchedule]
    let gaps: [ContextGap]

    init(_ response: ContextToday, today: String) {
        isToday = response.date == today
        current = isToday ? response.now?.thread : nil
        let ownOpenLoops = (response.waitingOnYou ?? []).filter { $0.owner == .me && $0.state == .open }
        waiting = isToday ? Array(ownOpenLoops.prefix(3)) : []
        waitingTotal = isToday ? response.waitingOnYouTotal ?? waiting.count : 0
        meetings = isToday ? Array((response.nearMeetings ?? []).prefix(3)) : []
        let visible = Set(meetings.map(\.id))
        schedule = response.schedule.filter { !visible.contains($0.id) }
        gaps = response.gaps.filter { !$0.filled }
    }
}

enum ContextDates {
    static func key(_ date: Date, in timeZone: TimeZone = .autoupdatingCurrent) -> String {
        let formatter = DateFormatter()
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = timeZone
        formatter.dateFormat = "yyyy-MM-dd"
        return formatter.string(from: date)
    }

    static func date(_ key: String) -> Date? {
        let formatter = DateFormatter()
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = .autoupdatingCurrent
        formatter.dateFormat = "yyyy-MM-dd"
        guard let date = formatter.date(from: key), self.key(date) == key else { return nil }
        return date
    }

    static func timestamp(_ ms: Int64) -> Date {
        Date(timeIntervalSince1970: Double(ms) / 1_000)
    }
}

enum ContextDayProjection: Sendable {
    case published(ContextToday, blocks: ContextPage<ContextBlock>?)
    case blocks(date: String, ContextPage<ContextBlock>)

    var blockPage: ContextPage<ContextBlock>? {
        switch self {
        case .published(_, let page): page
        case .blocks(_, let page): page
        }
    }
}

extension ContextChannel {
    /// A staged core reports an unpublished operation with a specific error. Other failures still reach the view.
    func readIfPublished<Response>(_ request: ContextRead<Response>) async throws -> Response? {
        do { return try await read(request) }
        catch CoreError.service(404, "unknown_tool", _) { return nil }
    }

    func dayProjection(_ date: String, blockCursor: String? = nil) async throws -> ContextDayProjection {
        if let today = try await readIfPublished(.today(date)) {
            guard today.date == date else { throw CoreError.badResponse }
            let blocks: ContextPage<ContextBlock>? = if let blockCursor {
                try await read(.dayBlocks(date, cursor: blockCursor))
            } else {
                today.activityBlocks
            }
            return .published(today, blocks: blocks)
        }
        return .blocks(date: date, try await read(.dayBlocks(date, cursor: blockCursor)))
    }
}

/// Both the main window and the floating panel use the active App channel and exact permission checks.
@MainActor struct ContextSurfaceSource {
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    let modelConfigured: Bool
    let recordingStarted: Bool
    let revision: Int
    let todayKey: String
    let previewIdentity: Int?

    init?(assistant: FloatingAssistant, preview: ContextPreview) {
        if assistant.session.isDemo {
            guard let samples = preview.samples else { return nil }
            channel = samples.channel
            evidence = samples.evidence
            modelConfigured = samples.scenario.modelConfigured
            recordingStarted = assistant.session.isRecording || samples.scenario.recordingStarted
            revision = preview.revision
            todayKey = preview.todayKey
            previewIdentity = preview.revision
        } else {
            let service = TimelineService.shared
            guard let local = service.channel else { return nil }
            channel = local.context
            evidence = .versioned(via: local.context)
            modelConfigured = assistant.contextModels.hasConnectedTextModel
            recordingStarted = assistant.session.isRecording || service.events > 0
                || UserDefaults.standard.bool(forKey: OnboardingModel.doneKey)
            revision = service.jobsVersion
            todayKey = ContextDates.key(Date())
            previewIdentity = nil
        }
    }
}

extension ModelSettingsModel {
    var hasConnectedTextModel: Bool {
        config.providers.contains { provider in
            provider.enabled && config.models(of: provider.providerID).contains { $0.modalities.contains("text") }
                && (provider.secretRef == nil || keyPresent.contains(provider.providerID))
        }
    }
}

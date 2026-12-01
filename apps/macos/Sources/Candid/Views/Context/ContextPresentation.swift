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
    private var generation = 0

    var value: Value? {
        if case .loaded(let value) = phase { return value }
        return nil
    }

    func clear() {
        generation += 1
        phase = .loading
    }

    @discardableResult
    func load(preservingCurrent: Bool = false, _ read: () async throws -> Value) async -> Bool {
        if preservingCurrent { generation += 1 } else { clear() }
        let attempt = generation
        do {
            let value = try await read()
            guard attempt == generation, !Task.isCancelled else { return false }
            phase = .loaded(value)
            return true
        } catch {
            guard attempt == generation, !Task.isCancelled else { return false }
            phase = .failed
            return false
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

    static func timestamp(_ ms: Int64) -> Date {
        Date(timeIntervalSince1970: Double(ms) / 1_000)
    }
}

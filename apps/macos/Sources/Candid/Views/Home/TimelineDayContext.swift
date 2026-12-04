import CandidClient
import CandidLocalization
import Foundation
import Observation

/// What the core has organized for the day on the timeline (`day_timeline`), and the few things worth a glance on
/// today (`today`: what waits on you, the next meeting). Reloads on a new day; refreshes on core changes at most every
/// few seconds without dropping results already on screen (docs/records/release-recovery.md#today).
@MainActor @Observable final class TimelineDayContext {
    /// Shared with the window chrome, which shows 「整理到 16:40」 for today.
    static let shared = TimelineDayContext()

    private(set) var date: String?
    private(set) var blocks: [ContextTimelineBlock] = []
    private(set) var organizedUntil: Date?
    private(set) var today: ContextToday?
    private(set) var todayFailed = false
    /// The day's blocks have loaded once (an empty day included).
    private(set) var loaded = false

    @ObservationIgnored private let blockLoad = ContextLoad<ContextTimelinePage>()
    @ObservationIgnored private let todayLoad = ContextLoad<ContextToday?>()

    /// Organizing has read at least one block of the day: the organizing lane and organized names show.
    var hasCuration: Bool { blocks.contains { $0.read && $0.main != nil } }
    var curatedMarks: [TimelineBlockMark] { blocks.filter { $0.read && $0.main != nil }.map(TimelineBlockMark.init) }

    func load(_ date: String, channel: ContextChannel, includeToday: Bool = false) async {
        if date != self.date {
            self.date = date
            blocks = []; organizedUntil = nil; today = nil; todayFailed = false; loaded = false
            blockLoad.clear(); todayLoad.clear()
        }
        async let blocks: Void = loadBlocks(date, channel: channel, refresh: false)
        async let glance: Void = includeToday ? loadToday(date, channel: channel, refresh: false) : ()
        _ = await (blocks, glance)
    }

    func refresh(channel: ContextChannel, includeToday: Bool = false) async {
        guard let date else { return }
        async let blocks: Void = loadBlocks(date, channel: channel, refresh: true)
        async let glance: Void = includeToday ? loadToday(date, channel: channel, refresh: true) : ()
        _ = await (blocks, glance)
    }

    private func loadBlocks(_ date: String, channel: ContextChannel, refresh: Bool) async {
        let read: () async throws -> ContextTimelinePage = {
            var page = try await channel.read(.dayTimeline(date))
            var items = page.items
            // A very busy day can need a second page; three are far more than a day has.
            for _ in 0..<3 {
                guard let cursor = page.nextCursor else { break }
                page = try await channel.read(.dayTimeline(date, cursor: cursor))
                items += page.items
            }
            return ContextTimelinePage(date: date, items: items, organizedUntil: page.organizedUntil)
        }
        if refresh { await blockLoad.refresh(read) } else { await blockLoad.load(read) }
        guard date == self.date else { return }
        if let page = blockLoad.value, page.date == date {
            if page.items != blocks { blocks = page.items }
            organizedUntil = page.organizedUntil.map(ContextDates.timestamp)
        }
        loaded = true
    }

    private func loadToday(_ date: String, channel: ContextChannel, refresh: Bool) async {
        let read: () async throws -> ContextToday? = { try await channel.readIfPublished(.today(date)) }
        if refresh { await todayLoad.refresh(read) } else { await todayLoad.load(read) }
        guard date == self.date else { return }
        if case .failed = todayLoad.phase { todayFailed = true }
        else { todayFailed = false }
        if let response = todayLoad.value ?? nil, response.date == date { today = response }
    }
}

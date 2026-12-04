import Foundation
import Observation

/// Today reads only conversation headers. Opening a row loads its messages through AIPageModel.
@MainActor @Observable final class TodayConversationList {
    private(set) var items: [AIConversation] = []
    private(set) var nextCursor: String?
    private(set) var loading = false
    private(set) var failed = false

    func loadInitial() async { await load(cursor: nil) }

    func loadNext() async { await load(cursor: nextCursor) }

    private func load(cursor: String?) async {
        guard let channel = TimelineService.shared.channel, !loading else { return }
        loading = true
        defer { loading = false }
        do {
            let page = try await AIConversationClient(channel: channel).list(cursor: cursor, limit: cursor == nil ? 3 : 12)
            guard !Task.isCancelled else { return }
            let prior = cursor == nil ? [] : items
            let seen = Set(prior.map(\.id))
            items = prior + page.conversations.filter { !seen.contains($0.id) }.map {
                AIConversation(id: $0.id, title: $0.title, created: $0.created, updated: $0.updated)
            }
            nextCursor = page.next_cursor
            failed = false
        } catch {
            if !Task.isCancelled { failed = true }
        }
    }
}

import CandidClient
import Foundation

/// Maintains an in-memory view of the core's history. The page serializes these calls with live-turn writes.
@MainActor
final class AIConversationHistory {
    private struct Saved {
        var conversation: AIConversation
        var revision: UInt64
    }
    private var known: [UUID: Saved] = [:]
    private var checkedLegacy = false
    private let legacyDirectory: URL?

    init(legacyDirectory: URL? = nil) {
        self.legacyDirectory = legacyDirectory
    }

    var conversations: [AIConversation] {
        known.values.map(\.conversation).sorted { $0.updated > $1.updated }
    }

    func refresh(_ channel: LocalChannel, allowStandardMigration: Bool) async throws {
        let client = AIConversationClient(channel: channel)
        var migrationError: Error?
        if !checkedLegacy {
            do {
                try await migrate(channel, client: client, allowStandard: allowStandardMigration)
                checkedLegacy = true
            } catch {
                migrationError = error
            }
        }
        var cursor: String?
        var next: [UUID: Saved] = [:]
        repeat {
            let page = try await client.list(cursor: cursor)
            for header in page.conversations {
                next[header.id] = try await pull(header.id, client: client)
            }
            cursor = page.next_cursor
        } while cursor != nil
        known = next
        if let migrationError { throw migrationError }
    }

    func save(_ chat: AIConversation, channel: LocalChannel) async throws {
        guard !chat.messages.isEmpty else { return }
        let client = AIConversationClient(channel: channel)
        let previous: Saved?
        do { previous = try await pull(chat.id, client: client) }
        catch CoreError.service(404, _, _) { previous = nil }
        guard let old = previous else {
            let revision = try await client.create(chat.id, title: chat.title, created: chat.created, messages: chat.messages)
            known[chat.id] = Saved(conversation: chat, revision: revision)
            return
        }
        let prior = Dictionary(uniqueKeysWithValues: old.conversation.messages.map { ($0.id, $0) })
        let incoming = Set(chat.messages.map(\.id))
        let removed = old.conversation.messages.map(\.id).filter { !incoming.contains($0) }
        let changed = chat.messages.filter { message in
            prior[message.id]?.summaryOnly != true && message.summaryOnly != true && prior[message.id] != message
        }
        var revision = old.revision
        if !removed.isEmpty || !changed.isEmpty {
            revision = try await client.update(chat.id, revision: revision, upsert: changed, remove: removed)
        }
        if chat.title != old.conversation.title {
            revision = try await client.rename(chat.id, revision: revision, title: chat.title)
        }
        var kept = chat
        kept.messages = chat.messages.map { message in
            guard let old = prior[message.id], old.summaryOnly == true else { return message }
            return old
        }
        known[chat.id] = Saved(conversation: kept, revision: revision)
    }

    func open(_ id: UUID, channel: LocalChannel) async throws -> AIConversation {
        let latest = try await pull(id, client: AIConversationClient(channel: channel))
        known[id] = latest
        return latest.conversation
    }

    func rename(_ id: UUID, title: String, channel: LocalChannel) async throws {
        let client = AIConversationClient(channel: channel)
        var latest = try await pull(id, client: client)
        latest.revision = try await client.rename(id, revision: latest.revision, title: title)
        latest.conversation.title = title
        known[id] = latest
    }

    func delete(_ id: UUID, channel: LocalChannel) async throws {
        let client = AIConversationClient(channel: channel)
        let header = try await client.read(id, limit: 1).conversation
        try await client.delete(id, revision: header.revision)
        known.removeValue(forKey: id)
    }

    private func pull(_ id: UUID, client: AIConversationClient) async throws -> Saved {
        var page = try await client.read(id)
        let header = page.conversation
        var messages = page.messages
        while let cursor = page.next_cursor {
            page = try await client.read(id, cursor: cursor)
            guard page.conversation.revision == header.revision else { throw CoreError.badResponse }
            messages.append(contentsOf: page.messages)
        }
        return Saved(conversation: AIConversation(id: id, title: header.title, created: header.created,
                                                   updated: header.updated, messages: messages), revision: header.revision)
    }

    private func migrate(_ channel: LocalChannel, client: AIConversationClient, allowStandard: Bool) async throws {
        let health = try await channel.health()
        let standard = AIConversationStore.standard.directory
        let expected = standard.deletingLastPathComponent().appendingPathComponent("timeline").standardizedFileURL.path
        let isStandard = URL(fileURLWithPath: health.root).standardizedFileURL.path == expected
        guard let directory = legacyDirectory ?? (allowStandard && isStandard ? standard : nil) else { return }
        let staging = URL(fileURLWithPath: health.staging_dir, isDirectory: true)
        var firstError: Error?
        if legacyDirectory == nil, isStandard, allowStandard {
            do {
                try await compactOldPi(in: standard.deletingLastPathComponent().appendingPathComponent("pi/sessions"), staging: staging, client: client)
            } catch {
                firstError = error
            }
        }
        guard FileManager.default.fileExists(atPath: directory.path) else {
            if let firstError { throw firstError }
            return
        }
        let files = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: [.isRegularFileKey, .isSymbolicLinkKey])
        for file in files where file.pathExtension == "json" {
            do {
                try await migrate(file, client: client, staging: staging)
            } catch {
                if firstError == nil { firstError = error }
            }
        }
        if let firstError { throw firstError }
    }

    private func managedPiFiles(in directory: URL) -> [URL] {
        let files = FileManager.default.enumerator(at: directory, includingPropertiesForKeys: [.isRegularFileKey, .isSymbolicLinkKey])
        return files?.allObjects.compactMap { $0 as? URL }.filter { $0.pathExtension == "jsonl" } ?? []
    }

    private func compactOldPi(in directory: URL, staging: URL, client: AIConversationClient) async throws {
        let manager = FileManager.default
        for source in managedPiFiles(in: directory) {
            let attributes = try source.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
            guard attributes.isRegularFile == true && attributes.isSymbolicLink != true else { continue }
            let id = UUID()
            let stem = "ai-chat-" + id.uuidString.lowercased()
            let staged = staging.appendingPathComponent(stem + ".jsonl")
            let output = staging.appendingPathComponent(stem + ".compacted")
            try manager.copyItem(at: source, to: staged)
            defer { try? manager.removeItem(at: staged); try? manager.removeItem(at: output) }
            if try await client.compactManagedPi(staged: id), manager.contentsEqual(atPath: source.path, andPath: staged.path) {
                let bytes = try Data(contentsOf: output)
                try bytes.write(to: source, options: .atomic)
                try manager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: source.path)
            }
        }
    }

    private func migrate(_ file: URL, client: AIConversationClient, staging: URL) async throws {
        let values = try file.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
        guard values.isRegularFile == true, values.isSymbolicLink != true,
              let expected = UUID(uuidString: file.deletingPathExtension().lastPathComponent) else { return }
        let stagedID = UUID()
        let staged = staging.appendingPathComponent("ai-chat-" + stagedID.uuidString.lowercased() + ".json")
        try FileManager.default.copyItem(at: file, to: staged)
        defer { try? FileManager.default.removeItem(at: staged) }
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: staged.path)
        let receipt = try await client.importLegacy(staged: stagedID, expected: expected)
        guard receipt.id == expected else { throw CoreError.badResponse }
        do {
            let saved = try await pull(expected, client: client)
            if receipt.imported && saved.conversation.messages.count != receipt.messages { throw CoreError.badResponse }
        } catch CoreError.service(404, _, _) where !receipt.imported {
            // A deleted conversation has a tombstone. Its legacy file must not be replayed.
        }
        guard FileManager.default.contentsEqual(atPath: file.path, andPath: staged.path) else { return }
        try FileManager.default.removeItem(at: file)
    }
}

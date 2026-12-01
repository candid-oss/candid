import AppKit
import CandidClient
import CoreServices
import Foundation

/// FSEvents supplies paths and drop notifications. The core owns consent, file reads and power decisions.
@MainActor final class ProjectFolderWatcher {
    static let shared = ProjectFolderWatcher()

    private struct Source: Decodable {
        struct Config: Decodable { let path: String? }
        let source_id: String
        let kind: String
        let status: String
        let config: Config
    }

    private struct Sources: Decodable { let sources: [Source] }
    private struct Outcome: Decodable { let state: String }

    private enum Pending {
        case full
        case paths(Set<String>)

        func merging(_ other: Pending) -> Pending {
            guard case .paths(let lhs) = self, case .paths(let rhs) = other else { return .full }
            let combined = lhs.union(rhs)
            return combined.count > 4096 ? .full : .paths(combined)
        }
    }

    private var channel: LocalChannel?
    private var stream: FSEventStreamRef?
    private let queue = DispatchQueue(label: "io.github.candid-oss.candid.project-folders", qos: .utility)
    private var roots: [String: String] = [:]
    private var pending: [String: Pending] = [:]
    private var scanTask: Task<Void, Never>?
    private var revision = 0
    private var streamRevision = 0
    private var rerun = false
    private var wakeObserver: NSObjectProtocol?

    func start(channel: LocalChannel) {
        stop()
        self.channel = channel
        wakeObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.retry() }
        }
        reload()
    }

    func stop() {
        revision += 1
        stopStream()
        scanTask?.cancel()
        scanTask = nil
        roots = [:]
        pending = [:]
        channel = nil
        rerun = false
        if let wakeObserver { NSWorkspace.shared.notificationCenter.removeObserver(wakeObserver) }
        wakeObserver = nil
    }

    /// Re-reads consent on a connector settings event and starts watching before requesting catch-up.
    func reload() {
        guard let channel else { return }
        revision += 1
        let expected = revision
        Task {
            guard let reply = try? await channel.send("GET", "/local/connectors").checked(),
                  let result = try? JSONDecoder().decode(Sources.self, from: reply),
                  expected == revision else { return }
            let wanted = Dictionary(uniqueKeysWithValues: result.sources.compactMap { source -> (String, String)? in
                guard source.kind == "project.folder", ["active", "error"].contains(source.status),
                      let path = source.config.path else { return nil }
                return (source.source_id, path)
            })
            if wanted != roots || stream == nil {
                stopStream()
                roots = wanted
                if !wanted.isEmpty { watch(Array(wanted.values)) }
            }
            pending = Dictionary(uniqueKeysWithValues: wanted.keys.map { ($0, .full) })
            retry()
        }
    }

    func retry() {
        guard let channel else { return }
        if scanTask != nil {
            rerun = true
            return
        }
        guard !pending.isEmpty else { return }
        let work = pending
        let expected = revision
        pending = [:]
        scanTask = Task(priority: .background) {
            for (id, item) in work {
                guard !Task.isCancelled, expected == revision else { break }
                var request: [String: Any] = ["action": "project_sync", "source_id": id]
                if case .paths(let paths) = item { request["paths"] = paths.sorted() }
                let result = try? await Self.submit(request, via: channel)
                guard !Task.isCancelled, expected == revision else { break }
                if result?.state != "synced" { enqueue(item, for: id) }
            }
            guard !Task.isCancelled else { return }
            scanTask = nil
            if rerun {
                rerun = false
                retry()
            }
        }
    }

    private static func submit(_ request: [String: Any], via channel: LocalChannel) async throws -> Outcome {
        let data = try JSONSerialization.data(withJSONObject: request)
        let response = try await channel.send("POST", "/local/connectors", body: data, timeout: 180).checked()
        return try JSONDecoder().decode(Outcome.self, from: response)
    }

    private func enqueue(_ work: Pending, for id: String) {
        pending[id] = pending[id]?.merging(work) ?? work
    }

    private func changed(_ paths: [String], rescan: Bool, generation: Int) {
        guard generation == streamRevision else { return }
        for (id, root) in roots {
            if rescan || paths.contains(root) {
                enqueue(.full, for: id)
            } else {
                let matching = Set(paths.filter { $0.hasPrefix(root + "/") })
                if !matching.isEmpty { enqueue(matching.count > 4096 ? .full : .paths(matching), for: id) }
            }
        }
        retry()
    }

    private func stopStream() {
        streamRevision += 1
        guard let stream else { return }
        FSEventStreamStop(stream)
        FSEventStreamInvalidate(stream)
        FSEventStreamRelease(stream)
        self.stream = nil
    }

    private func watch(_ paths: [String]) {
        let generation = streamRevision
        let box = Unmanaged.passRetained(Callback { [weak self] paths, rescan in
            Task { @MainActor in self?.changed(paths, rescan: rescan, generation: generation) }
        })
        var context = FSEventStreamContext(version: 0, info: box.toOpaque(), retain: nil, release: { info in
            if let info { Unmanaged<Callback>.fromOpaque(info).release() }
        }, copyDescription: nil)
        let flags = FSEventStreamCreateFlags(kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagUseCFTypes
            | kFSEventStreamCreateFlagIgnoreSelf | kFSEventStreamCreateFlagWatchRoot)
        guard let stream = FSEventStreamCreate(nil, Self.received, &context, paths as CFArray,
                                               FSEventStreamEventId(kFSEventStreamEventIdSinceNow), 5, flags) else {
            box.release()
            return
        }
        FSEventStreamSetDispatchQueue(stream, queue)
        if FSEventStreamStart(stream) {
            self.stream = stream
        } else {
            FSEventStreamInvalidate(stream)
            FSEventStreamRelease(stream)
        }
    }

    private final class Callback: @unchecked Sendable {
        let deliver: @Sendable ([String], Bool) -> Void
        init(_ deliver: @escaping @Sendable ([String], Bool) -> Void) { self.deliver = deliver }
    }

    private static let received: FSEventStreamCallback = { _, info, count, paths, flags, _ in
        guard let info, count > 0 else { return }
        let paths = (unsafeBitCast(paths, to: NSArray.self) as? [String]) ?? []
        let mustRescan = FSEventStreamEventFlags(kFSEventStreamEventFlagMustScanSubDirs
            | kFSEventStreamEventFlagUserDropped | kFSEventStreamEventFlagKernelDropped
            | kFSEventStreamEventFlagEventIdsWrapped | kFSEventStreamEventFlagRootChanged)
        let rescan = (0..<count).contains { flags[$0] & mustRescan != 0 }
        Unmanaged<Callback>.fromOpaque(info).takeUnretainedValue().deliver(paths, rescan)
    }
}

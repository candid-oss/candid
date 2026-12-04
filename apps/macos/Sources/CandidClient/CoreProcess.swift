import Darwin
import CandidLocalization
import Foundation

/// The per-user run directory: `~/Library/Application Support/Candid/run`, or `CANDID_RUN_DIR` when set.
/// The core writes `endpoint.json` and `cli.token` there for the `candid` command and MCP clients.
public enum RunDirectory {
    public static func url(environment: [String: String] = ProcessInfo.processInfo.environment) -> URL {
        if let custom = environment["CANDID_RUN_DIR"], !custom.isEmpty { return URL(fileURLWithPath: custom, isDirectory: true) }
        // A test process never reaches the user's running core: without its own run directory it gets an empty one.
        if isTestProcess(environment) {
            return FileManager.default.temporaryDirectory.appendingPathComponent("candid-test-run-\(getpid())", isDirectory: true)
        }
        return FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Candid/run", isDirectory: true)
    }

    static func isTestProcess(_ environment: [String: String]) -> Bool {
        let name = ProcessInfo.processInfo.processName
        return environment["XCTestSessionIdentifier"] != nil || environment["XCTestConfigurationFilePath"] != nil
            || name == "xctest" || name.hasPrefix("swiftpm-testing-helper") || Bundle.main.bundlePath.hasSuffix(".xctest")
            || NSClassFromString("XCTestCase") != nil
    }

    public static func endpointFile(in dir: URL) -> URL { dir.appendingPathComponent("endpoint.json") }
    public static func cliTokenFile(in dir: URL) -> URL { dir.appendingPathComponent("cli.token") }

    /// `<run>/core.sock`, or, when that path is too long for a Unix socket (104 bytes), a name derived from the run
    /// directory in this user's private temporary directory (0700).
    public static func socket(in dir: URL, temporary: URL = FileManager.default.temporaryDirectory) -> URL {
        let inRun = dir.appendingPathComponent("core.sock")
        if inRun.path.utf8.count <= 100 { return inRun }
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325 // FNV-1a: stable across launches, no dependencies
        for byte in dir.standardizedFileURL.path.utf8 { hash = (hash ^ UInt64(byte)) &* 0x0000_0100_0000_01b3 }
        return temporary.appendingPathComponent("candid-" + String(hash, radix: 16) + ".sock")
    }
}

/// How to start the core (`candid serve`) as the App's helper.
public struct CoreLaunch: Sendable, Equatable {
    public var executable: URL
    public var root: URL
    public var runDirectory: URL
    public var socket: URL
    public var ledger: URL?
    public var hub: URL?
    public var syncInterval: Int?

    public init(executable: URL, root: URL, runDirectory: URL, socket: URL? = nil, ledger: URL? = nil, hub: URL? = nil, syncInterval: Int? = nil) {
        self.executable = executable; self.root = root; self.runDirectory = runDirectory
        self.socket = socket ?? RunDirectory.socket(in: runDirectory)
        self.ledger = ledger; self.hub = hub; self.syncInterval = syncInterval
    }

    public var arguments: [String] {
        var args = ["serve", "--root", root.path, "--run-dir", runDirectory.path, "--socket", socket.path,
                    "--parent-pid", String(getpid())]
        if let ledger { args += ["--ledger", ledger.path] }
        if let hub { args += ["--hub", hub.path] }
        if let syncInterval { args += ["--sync-interval", String(syncInterval)] }
        return args
    }
}

/// Keeps one core answering on the socket. It starts `candid serve`, restarts it with backoff when it exits
/// (1, 2, 4 … 60 s; reset after a minute of healthy running). Four identical failures stop automatic retries.
/// Reuse a healthy core already on the socket. If its lock refuses our launch (exit 75), give that core the startup
/// window to answer before trying another launch.
@MainActor public final class CoreSupervisor {
    private struct Exit: Sendable {
        let status: Int32
        let signalled: Bool
        let logLine: String?
    }

    public struct Failure: Equatable, Sendable {
        public let reason: String
        public let attempts: Int
        /// Nil when automatic retries have stopped.
        public let retryAt: Date?
    }

    public enum State: Equatable, Sendable {
        case idle
        case starting
        /// `owned`: this App started it and will stop it.
        case running(pid: Int32, owned: Bool)
        case restarting(after: Double, reason: String)
        case failed(String)
        case stopped
    }

    public private(set) var state: State = .idle { didSet { if state != oldValue { onChange?(state) } } }
    public private(set) var failure: Failure?
    public var onChange: ((State) -> Void)?
    public let launch: CoreLaunch
    public let channel: LocalChannel
    public private(set) var restarts = 0
    /// Delay before the n-th consecutive restart (n from 0).
    public var backoff: (Int) -> Double = { min(60, pow(2, Double($0))) }
    /// How long a started core may take to answer before it is considered stuck and terminated.
    public var startupTimeout: Double = 60
    public private(set) var process: Process?
    private var loop: Task<Void, Never>?
    private var stopping = false
    private let log: CoreLog

    public init(launch: CoreLaunch) {
        self.launch = launch
        channel = LocalChannel(socketPath: launch.socket.path)
        log = CoreLog(file: launch.runDirectory.appendingPathComponent("core.log"))
    }

    public var lastLogLine: String? { log.lastLine }

    public func start() {
        guard loop == nil else { return }
        stopping = false
        loop = Task { [weak self] in await self?.run() }
        state = .starting
    }

    /// Stops the core this App started: SIGTERM, then up to `wait` seconds for it to finish its current pass. A core
    /// that is still busy exits on its own afterwards (it also watches for its parent going away).
    public func stop(wait: TimeInterval = 2) {
        stopping = true
        loop?.cancel(); loop = nil
        if let process, process.isRunning {
            process.terminate()
            let deadline = Date().addingTimeInterval(wait)
            while process.isRunning && Date() < deadline { usleep(20_000) }
        }
        process = nil
        failure = nil
        state = .stopped
    }

    private func reportFailure(_ reason: String, attempts: Int, retryAfter: Double? = nil) {
        failure = Failure(reason: reason, attempts: attempts, retryAt: retryAfter.map { Date().addingTimeInterval($0) })
        if let retryAfter { state = .restarting(after: retryAfter, reason: reason) }
        else { state = .failed(reason) }
    }

    private func run() async {
        defer { if !Task.isCancelled { loop = nil } }
        var failures = 0
        var repetitions = 0
        var lastReason: String?
        var launchRefusedByLock = false
        while !Task.isCancelled && !stopping {
            if failure != nil { state = .starting }
            // A bound socket can be busy opening a large library. Wait for the existing core instead of spending
            // the short retry window repeatedly asking it to yield the lock.
            let existing = try? await channel.health(timeout: launchRefusedByLock ? startupTimeout : 2)
            guard !Task.isCancelled else { return }
            if let health = existing, health.ok {
                // Someone else's core (another instance of the App): use it while it answers. Its change feed stays open
                // until that core goes away, so following it replaces polling its health.
                failure = nil
                state = .running(pid: health.pid, owned: false)
                failures = 0; repetitions = 0; lastReason = nil
                launchRefusedByLock = false
                let followed = ContinuousClock.now
                for await _ in channel.events() where Task.isCancelled || stopping { break }
                // A feed refused at once (too many subscribers) must not become a busy loop.
                if ContinuousClock.now - followed < .seconds(2) { try? await Task.sleep(for: .seconds(2)) }
                continue
            }
            guard FileManager.default.isExecutableFile(atPath: launch.executable.path) else {
                reportFailure(L("找不到核心程序：%@", launch.executable.path), attempts: failures + 1)
                return
            }
            state = .starting
            let deadline = ContinuousClock.now + .seconds(startupTimeout)
            let exits: AsyncStream<Exit>
            do { exits = try spawn() } catch {
                reportFailure(L("无法启动核心：%@", error.localizedDescription), attempts: failures + 1)
                return
            }
            var healthySince: ContinuousClock.Instant?
            var exit: Exit?
            var terminatingSince: ContinuousClock.Instant?
            var iterator = exits.makeAsyncIterator()
            // Wait until it answers, exits, or takes too long.
            while !Task.isCancelled && !stopping {
                if process?.isRunning != true { exit = await iterator.next(); break }
                let health = try? await channel.health(timeout: 1)
                guard !Task.isCancelled else { return }
                if let health, health.ok, health.pid == process?.processIdentifier, terminatingSince == nil {
                    healthySince = .now; break
                }
                if let terminatingSince, ContinuousClock.now - terminatingSince > .seconds(2),
                   let process, process.isRunning {
                    kill(process.processIdentifier, SIGKILL)
                    exit = await iterator.next()
                    break
                }
                if terminatingSince == nil, ContinuousClock.now >= deadline {
                    terminatingSince = .now
                    if process?.isRunning == true { process?.terminate() }
                }
                try? await Task.sleep(for: .milliseconds(100))
            }
            if healthySince != nil, let pid = process?.processIdentifier {
                failure = nil
                state = .running(pid: pid, owned: true)
                exit = await iterator.next()
            }
            if stopping || Task.isCancelled { break }
            process = nil
            if let healthySince, ContinuousClock.now - healthySince >= .seconds(60) {
                failures = 0; repetitions = 0; lastReason = nil
            }
            let delay = backoff(failures)
            failures += 1
            launchRefusedByLock = exit.map { !$0.signalled && $0.status == 75 } ?? false
            let code = terminatingSince != nil ? L("核心启动超时") :
                exit.map { exit in
                    if exit.signalled { return L("被信号 %@ 终止", exit.status) }
                    return exit.status == 75 ? L("另一个核心正在运行") : L("退出码 %@", exit.status)
                } ?? L("已退出")
            let detail = exit?.logLine.map { L("%@：%@", code, $0) } ?? code
            repetitions = detail == lastReason ? repetitions + 1 : 1
            lastReason = detail
            reportFailure(detail, attempts: failures, retryAfter: repetitions < 4 ? delay : nil)
            guard repetitions < 4 else { return }
            try? await Task.sleep(for: .seconds(delay))
            if !Task.isCancelled { restarts += 1 }
        }
        if stopping { state = .stopped }
    }

    private func spawn() throws -> AsyncStream<Exit> {
        let (stream, continuation) = AsyncStream<Exit>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let process = Process()
        process.executableURL = launch.executable
        process.arguments = launch.arguments
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        let pipe = Pipe()
        process.standardError = pipe
        let log = log
        log.beginRun()
        let stderrDrained = DispatchSemaphore(value: 0)
        pipe.fileHandleForReading.readabilityHandler = { handle in
            let data = handle.availableData
            if data.isEmpty {
                handle.readabilityHandler = nil
                stderrDrained.signal()
            } else {
                log.append(data)
            }
        }
        process.terminationHandler = { p in
            // Stderr and process completion arrive on separate queues. If a child kept stderr open,
            // keep the timeout short and still allow the supervisor to recover.
            _ = stderrDrained.wait(timeout: .now() + .milliseconds(200))
            continuation.yield(Exit(status: p.terminationStatus, signalled: p.terminationReason == .uncaughtSignal,
                                    logLine: log.lastLine))
            continuation.finish()
        }
        try process.run()
        self.process = process
        return stream
    }
}

/// The core's stderr (counts and states only) in `<run>/core.log`, rotated at 512 KB; the last line is kept for the
/// status shown after an exit.
final class CoreLog: @unchecked Sendable {
    let file: URL
    private let lock = NSLock()
    private var last: String?

    init(file: URL) { self.file = file }

    var lastLine: String? { lock.lock(); defer { lock.unlock() }; return last }

    func beginRun() {
        lock.lock(); defer { lock.unlock() }
        last = nil
        if let size = try? FileManager.default.attributesOfItem(atPath: file.path)[.size] as? Int, size > 512 * 1024 {
            let old = file.appendingPathExtension("1")
            try? FileManager.default.removeItem(at: old)
            try? FileManager.default.moveItem(at: file, to: old)
        }
    }

    func append(_ data: Data) {
        lock.lock(); defer { lock.unlock() }
        if let line = String(decoding: data, as: UTF8.self).split(separator: "\n").last.map(String.init), !line.isEmpty { last = line }
        if !FileManager.default.fileExists(atPath: file.path) {
            FileManager.default.createFile(atPath: file.path, contents: nil, attributes: [.posixPermissions: 0o600])
        }
        guard let handle = try? FileHandle(forWritingTo: file) else { return }
        defer { try? handle.close() }
        _ = try? handle.seekToEnd()
        try? handle.write(contentsOf: data)
    }
}

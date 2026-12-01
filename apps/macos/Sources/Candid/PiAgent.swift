import Foundation
import CandidLocalization
import CandidClient
import Darwin
import CryptoKit

// The attached Pi agent (agent-platform-v1 §4.1): Pi runs in RPC mode as a process the App manages, with only
// Candid's extension. Each run freezes model (role `agent_chat`), tools, scope and budget in the core
// (`POST /local/pi/start`); Pi gets a token for the dedicated client `candid-pi`, and every tool and model call
// goes back through the core, which checks scope and logs `access_log` and `ai_calls` (`client = pi`). The user's own
// `~/.pi` is never read: Pi gets its own HOME, agent and session folders under the App's data directory.

/// What one run may do. Frozen when the run starts; change it by starting a new run.
struct PiRunConfig: Sendable, Equatable {
    var runID = UUID().uuidString
    /// In-store writes: `annotate`, `reference`, `commitment`, `draft`. Empty: read and propose only.
    var writes: [String] = []
    /// Source IDs the run may read; nil means every source the user allows for AI.
    var sources: [String]?
    /// Live-read AI session connectors (`codex`, `claude_code`, `pi`).
    var agents: [String] = []
    /// Whether a cloud model may be used (the strictest of feature, source and role settings).
    var allowRemote = false
    var automationID: String?
    var attempt = 0
    var maxModelCalls = 12
    var maxToolCalls = 40
    var maxOutputTokens = 16_000

    var body: [String: Any] {
        var body: [String: Any] = ["run_id": runID, "writes": writes, "agents": agents, "allow_remote": allowRemote,
                                   "budget": ["max_model_calls": maxModelCalls, "max_tool_calls": maxToolCalls, "max_output_tokens": maxOutputTokens]]
        if let sources { body["sources"] = sources }
        if let automationID { body["automation_id"] = automationID; body["attempt"] = attempt }
        return body
    }
}

/// The core's answer to a run start.
struct PiRun: Decodable, Sendable, Equatable {
    struct Model: Decodable, Sendable, Equatable { var provider_id: String; var model_id: String; var destination: String; var role: String }
    struct Memory: Decodable, Sendable, Equatable { var attempt: UInt64; var timeout_ms: Int; var background: Bool; var prompt: String }
    var run_id: String
    var client_id: String
    var token: String
    var model: Model
    var tools: [String]
    var writes: [String]
    var context_note: String? = nil
    var memory: Memory? = nil
}

/// What the AI page draws.
enum PiEvent: Sendable, Equatable {
    case ready(model: String)
    case turnStarted
    case textDelta(String)
    /// A finished assistant message (its full text).
    case assistantMessage(String)
    case toolStarted(id: String, name: String, arguments: String)
    case toolFinished(id: String, name: String, result: String, isError: Bool)
    /// Pi will not continue on its own: the turn is over (or was cancelled).
    case settled(aborted: Bool)
    case error(String)
    case restarting(after: Double, reason: String)
    case stopped
}

enum PiAgentError: LocalizedError, Equatable {
    case notInstalled
    case noCore
    case notRunning
    case busy

    var errorDescription: String? {
        switch self {
        case .notInstalled: L("AI 助手的运行环境还没有安装：在「设置 → 组件」里安装 Node 和 Pi")
        case .noCore: L("时间线库尚未打开")
        case .notRunning: L("AI 还没有启动")
        case .busy: L("上一轮还没结束")
        }
    }
}

/// Where Node and Pi live: the managed component folder (installed from Settings → 组件) with the Node the components
/// resolve, or (development, tests) `CANDID_PI_NODE` and `CANDID_PI_HOME`.
struct PiInstall: Sendable {
    var node: URL
    /// Folder with the extension (`index.ts`, `system-prompt.md`) and Pi in `node_modules`.
    var home: URL
    var managedSkeleton: URL? = nil

    var cli: URL { home.appendingPathComponent("node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js") }
    var isInstalled: Bool {
        let files = FileManager.default
        guard files.isExecutableFile(atPath: node.path), files.fileExists(atPath: cli.path) else { return false }
        guard let managedSkeleton else { return true }
        return PiComponent.installedVersion(in: home).map { PiComponent.isCompatible($0, in: managedSkeleton) } == true
            && files.fileExists(atPath: managedSkeleton.appendingPathComponent("index.ts").path)
    }

    static func resolved(environment: [String: String] = ProcessInfo.processInfo.environment,
                         managedHome: URL = PiComponent.managedHome, skeleton: URL = PiComponent.skeleton) -> PiInstall {
        let development = environment["CANDID_PI_HOME"].flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0) }
        let node = NodeRuntime.resolve(environment: environment)?.url ?? NodeRuntime.managedNode
        return PiInstall(node: node, home: development ?? managedHome, managedSkeleton: development == nil ? skeleton : nil)
    }

    /// Keep the extension next to the installed packages for module resolution. A content-addressed
    /// name lets simultaneous app versions launch their own code without changing dependencies.
    func preparedExtension() throws -> URL {
        guard let managedSkeleton else { return home.appendingPathComponent("index.ts") }
        guard isInstalled else { throw PiAgentError.notInstalled }
        let source = try Data(contentsOf: managedSkeleton.appendingPathComponent("index.ts"))
        let digest = SHA256.hash(data: source).map { String(format: "%02x", $0) }.joined()
        let installed = home.appendingPathComponent("index-\(digest).ts")
        if (try? Data(contentsOf: installed)) != source {
            try source.write(to: installed, options: .atomic)
        }
        return installed
    }

    /// The command line: RPC mode, no built-in tools, no other extensions, skills, templates, themes, context files,
    /// MCP or project trust; only our extension, our system prompt and our provider.
    func arguments(systemPrompt: URL? = nil, extensionFile: URL? = nil) -> [String] {
        [cli.path, "--mode", "rpc", "--no-session",
         "--no-builtin-tools", "--no-extensions", "-e", (extensionFile ?? home.appendingPathComponent("index.ts")).path, "--tools", "pv_*",
         "--no-mcp", "--no-skills", "--no-prompt-templates", "--no-themes", "--no-context-files", "--no-approve", "--offline",
         "--system-prompt", (systemPrompt ?? home.appendingPathComponent("system-prompt.md")).path, "--provider", "candid", "--model", "agent_chat"]
    }
}

/// Splits Pi's stdout into records on LF only (JSON strings may hold U+2028/U+2029, which are not record breaks).
struct PiLineBuffer {
    private var pending = Data()

    mutating func append(_ data: Data) -> [Data] {
        pending.append(data)
        var lines: [Data] = []
        while let i = pending.firstIndex(of: 0x0A) {
            var line = pending[pending.startIndex..<i]
            if line.last == 0x0D { line = line.dropLast() }
            if !line.isEmpty { lines.append(Data(line)) }
            pending.removeSubrange(pending.startIndex...i)
        }
        return lines
    }
}

enum PiRecord {
    /// The events one stdout record stands for (most records are bookkeeping the page does not draw).
    static func events(_ line: Data) -> [PiEvent] {
        guard let record = try? JSONSerialization.jsonObject(with: line) as? [String: Any], let type = record["type"] as? String else { return [] }
        switch type {
        case "turn_start": return [.turnStarted]
        case "message_update":
            let update = record["assistantMessageEvent"] as? [String: Any]
            if update?["type"] as? String == "text_delta", let delta = update?["delta"] as? String { return [.textDelta(delta)] }
            return []
        case "message_end":
            guard let message = record["message"] as? [String: Any], message["role"] as? String == "assistant" else { return [] }
            var events: [PiEvent] = []
            let text = (message["content"] as? [[String: Any]] ?? []).filter { $0["type"] as? String == "text" }.compactMap { $0["text"] as? String }.joined()
            if !text.isEmpty { events.append(.assistantMessage(text)) }
            if message["stopReason"] as? String == "error", let error = message["errorMessage"] as? String { events.append(.error(error)) }
            return events
        case "tool_execution_start":
            let args = (try? JSONSerialization.data(withJSONObject: record["args"] ?? [:], options: [.sortedKeys])).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
            return [.toolStarted(id: record["toolCallId"] as? String ?? "", name: record["toolName"] as? String ?? "", arguments: args)]
        case "tool_execution_end":
            let content = (record["result"] as? [String: Any])?["content"] as? [[String: Any]] ?? []
            let text = content.compactMap { $0["text"] as? String }.joined()
            return [.toolFinished(id: record["toolCallId"] as? String ?? "", name: record["toolName"] as? String ?? "", result: text, isError: record["isError"] as? Bool ?? false)]
        case "agent_settled": return [.settled(aborted: record["aborted"] as? Bool ?? false)]
        case "extension_error": return [.error(record["error"] as? String ?? L("插件出错"))]
        case "response":
            if record["success"] as? Bool == false { return [.error(record["error"] as? String ?? L("Pi 拒绝了命令"))] }
            if record["command"] as? String == "prompt", (record["data"] as? [String: Any])?["disposition"] as? String == "handled" { return [.settled(aborted: false)] }
            return []
        default: return []
        }
    }
}

/// Starts, feeds, cancels and restarts the Pi process for one run at a time.
@MainActor final class PiAgent {
    var onEvent: ((PiEvent) -> Void)?
    private(set) var run: PiRun?
    private(set) var config: PiRunConfig?
    /// A turn is running (from a prompt until Pi settles).
    private(set) var busy = false
    private(set) var restarts = 0
    /// Delay before the n-th consecutive restart (n from 0).
    var backoff: (Int) -> Double = { min(60, pow(2, Double($0))) }

    private let channel: () -> LocalChannel?
    private let fixedInstall: PiInstall?
    /// Resolved at each start, so installing or removing components takes effect without relaunching.
    private var install: PiInstall { fixedInstall ?? .resolved() }
    private let directory: URL
    private let prepare: (() async throws -> Void)?
    private var process: Process?
    private var input: FileHandle?
    private var buffer = PiLineBuffer()
    private var starting = false
    private var stopping = false
    private var launchedAt = Date.distantPast
    private var restartTask: Task<Void, Never>?
    private var memoryWatch: Task<Void, Never>?
    private var memoryDeadline: Task<Void, Never>?
    private var memoryDirectory: URL?
    private var memoryChannel: LocalChannel?
    private var memoryStarted: ContinuousClock.Instant?
    private var memoryCPUMS: Int64?
    private enum MemoryStop: String {
        case cancelled, timeout
        case missingCompletion = "missing_completion"
        case processFailed = "process_failed"
        case coreUnavailable = "core_unavailable"
    }
    private struct ExitWait {
        var process: Process
        var continuation: CheckedContinuation<Void, Never>
        var timeout: Task<Void, Never>
    }
    private var exitWait: ExitWait?

    /// `directory` holds Pi's own HOME, agent folder and working folder (never the user's `~/.pi`).
    /// `prepare` brings the core's model settings and keys up to date before a run (the App's `AIRuntime`).
    init(channel: @escaping () -> LocalChannel? = { TimelineService.shared.channel },
         install: PiInstall? = nil,
         directory: URL = PiAgent.defaultDirectory,
         prepare: (() async throws -> Void)? = { try await AIRuntime.shared.syncCore() }) {
        self.channel = channel
        self.fixedInstall = install
        self.directory = directory
        self.prepare = prepare
    }

    nonisolated static var defaultDirectory: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("Candid/pi", isDirectory: true)
    }

    var pid: Int32? { process?.isRunning == true ? process?.processIdentifier : nil }
    var memoryReady: Bool { !starting && !stopping && run == nil && install.isInstalled }

    func claimMemory(on channel: LocalChannel, userRequested: Bool = false) async throws {
        guard memoryReady else { return }
        struct Offer: Decodable { var ticket: String }
        let body = try JSONSerialization.data(withJSONObject: ["user_requested": userRequested])
        let reply = try await channel.send("POST", "/local/pi/memory/claim", body: body, timeout: 8).checked()
        if let offer = try JSONDecoder().decode(Offer?.self, from: reply) {
            try await startMemory(ticket: offer.ticket)
        }
    }

    /// Freezes a run in the core and starts Pi for it. A running run is stopped first.
    func start(_ config: PiRunConfig) async throws {
        guard !starting, !stopping else { throw PiAgentError.busy }
        starting = true
        defer { starting = false }
        if run != nil { await stop() }
        guard install.isInstalled else { throw PiAgentError.notInstalled }
        try await prepare?()
        let run = try await freeze(config)
        self.config = config
        self.run = run
        stopping = false
        restarts = 0
        try launch(run)
    }

    /// Launches a one-shot skill offered by the core. The platform only manages the process and its lifetime.
    func startMemory(ticket: String) async throws {
        guard !starting, !stopping, run == nil else { throw PiAgentError.busy }
        starting = true
        defer { starting = false }
        guard install.isInstalled else { throw PiAgentError.notInstalled }
        guard let channel = channel() else { throw PiAgentError.noCore }
        try await prepare?()
        let body = try JSONSerialization.data(withJSONObject: ["ticket": ticket])
        let launchedAt = ContinuousClock.now
        let run = try JSONDecoder().decode(PiRun.self, from: try await channel.send("POST", "/local/pi/memory/start", body: body).checked())
        self.run = run
        memoryChannel = channel
        config = nil
        stopping = false
        restarts = 0
        do {
            guard let memory = run.memory else { throw PiAgentError.notRunning }
            let isolated = directory.appendingPathComponent("memory-\(UUID().uuidString)", isDirectory: true)
            memoryDirectory = isolated
            try FileManager.default.createDirectory(at: isolated, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            let promptFile = isolated.appendingPathComponent("skill.md")
            try Data(memory.prompt.utf8).write(to: promptFile)
            memoryStarted = .now
            memoryCPUMS = nil
            try launch(run, in: isolated, systemPrompt: promptFile)
            let deadline = launchedAt.advanced(by: .milliseconds(memory.timeout_ms))
            watchMemory(run, on: channel, deadline: deadline)
            try prompt("Organize the authorized memory batch.")
        } catch {
            await stop(memoryReason: .processFailed)
            throw error
        }
    }

    /// Sends one user message. A message that starts like a Pi command (`!`, `/`) is sent as plain text.
    func prompt(_ text: String) throws {
        guard run != nil, process?.isRunning == true else { throw PiAgentError.notRunning }
        guard !busy else { throw PiAgentError.busy }
        let message = text.hasPrefix("!") || text.hasPrefix("/") ? " " + text : text
        busy = true
        let scoped = run?.context_note.map { $0 + "\n\n" + message } ?? message
        try send(["type": "prompt", "message": scoped])
    }

    /// Cancels the running turn; Pi answers with `settled(aborted: true)`.
    func cancel() {
        guard busy else { return }
        try? send(["type": "abort"])
        if !stopping, let run, run.memory != nil { stopMemory(run) }
    }

    /// Ends the run: Pi shuts down, the core forgets the token.
    func stop() async { await stop(memoryReason: .cancelled) }

    private func stop(memoryReason: MemoryStop) async {
        if stopping { return }
        stopping = true
        restartTask?.cancel(); restartTask = nil
        memoryWatch?.cancel(); memoryWatch = nil
        memoryDeadline?.cancel(); memoryDeadline = nil
        let memory = run?.memory != nil
        if let run, memory, let channel = memoryChannel {
            sampleMemoryCPU()
            _ = try? await channel.send("POST", "/local/pi/memory/stop", body: memoryBody(run, reason: memoryReason), timeout: 1)
        }
        if let process, process.isRunning {
            if memory { cancel() }
            try? input?.close()
            await waitForExit(process, grace: memory ? .milliseconds(500) : .seconds(3))
            if process.isRunning { process.terminate() }
            if memory {
                await waitForExit(process, grace: .milliseconds(300))
                if process.isRunning { kill(process.processIdentifier, SIGKILL) }
                await waitForExit(process, grace: .seconds(1))
            }
        }
        process = nil; input = nil
        if !memory, let run, let channel = channel() { _ = try? await channel.send("POST", "/local/pi/stop", body: JSONSerialization.data(withJSONObject: ["run_id": run.run_id])) }
        if let memoryDirectory { try? FileManager.default.removeItem(at: memoryDirectory) }
        memoryDirectory = nil
        memoryChannel = nil
        memoryStarted = nil
        memoryCPUMS = nil
        run = nil
        busy = false
        stopping = false
        onEvent?(.stopped)
    }

    private func waitForExit(_ process: Process, grace: Duration) async {
        guard process.isRunning else { return }
        let deadline = ContinuousClock.now + grace
        await withCheckedContinuation { continuation in
            let timeout = Task { [weak self, weak process] in
                do { try await ContinuousClock().sleep(until: deadline) } catch { return }
                if let process { self?.completeExitWait(for: process) }
            }
            exitWait = ExitWait(process: process, continuation: continuation, timeout: timeout)
        }
    }

    private func completeExitWait(for process: Process) {
        guard let wait = exitWait, wait.process === process else { return }
        exitWait = nil
        wait.timeout.cancel()
        wait.continuation.resume()
    }

    private func memoryBody(_ run: PiRun, reason: MemoryStop? = nil) throws -> Data {
        guard let memory = run.memory else { throw PiAgentError.notRunning }
        var body: [String: Any] = ["run_id": run.run_id, "attempt": memory.attempt]
        if let reason {
            body["reason"] = reason.rawValue
            if let memoryCPUMS { body["cpu_ms"] = memoryCPUMS }
            if let memoryStarted {
                let duration = (ContinuousClock.now - memoryStarted).components
                body["wall_ms"] = duration.seconds * 1000 + duration.attoseconds / 1_000_000_000_000_000
            }
        }
        return try JSONSerialization.data(withJSONObject: body)
    }

    private func stopMemory(_ expected: PiRun, reason: MemoryStop = .cancelled) {
        Task { [weak self] in
            guard let self, self.run?.run_id == expected.run_id, self.run?.memory?.attempt == expected.memory?.attempt else { return }
            await self.stop(memoryReason: reason)
        }
    }

    private func watchMemory(_ run: PiRun, on channel: LocalChannel, deadline: ContinuousClock.Instant) {
        memoryWatch = Task { [weak self] in
            struct State: Decodable { var state: String }
            for await event in channel.events() {
                guard let self, !Task.isCancelled else { return }
                guard ["hello", "data", "power", "pi_memory", "project_folders"].contains(event.type) else { continue }
                do {
                    let payload = try self.memoryBody(run)
                    let state = try JSONDecoder().decode(State.self, from: try await channel.send("POST", "/local/pi/memory/status", body: payload, timeout: 2).checked())
                    if state.state == "running" { continue }
                    self.stopMemory(run)
                } catch {
                    self.stopMemory(run, reason: .coreUnavailable)
                }
                return
            }
            if !Task.isCancelled { self?.stopMemory(run, reason: .coreUnavailable) }
        }
        memoryDeadline = Task { [weak self] in
            do { try await ContinuousClock().sleep(until: deadline); self?.stopMemory(run, reason: .timeout) } catch { }
        }
    }

    // MARK: Process

    private func freeze(_ config: PiRunConfig) async throws -> PiRun {
        guard let channel = channel() else { throw PiAgentError.noCore }
        let body = try JSONSerialization.data(withJSONObject: config.body)
        return try JSONDecoder().decode(PiRun.self, from: try await channel.send("POST", "/local/pi/start", body: body).checked())
    }

    private func launch(_ run: PiRun, in isolated: URL? = nil, systemPrompt: URL? = nil) throws {
        guard let channel = memoryChannel ?? channel() else { throw PiAgentError.noCore }
        let fm = FileManager.default
        let directory = isolated ?? self.directory
        let home = directory.appendingPathComponent("home"), agent = directory.appendingPathComponent("agent")
        let work = directory.appendingPathComponent("work")
        let tmp = isolated?.appendingPathComponent("tmp")
        for folder in [home, agent, work] + (tmp.map { [$0] } ?? []) {
            try fm.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        }
        let process = Process()
        process.executableURL = install.node
        process.arguments = try install.arguments(systemPrompt: systemPrompt, extensionFile: install.preparedExtension())
        process.currentDirectoryURL = work
        if run.memory?.background == true { process.qualityOfService = .background }
        // Nothing of the user's environment (keys, proxies, PATH tools) reaches Pi.
        process.environment = [
            "PATH": "/usr/bin:/bin", "HOME": home.path, "TMPDIR": tmp?.path ?? NSTemporaryDirectory(), "LANG": "en_US.UTF-8",
            "PI_CODING_AGENT_DIR": agent.path, "PI_OFFLINE": "1", "PI_SKIP_VERSION_CHECK": "1", "PI_TELEMETRY": "0",
            "CANDID_SOCKET": channel.socketPath, "CANDID_PI_TOKEN": run.token,
            "CANDID_PI_TOOLS": run.tools.joined(separator: ","), "CANDID_PI_MODEL": run.model.model_id,
            "CANDID_PI_MEMORY": run.memory == nil ? "0" : "1",
        ]
        let stdin = Pipe(), stdout = Pipe(), stderr = Pipe()
        process.standardInput = stdin
        process.standardOutput = stdout
        if run.memory != nil {
            process.standardError = FileHandle.nullDevice
        } else {
            process.standardError = stderr
            let log = directory.appendingPathComponent("pi.log")
            if !fm.fileExists(atPath: log.path) { fm.createFile(atPath: log.path, contents: nil, attributes: [.posixPermissions: 0o600]) }
            let logHandle = try? FileHandle(forWritingTo: log)
            _ = try? logHandle?.seekToEnd()
            stderr.fileHandleForReading.readabilityHandler = { handle in
                let data = handle.availableData
                if data.isEmpty { handle.readabilityHandler = nil; try? logHandle?.close() } else { try? logHandle?.write(contentsOf: data) }
            }
        }
        stdout.fileHandleForReading.readabilityHandler = { [weak self, weak process] handle in
            let data = handle.availableData
            if data.isEmpty { handle.readabilityHandler = nil; return }
            Task { @MainActor in
                guard let self, let process, self.process === process else { return }
                self.receive(data)
            }
        }
        process.terminationHandler = { [weak self] ended in
            let status = ended.terminationStatus
            Task { @MainActor in self?.exited(ended, status: status) }
        }
        try process.run()
        self.process = process
        input = stdin.fileHandleForWriting
        buffer = PiLineBuffer()
        launchedAt = Date()
        onEvent?(.ready(model: run.model.model_id))
    }

    private func send(_ command: [String: Any]) throws {
        guard let input else { throw PiAgentError.notRunning }
        var data = try JSONSerialization.data(withJSONObject: command)
        data.append(0x0A)
        try input.write(contentsOf: data)
    }

    private func sampleMemoryCPU() {
        guard run?.memory != nil, let pid else { return }
        var usage = rusage_info_v2()
        let status = withUnsafeMutablePointer(to: &usage) {
            proc_pid_rusage(pid, RUSAGE_INFO_V2, UnsafeMutableRawPointer($0).assumingMemoryBound(to: rusage_info_t?.self))
        }
        if status == 0 {
            var timebase = mach_timebase_info_data_t()
            guard mach_timebase_info(&timebase) == KERN_SUCCESS, timebase.denom != 0 else { return }
            let ticks = Double(usage.ri_user_time) + Double(usage.ri_system_time)
            let milliseconds = Int64(ticks * Double(timebase.numer) / Double(timebase.denom) / 1_000_000)
            memoryCPUMS = max(memoryCPUMS ?? 0, milliseconds)
        }
    }

    private func receive(_ data: Data) {
        sampleMemoryCPU()
        for line in buffer.append(data) {
            for event in PiRecord.events(line) {
                if let run, run.memory != nil {
                    switch event {
                    case let .settled(aborted): stopMemory(run, reason: aborted ? .cancelled : .missingCompletion)
                    case .error: stopMemory(run, reason: .processFailed)
                    default: break
                    }
                    continue
                }
                if case .settled = event {
                    busy = false
                    if let id = run?.run_id, let channel = channel() {
                        Task { _ = try? await channel.send("POST", "/local/pi/idle", body: JSONSerialization.data(withJSONObject: ["run_id": id])) }
                    }
                }
                onEvent?(event)
            }
        }
    }

    /// Pi went away. Unless the App stopped it, restart with backoff; the run (and its token) is reused while the core
    /// still holds it, otherwise the same configuration is frozen again.
    private func exited(_ ended: Process, status: Int32) {
        completeExitWait(for: ended)
        guard ended === process, !stopping else { return }
        process = nil; input = nil
        if busy {
            busy = false
            onEvent?(.error(L("Pi 意外退出（%@），这一轮没有完成", status)))
            onEvent?(.settled(aborted: true))
        }
        if let run, run.memory != nil { stopMemory(run, reason: .processFailed); return }
        if Date().timeIntervalSince(launchedAt) > 60 { restarts = 0 }
        let delay = backoff(restarts)
        restarts += 1
        onEvent?(.restarting(after: delay, reason: L("Pi 退出（%@）", status)))
        restartTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(delay))
            guard let self, !Task.isCancelled, !self.stopping else { return }
            await self.relaunch()
        }
    }

    private func relaunch() async {
        guard let run, let config else { return }
        do {
            var current = run
            struct State: Decodable { struct Run: Decodable { var run_id: String; var stopped: String? }; var run: Run? }
            let state: State? = try? await channel()?.get("/local/pi/run")
            if state?.run?.run_id == run.run_id, let reason = state?.run?.stopped {
                // An exhausted budget is not reset by a crash.
                onEvent?(.error(L("本次运行已停止（%@），请开始新的对话", reason)))
                await stop()
                return
            }
            if state?.run?.run_id != run.run_id {
                current = try await freeze(config)
                self.run = current
            }
            try launch(current)
        } catch {
            onEvent?(.error(L("Pi 无法重启：%@", error.localizedDescription)))
            exitedWithoutProcess()
        }
    }

    private func exitedWithoutProcess() {
        let delay = backoff(restarts)
        restarts += 1
        onEvent?(.restarting(after: delay, reason: L("重启失败")))
        restartTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(delay))
            guard let self, !Task.isCancelled, !self.stopping else { return }
            await self.relaunch()
        }
    }
}

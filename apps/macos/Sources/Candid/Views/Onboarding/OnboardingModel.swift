import AppKit
import AVFoundation
import CandidLocalization
import DesktopCore
import EventKit
import Foundation

extension Notification.Name {
    /// Shows the first-run guide again (from 关于 or the menu bar panel).
    static let candidShowOnboarding = Notification.Name("candid.onboarding.show")
}

/// One switch-level choice for what to record. Applied through the existing capture setters, never a parallel config.
enum CapturePreset: String, CaseIterable, Identifiable {
    case light, standard, full
    static let preferenceKey = "desktop.capture.preset"
    var id: String { rawValue }

    var title: String {
        switch self { case .light: L("轻量"); case .standard: L("标准"); case .full: L("全面") }
    }
    var detail: String {
        switch self {
        case .light: L("记录使用过的应用和时段。")
        case .standard: L("按你的授权和应用选择读取文字、记录窗口和截图。")
        case .full: L("在标准之外，通话时提醒录音。")
        }
    }
    var symbol: String {
        switch self { case .light: "macwindow"; case .standard: "text.viewfinder"; case .full: "waveform" }
    }
    /// Only what this level needs; the guide asks for nothing else.
    var permissions: [SystemPermission] {
        switch self {
        case .light: [.accessibility]
        case .standard: [.screen, .accessibility]
        case .full: [.screen, .accessibility, .microphone]
        }
    }
    var needsApps: Bool { self != .light }
}

/// A macOS privacy permission Candid may use, with its live state and the System Settings pane that grants it.
enum SystemPermission: String, CaseIterable, Identifiable {
    case screen, accessibility, microphone, calendar, reminders
    var id: String { rawValue }

    enum State { case granted, denied, notDetermined }

    var title: String {
        switch self {
        case .screen: L("屏幕录制"); case .accessibility: L("辅助功能"); case .microphone: L("麦克风")
        case .calendar: L("日历"); case .reminders: L("提醒事项")
        }
    }
    var detail: String {
        switch self {
        case .screen: L("截取你允许的应用窗口。")
        case .accessibility: L("识别当前窗口，读取允许的文字。")
        case .microphone: L("录下你开始的录音。")
        case .calendar: L("把会议放进时间线。")
        case .reminders: L("把待办放进时间线。")
        }
    }
    var symbol: String {
        switch self {
        case .screen: "rectangle.dashed.badge.record"; case .accessibility: "accessibility"; case .microphone: "mic"
        case .calendar: "calendar"; case .reminders: "checklist"
        }
    }
    private var pane: String {
        switch self {
        case .screen: "Privacy_ScreenCapture"; case .accessibility: "Privacy_Accessibility"; case .microphone: "Privacy_Microphone"
        case .calendar: "Privacy_Calendars"; case .reminders: "Privacy_Reminders"
        }
    }

    /// Cheap, synchronous reads of the system's own answer; safe to call every second.
    var state: State {
        switch self {
        case .screen: CGPreflightScreenCaptureAccess() ? .granted : .notDetermined
        case .accessibility: AXIsProcessTrusted() ? .granted : .notDetermined
        case .microphone:
            switch AVCaptureDevice.authorizationStatus(for: .audio) {
            case .authorized: .granted; case .notDetermined: .notDetermined; default: .denied
            }
        case .calendar, .reminders:
            switch EKEventStore.authorizationStatus(for: self == .calendar ? .event : .reminder) {
            case .fullAccess, .authorized: .granted; case .notDetermined: .notDetermined; default: .denied
            }
        }
    }

    func openSettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") { NSWorkspace.shared.open(url) }
    }

    /// Shows the system prompt where macOS still allows one, otherwise the matching System Settings pane.
    @MainActor func request(session: DesktopSession) async {
        switch self {
        case .screen: session.requestScreenPermission()
        case .accessibility: session.requestAccessibilityPermission()
        case .microphone:
            if state == .notDetermined { _ = await AVCaptureDevice.requestAccess(for: .audio) } else { openSettings() }
        case .calendar, .reminders:
            if state == .notDetermined {
                let store = EKEventStore()
                _ = try? await (self == .calendar ? store.requestFullAccessToEvents() : store.requestFullAccessToReminders())
            } else { openSettings() }
        }
    }
}

/// Draft capture choices and live permission states for the guide.
@MainActor @Observable final class OnboardingModel {
    static let doneKey = "candid.onboarding.v1.done"

    enum Step {
        case capture, ai, recording, history

        static func qa(_ value: String) -> Self? {
            switch value {
            case "capture", "0": .capture
            case "ai", "1": .ai
            case "recording": .recording
            case "history", "2", "projects": .history
            default: nil
            }
        }
    }

    var step: Step = .capture
    var preset: CapturePreset
    let firstRun: Bool
    private let initialPreset: CapturePreset
    var historySelection: Set<String>?
    private(set) var appEdits: [String: OnboardingAppScope] = [:]
    private(set) var skipped: [String] = []
    private(set) var states: [SystemPermission: SystemPermission.State] = [:]
    private(set) var servers: [LocalServer] = LocalServer.known

    init(preset: CapturePreset = .standard, firstRun: Bool = true) {
        self.preset = preset
        self.initialPreset = preset
        self.firstRun = firstRun
    }

    /// Only a first run can pause automatic organization as part of starting in recording-only mode.
    func prepareRecording(recordsOnly: Bool, existingLibrary: Bool, organization: OrganizationControl) async -> Bool {
        guard firstRun, recordsOnly, !existingLibrary else { return true }
        return await organization.setEnabled(false)
    }

    func refreshPermissions() {
        for permission in preset.permissions { states[permission] = permission.state }
    }

    func previewGrantedPermissions() {
        for permission in preset.permissions { states[permission] = .granted }
    }

    func state(_ permission: SystemPermission) -> SystemPermission.State { states[permission] ?? .notDetermined }

    func baseline(session: DesktopSession) -> OnboardingCaptureScope {
        OnboardingCaptureScope(excluded: session.excludedBundleIDs, text: session.textAllowedBundleIDs,
                               screenshots: session.allowedBundleIDs)
    }

    func captureScope(session: DesktopSession) -> OnboardingCaptureScope {
        baseline(session: session).applying(activeEdits)
    }

    func select(_ choice: OnboardingAppScope, for bundle: String, session: DesktopSession) {
        let original = baseline(session: session)
        let previous = original.selection(for: bundle, includesContent: preset.needsApps)
        let addsContent = choice == .content && !(original.text.contains(bundle) && original.screenshots.contains(bundle))
        appEdits[bundle] = previous == choice && !addsContent ? nil : choice
    }

    private var activeEdits: [String: OnboardingAppScope] {
        preset.needsApps ? appEdits : appEdits.filter { $0.value != .content }
    }

    private func canEnableDefaults(session: DesktopSession) -> Bool {
        let existing = baseline(session: session)
        return firstRun && existing.text.isEmpty && existing.screenshots.isEmpty && existing.excluded.isEmpty
    }

    /// Settings applies an explicitly chosen preset. The guide applies only its reviewed changes
    /// and may enable initially disabled features only for a fresh setup.
    func apply(session: DesktopSession, media: MediaWorkspaceStore?, fromGuide: Bool = false) async {
        skipped = []
        guard !session.isDemo, session.isReady else { return }
        refreshPermissions()
        let defaults = !fromGuide || canEnableDefaults(session: session)
        if fromGuide {
            await applyAppEdits(session: session)
        } else {
            session.updateContentOption(\.windowTitleEnabled, value: true)
        }

        let ax = state(.accessibility) == .granted
        let screen = state(.screen) == .granted
        let scope = baseline(session: session)
        let textApps = fromGuide ? scope.textCandidates : scope.text
        let screenshotApps = fromGuide ? scope.screenshotCandidates : scope.screenshots
        let text = preset.needsApps && ((fromGuide && session.textEnabled) || (defaults && ax && !textApps.isEmpty))
        let screenshots = preset.needsApps && ((fromGuide && session.screenshotsEnabled)
            || (defaults && ax && screen && !screenshotApps.isEmpty))
        if session.textEnabled != text { session.setTextEnabled(text) }
        if session.screenshotsEnabled != screenshots { session.setScreenshotsEnabled(screenshots) }
        await session.waitForCapturePreferences()
        if defaults, ax, screen, !screenshotApps.isEmpty, session.screenshotsEnabled, !session.automaticCaptureAvailable {
            session.setAutomaticCaptureEnabled(true)
            await session.waitForCapturePreferences()
        }
        if defaults || preset != initialPreset {
            media?.callRecordingReminders = preset == .full && state(.microphone) == .granted
        }
        if !ax { skipped.append(L("窗口标题需要辅助功能授权")) }
        if preset.needsApps, !screen { skipped.append(L("截图需要屏幕录制授权")) }
        if preset.needsApps, textApps.isEmpty, screenshotApps.isEmpty {
            skipped.append(L("还没有选择应用，文字和截图暂不开启"))
        }
        if preset == .full, state(.microphone) != .granted { skipped.append(L("录音需要麦克风授权")) }
    }

    private func applyAppEdits(session: DesktopSession) async {
        guard !activeEdits.isEmpty else { return }
        let old = baseline(session: session)
        let new = old.applying(activeEdits)
        // Remove stale content before un-excluding an app. A previously excluded app cannot silently regain it.
        let reduced = old.text.subtracting(new.text).union(old.screenshots.subtracting(new.screenshots))
        let enabled = Set(activeEdits.filter { $0.value == .content }.keys)
        for bundle in new.excluded.subtracting(old.excluded) { session.setExcludedApp(bundle, true) }
        setContent(reduced, allowed: false, session: session)
        for bundle in old.excluded.subtracting(new.excluded) { session.setExcludedApp(bundle, false) }
        setContent(enabled, allowed: true, session: session)
        await session.waitForCapturePreferences()
    }

    private func setContent(_ bundles: Set<String>, allowed: Bool, session: DesktopSession) {
        let ids = Array(bundles)
        for start in stride(from: 0, to: ids.count, by: 256) {
            session.setContentAllowedForApps(Set(ids[start..<min(start + 256, ids.count)]), allowed: allowed)
        }
    }

    func captureSummary(session: DesktopSession) -> String {
        let scope = captureScope(session: session)
        var details = [L("可记应用使用时段")]
        if !scope.excluded.isEmpty { details.append(L("排除 %@ 个应用", scope.excluded.count)) }
        if preset.needsApps {
            details += contentSummary(scope, session: session)
        } else if session.contentOptions.windowTitleEnabled, !scope.screenshotCandidates.isEmpty,
                  state(.accessibility) == .granted {
            details.append(L("已允许应用的窗口标题"))
        }
        if preset == .full {
            details.append(state(.microphone) == .granted ? L("通话时提醒录音") : L("通话录音需要麦克风授权"))
        }
        return details.joined(separator: L("；"))
    }

    private func contentSummary(_ scope: OnboardingCaptureScope, session: DesktopSession) -> [String] {
        let options = session.contentOptions
        let readable = options.readableTextEnabled || options.selectedTextEnabled
            ? scope.textCandidates : scope.textCandidates.intersection(options.inputValueBundleIDs ?? [])
        let textCount = readable.count
        let imageCount = scope.screenshotCandidates.count
        guard !scope.textCandidates.isEmpty || imageCount > 0 else { return [L("选应用后可添加文字与截图")] }
        guard state(.accessibility) == .granted else {
            return [L("所选应用的文字和截图还需辅助功能授权")]
        }
        let defaults = canEnableDefaults(session: session)
        var details: [String] = []
        if textCount > 0, defaults || session.textEnabled {
            details.append(L("可读 %@ 个应用的文字", textCount))
        }
        if imageCount > 0 {
            if state(.screen) != .granted { details.append(L("截图还需屏幕录制授权")) }
            else if defaults || (session.screenshotsEnabled && session.automaticCaptureAvailable) {
                details.append(L("可自动截图的应用 %@ 个", imageCount))
            } else if session.screenshotsEnabled {
                details.append(L("可手动截图的应用 %@ 个", imageCount))
            }
        }
        if details.isEmpty { details.append(L("可在记录设置中启用文字或截图")) }
        return details
    }

    // MARK: Local model servers

    struct LocalServer: Identifiable, Equatable {
        let name: String
        let url: String
        let path: String
        var models: Int?
        var found: Bool?
        var id: String { name }

        static let known = [LocalServer(name: "LM Studio", url: "http://localhost:1234/v1", path: "/models"),
                            LocalServer(name: "Ollama", url: "http://localhost:11434", path: "/api/tags")]
    }

    /// Asks the default local ports for their model lists; nothing is saved.
    func detectServers() async {
        var result: [LocalServer] = []
        for var server in LocalServer.known {
            let (found, count) = await Self.probe(server.url + server.path)
            server.found = found; server.models = count
            result.append(server)
        }
        servers = result
    }

    nonisolated static func probe(_ address: String, timeout: TimeInterval = 1.5) async -> (Bool, Int?) {
        guard let url = URL(string: address) else { return (false, nil) }
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = timeout; config.connectionProxyDictionary = [:]
        var request = URLRequest(url: url); request.timeoutInterval = timeout
        guard let (data, response) = try? await URLSession(configuration: config).data(for: request),
              response is HTTPURLResponse else { return (false, nil) }
        let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        let list = (object?["data"] ?? object?["models"]) as? [Any]
        return (true, list?.count)
    }

}

@MainActor @Observable final class ExternalAgentSetup {
    private(set) var agentResult: [AgentTarget: AgentOutcome] = [:]
    @ObservationIgnored private var setups: [AgentTarget: TimelineService.ClientSetup] = [:]

    // MARK: Claude Code and Codex

    enum AgentTarget: String, CaseIterable, Identifiable {
        case claudeCode, codex
        var id: String { rawValue }
        var name: String { self == .claudeCode ? "Claude Code" : "Codex" }
    }
    enum AgentOutcome: Equatable { case copied, written(String), failed(String) }

    /// One token per tool for this run of the guide, registered like 设置 → 外部访问 does.
    private func setup(_ target: AgentTarget) async throws -> TimelineService.ClientSetup {
        if let cached = setups[target] { return cached }
        let setup = try await TimelineService.shared.addClient(name: target.name)
        setups[target] = setup
        return setup
    }

    func copy(_ target: AgentTarget) async {
        do {
            let setup = try await setup(target)
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(target == .claudeCode ? setup.claudeCode : setup.codex, forType: .string)
            agentResult[target] = .copied
        } catch { agentResult[target] = .failed(error.localizedDescription) }
    }

    func write(_ target: AgentTarget) async {
        do {
            let setup = try await setup(target)
            switch target {
            case .claudeCode:
                // Replace an earlier entry of ours, then add; a login shell finds `claude` wherever it was installed.
                let script = "claude mcp remove candid --scope user >/dev/null 2>&1; " + setup.claudeCode
                let (status, output) = await Self.run(script)
                agentResult[target] = status == 0 ? .written(L("已加入 Claude Code（用户级）"))
                    : .failed(output.contains("not found") ? L("没有找到 claude 命令，请复制命令后在终端运行。") : output)
            case .codex:
                let path = try Self.writeCodexConfig(setup.codex)
                agentResult[target] = .written(L("已写入 %@", path))
            }
        } catch { agentResult[target] = .failed(error.localizedDescription) }
    }

    nonisolated static func run(_ script: String) async -> (Int32, String) {
        await Task.detached {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/bin/zsh")
            process.arguments = ["-lc", script]
            let pipe = Pipe()
            process.standardOutput = pipe; process.standardError = pipe
            do { try process.run() } catch { return (-1, error.localizedDescription) }
            let data = pipe.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            let text = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return (process.terminationStatus, String(text.suffix(300)))
        }.value
    }

    /// Puts the `[mcp_servers.candid]` table into `~/.codex/config.toml`, replacing an earlier one and keeping a
    /// `.bak` copy of the previous file.
    nonisolated static func writeCodexConfig(_ snippet: String, home: URL = FileManager.default.homeDirectoryForCurrentUser) throws -> String {
        let directory = home.appendingPathComponent(".codex", isDirectory: true)
        let file = directory.appendingPathComponent("config.toml")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let existing = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
        if !existing.isEmpty { try existing.write(to: file.appendingPathExtension("bak"), atomically: true, encoding: .utf8) }
        try mergeCodexConfig(existing, snippet).write(to: file, atomically: true, encoding: .utf8)
        return "~/.codex/config.toml"
    }

    nonisolated static func mergeCodexConfig(_ existing: String, _ snippet: String) -> String {
        var kept: [Substring] = []
        var skipping = false
        for line in existing.split(separator: "\n", omittingEmptySubsequences: false) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("[") {
                skipping = trimmed == "[mcp_servers.candid]" || trimmed.hasPrefix("[mcp_servers.candid.")
            }
            if !skipping { kept.append(line) }
        }
        var text = kept.joined(separator: "\n").trimmingCharacters(in: .newlines)
        if !text.isEmpty { text += "\n\n" }
        return text + snippet + "\n"
    }
}

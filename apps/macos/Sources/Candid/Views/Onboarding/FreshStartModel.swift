import AppKit
import CandidClient
import CandidLocalization
import Foundation
import Observation

extension Notification.Name {
    /// Offers to start again from the last few days (About me, the menu, QA).
    static let candidShowFreshStart = Notification.Name("candid.freshStart.show")
}

/// The fresh start and the first processing run (docs/specs/fresh-start.md#first-run, docs/data-migration.md#fresh-start).
/// The core decides everything; this model asks it, shows what it says, and runs `candid fresh-start` with the core
/// stopped, the same way 设置 → 数据 runs restore and move.
@MainActor @Observable final class FreshStartModel {
    static let shared = FreshStartModel()
    /// Set once the offer was shown or answered, so it is not offered on every launch.
    static let offeredKey = "freshStart.offered"
    static let dayChoices = [1, 3, 7]

    private(set) var status: FreshStartStatus?
    private(set) var plan: FreshStartPlan?
    var days = 3
    private(set) var archiving = false
    private(set) var step: String?
    var error: String?
    private(set) var sending = false
    @ObservationIgnored private var outcome: [String: Any]?

    private var channel: LocalChannel? { TimelineService.shared.channel }

    func refresh() async {
        guard let channel else { return }
        if let value: FreshStartStatus = try? await channel.post("/local/fresh_start", body: ["action": "status"]) { status = value }
    }

    func loadPlan() async {
        guard let channel else { return }
        let body: [String: JSONValue] = ["action": .string("plan"), "days": .int(days)]
        plan = try? await channel.post("/local/fresh_start", body: body, timeout: 60)
    }

    /// Starts the first processing run on this library (the last `days` days when it was not made by a fresh start).
    @discardableResult func startRun() async -> Bool {
        await command(["action": .string("start"), "days": .int(days)])
    }

    func pause() async { await command(["action": .string("pause")]) }
    func resume() async { await command(["action": .string("resume")]) }

    @discardableResult private func command(_ body: [String: JSONValue]) async -> Bool {
        guard let channel, !sending else { return false }
        sending = true
        defer { sending = false }
        do {
            status = try await channel.post("/local/fresh_start", body: body, timeout: 60)
            error = nil
            return true
        } catch {
            self.error = Self.message(for: error)
            return false
        }
    }

    /// Archives the library and starts a new one with the last `days` days, then starts organizing them. Capture
    /// pauses and the core stops while the helper runs; both come back afterwards without relaunching the App.
    func archiveAndStart(session: DesktopSession) async -> Bool {
        guard !archiving, !session.isDemo else { return false }
        archiving = true
        error = nil
        step = L("正在准备…")
        defer { archiving = false; step = nil }
        let wasRecording = session.isRecording
        if wasRecording { session.pauseRecording() }
        let support = URL(fileURLWithPath: TimelineService.shared.rootPath).deletingLastPathComponent()
        TimelineService.shared.stop()
        let arguments = ["fresh-start", "--days", String(days), "--process", "--support", support.path, "--json"]
        outcome = nil
        await DataMigrationModel.execute(TimelineService.corePath, arguments) { text in
            guard let line = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] else { return }
            if line["ok"] != nil { self.outcome = line; return }
            switch line["phase"] as? String {
            case "prepare": self.step = L("正在检查资料库…")
            case "archive": self.step = L("正在归档原资料库…")
            case "import": self.step = L("正在带上最近 %@ 天…", self.days)
            case "process": self.step = L("正在开始整理…")
            default: break
            }
        }
        TimelineService.shared.startAgain()
        if wasRecording { session.startRecording() }
        UserDefaults.standard.set(true, forKey: Self.offeredKey)
        guard outcome?["ok"] as? Bool == true else {
            error = outcome?["error"] as? String ?? L("没有完成，资料库保持原样。")
            return false
        }
        return true
    }

    // MARK: Words

    static func duration(minutes: Int) -> String {
        if minutes < 1 { return L("不到 1 分钟") }
        if minutes < 90 { return L("%@ 分钟", minutes) }
        let hours = (Double(minutes) / 60).rounded()
        return L("%@ 小时", Int(hours))
    }

    /// What the run is doing now, in the user's terms.
    static func stageTitle(_ id: String) -> String {
        switch id {
        case "screen": L("在看截图里的内容")
        case "blocks": L("在理清每段时间做了什么")
        case "items": L("在找事项和相关的人")
        case "memory": L("在写下对你的认识")
        default: L("在整理")
        }
    }

    static func waitingText(_ reason: String) -> String {
        switch reason {
        case "waiting_model_offline", "offline": L("模型暂时连不上，恢复后自动继续")
        case "waiting_authorization": L("模型需要重新授权，去设置里看看")
        case "waiting_model", "waiting_destination": L("还没有可用的模型")
        case "waiting_budget", "waiting_global_budget": L("今天的花费上限到了，明天继续")
        case "waiting_model_rate_limit": L("模型服务限流，稍后继续")
        default: L("稍等，马上继续")
        }
    }

    private static func message(for error: Error) -> String {
        if case CoreError.service(_, let code, _) = error, code == "waiting_model" { return L("先接上模型，才能开始整理") }
        return L("没有成功，请重试")
    }
}

/// Minimal JSON values for request bodies.
enum JSONValue: Encodable {
    case string(String), int(Int)
    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .string(let s): try c.encode(s)
        case .int(let n): try c.encode(n)
        }
    }
}

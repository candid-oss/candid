import AppKit
import CandidClient
import CandidLocalization
import Observation
import SwiftUI

/// What the menu bar icon, its panel and the floating ball say about "right now", in one place so the three never
/// disagree: the capture state, the one problem to fix, and the core's glance (how far organizing has got, the next
/// thing, the latest block). The glance is read when a panel opens and again when the core's data changes while one
/// is open; nothing polls. See docs/specs/design-system.md#floating-ball and docs/specs/design-system.md#menu-bar-panel.
@MainActor @Observable final class SurfaceStatus {
    static let shared = SurfaceStatus()

    enum Capture: String, Equatable { case recording, audio, paused, problem }

    /// Something stopped working, said the way a person would, with the one action that fixes it.
    struct Problem: Equatable, Identifiable {
        let id: String
        /// 「截图停了」
        let title: String
        /// 「需要屏幕录制授权」
        let detail: String
        /// The ball's single line: 「截图停了：需要授权」.
        let short: String
        var available: String?
        var actionTitle: String?
        var fix: HealthMonitor.Item.Fix?
    }

    /// QA only (`menu …` / `ball …` under `--qa-snapshot-dir`): renders a state without changing real capture.
    struct Preview: Equatable {
        var capture: Capture?
        var clock: String?
        var resumeAt: Date?
    }

    private(set) var glance: ContextStatusGlance?
    var preview: Preview?

    /// QA: `recording`, `audio`, `paused`, `problem` or `clear` (mock launches and `--qa-snapshot-dir` only).
    func applyPreview(_ name: String) {
        guard FloatingAssistant.canPreview else { return }
        switch name {
        case "recording": preview = .init(capture: .recording)
        case "audio": preview = .init(capture: .audio, clock: "47:12")
        case "paused": preview = .init(capture: .paused, resumeAt: Calendar.current.date(bySettingHour: 16, minute: 30, second: 0, of: Date()))
        case "problem": preview = .init(capture: .problem)
        case "toggle-details": MenuBarPanel.toggleActivityDetails()
        default: preview = nil
        }
    }
    @ObservationIgnored private weak var session: DesktopSession?
    @ObservationIgnored private weak var media: MediaWorkspaceStore?
    @ObservationIgnored private var watching = false
    /// Open panels that want the glance kept fresh (the menu bar panel, the ball's panel).
    @ObservationIgnored private var viewers: Set<String> = []

    func attach(session: DesktopSession, media: MediaWorkspaceStore) {
        self.session = session; self.media = media
    }

    // MARK: Capture

    var isDemo: Bool { session?.isDemo ?? true }
    var screenRecording: Bool { preview?.capture.map { $0 == .recording || $0 == .audio } ?? (session?.isRecording ?? false) }
    var audioRecording: Bool { preview?.capture.map { $0 == .audio } ?? (media?.isRecording ?? false) }
    var audioClock: String? { preview?.capture == .audio ? (preview?.clock ?? "47:12") : media?.recordingClock }
    var resumeAt: Date? { preview?.capture == .paused ? preview?.resumeAt : RecordingControl.shared.resumeAt }

    var problem: Problem? {
        if let capture = preview?.capture { return capture == .problem ? Self.sampleProblem : nil }
        return problems.first
    }

    var capture: Capture {
        if audioRecording { return .audio }
        if problem != nil { return .problem }
        return screenRecording ? .recording : .paused
    }

    /// Recording audio wins (it carries a time); then a problem; then paused or recording.
    var mark: CandidMark.State {
        switch capture {
        case .audio: .recordingAudio
        case .problem: .attention
        case .recording: .recording
        case .paused: .paused
        }
    }

    /// Every problem worth a line, most important first. Drafts waiting to be saved are not problems.
    var problems: [Problem] {
        guard let session, let media else { return [] }
        var out: [Problem] = []
        if let failure = TimelineService.shared.coreFailure {
            let canOpen = failure.attempts > 1 || failure.retryAt == nil
            out.append(Problem(id: "core", title: CoreInterruptionView.title,
                               detail: CoreInterruptionView.nextStep(failure), short: CoreInterruptionView.title,
                               available: CoreInterruptionView.available,
                               actionTitle: canOpen ? L("查看原因") : nil,
                               fix: canOpen ? .settings(CoreInterruptionView.diagnosticsRoute) : nil))
        }
        for item in HealthMonitor.shared.problems where item.id != "core" { out.append(Self.problem(item)) }
        if let error = session.error { out.append(Problem(id: "error", title: L("记录出错"), detail: error, short: L("记录出错"))) }
        if let error = media.error { out.append(Problem(id: "media-error", title: L("录音出错"), detail: error, short: L("录音出错"))) }
        let known = Set(out.map(\.id))
        if !session.isDemo, session.screenshotsEnabled, !session.screenPermission, !known.contains("screen") {
            out.append(Self.problem(id: "screen"))
        }
        if !session.isDemo, session.textEnabled, !session.accessibilityPermission, !known.contains("ax") {
            out.append(Self.problem(id: "ax"))
        }
        return out
    }

    static let sampleProblem = problem(id: "screen")

    private static func problem(id: String) -> Problem {
        switch id {
        case "ax": Problem(id: id, title: L("读不到文字"), detail: L("需要辅助功能授权"), short: L("读不到文字：需要授权"),
                           available: L("仍可记录使用应用的时间，也可以录音。"),
                           actionTitle: L("去授权"), fix: .grant(.accessibility))
        default: Problem(id: "screen", title: L("截图停了"), detail: L("需要屏幕录制授权"), short: L("截图停了：需要授权"),
                         available: L("应用活动和录音仍可记录。"),
                         actionTitle: L("去授权"), fix: .grant(.screen))
        }
    }

    private static func problem(_ item: HealthMonitor.Item) -> Problem {
        switch item.id {
        case "screen", "ax": problem(id: item.id)
        case "storage": Problem(id: item.id, title: L("截图存储快满了"), detail: item.detail, short: L("截图存储快满了"),
                                available: L("应用活动和录音仍可记录。"),
                                actionTitle: item.fixTitle, fix: item.fix)
        case "models": Problem(id: item.id, title: L("模型连不上"), detail: item.detail, short: L("模型连不上"),
                               available: L("仍可记录和回看已有资料。"),
                               actionTitle: item.fixTitle, fix: item.fix)
        default: Problem(id: item.id, title: item.title, detail: item.detail, short: item.title, actionTitle: item.fixTitle, fix: item.fix)
        }
    }

    func fix(_ problem: Problem) {
        if problem.id == "core" { CoreInterruptionView.showDiagnostics(); return }
        guard let fix = problem.fix else { return }
        HealthMonitor.shared.perform(fix)
    }

    // MARK: The status line

    /// 「记录中」「录音中 47:12」「已暂停」「截图停了」.
    var title: String {
        if isDemo && preview == nil { return L("合成样例") }
        switch capture {
        case .audio: return L("录音中 %@", audioClock ?? "")
        case .problem: return problem?.title ?? L("需要处理")
        case .recording: return L("记录中")
        case .paused: return L("已暂停")
        }
    }

    /// 「整理到 15:20」「屏幕也在记录」「16:30 自动继续」「需要屏幕录制授权」, or nothing.
    var detail: String? {
        if isDemo && preview == nil { return nil }
        switch capture {
        case .audio: return screenRecording ? L("屏幕也在记录") : L("屏幕记录已暂停")
        case .problem: return problem?.detail
        case .recording: return glance?.organizedUntil.map { L("整理到 %@", Self.clock($0)) }
        case .paused: return resumeAt.map { L("%@ 自动继续", $0.clockText) }
        }
    }

    // MARK: The glance

    /// A panel opened: read the glance now and keep it fresh while any panel stays open.
    func opened(_ viewer: String) {
        viewers.insert(viewer)
        watch()
        Task { await refresh() }
    }

    func closed(_ viewer: String) { viewers.remove(viewer) }

    func refresh() async {
        if isDemo { glance = Self.sample(now: Date()); return }
        guard let channel = TimelineService.shared.channel?.context else { return }
        if let read = try? await channel.read(.glance), read != glance { glance = read }
    }

    private func watch() {
        guard !watching else { return }
        watching = true
        withObservationTracking { _ = TimelineService.shared.dataVersion } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.watching = false
                guard !self.viewers.isEmpty else { return }
                self.watch()
                await self.refresh()
            }
        }
    }

    /// The mockup's synthetic afternoon, for mock launches and the mockup comparison shots.
    static func sample(now: Date) -> ContextStatusGlance {
        let ms = { (d: Date) in Int64(d.timeIntervalSince1970 * 1000) }
        return ContextStatusGlance(
            organizedUntil: ms(now.addingTimeInterval(-12 * 60)),
            next: .init(kind: "meeting", title: L("设计评审"), start: ms(now.addingTimeInterval(28 * 60)), people: [L("林舟"), L("周夏")]),
            latest: .init(start: ms(now.addingTimeInterval(-52 * 60)), end: ms(now.addingTimeInterval(-12 * 60)), title: L("改定价页文案"),
                          main: L("对比三档价格后把专业版改成 68 元，给周夏发了第二版定价表草稿。"),
                          apps: [.init(name: "Figma", bundle: "com.figma.Desktop"), .init(name: "Chrome", bundle: "com.google.Chrome"),
                                 .init(name: L("微信"), bundle: "com.tencent.xinWeChat")]))
    }

    static func clock(_ ms: Int64) -> String { Date(timeIntervalSince1970: TimeInterval(ms) / 1000).clockText }

    /// 「28 分钟后」「已开始」「2 小时」 for the next row.
    static func relative(_ next: ContextStatusGlance.Next, now: Date) -> String {
        if next.kind == "meeting", let start = next.start {
            let minutes = Int((Double(start) / 1000 - now.timeIntervalSince1970) / 60)
            return minutes <= 0 ? L("已开始") : L("%@ 分钟后", String(minutes))
        }
        guard let since = next.since else { return "" }
        let minutes = max(0, Int((now.timeIntervalSince1970 - Double(since) / 1000) / 60))
        if minutes < 60 { return L("%@ 分钟", String(max(1, minutes))) }
        if minutes < 24 * 60 { return L("%@ 小时", String(minutes / 60)) }
        return L("%@ 天", String(minutes / 60 / 24))
    }
}

// MARK: Shared pieces

/// The next thing as one line: 「16:00 设计评审 · 林舟、周夏 … 28 分钟后 ›」 or 「周夏 等你回复：定价表第二版 … 2 小时 ›」.
struct GlanceNextRow: View {
    let next: ContextStatusGlance.Next
    var showsPeople = true
    let open: () -> Void
    @ViewState private var hovering = false

    var body: some View {
        Button(action: open) {
            HStack(spacing: Space.xs) {
                Image(systemName: next.kind == "meeting" ? "calendar" : "arrowshape.turn.up.left")
                    .typography(.secondary).foregroundStyle(.secondary).frame(width: 16)
                text.lineLimit(1).truncationMode(.tail)
                Spacer(minLength: Space.xxs)
                // Worked out when the panel draws (it opens, or the core's data changes); no timer keeps it ticking.
                Text(SurfaceStatus.relative(next, now: Date())).typography(.secondary, digits: true).foregroundStyle(.secondary)
                Image(systemName: "chevron.right").typography(.caption).foregroundStyle(.tertiary)
            }
            .padding(.horizontal, Space.xxs + 2).frame(minHeight: 28)
            .background(RoundedRectangle(cornerRadius: Radius.small, style: .continuous).fill(hovering ? Surface.hover.color : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.horizontal, -(Space.xxs + 2))
        .onHover { hovering = $0 }
        .accessibilityLabel(accessibilityText)
    }

    private var text: Text {
        if next.kind == "meeting" {
            let head = Text([next.start.map(SurfaceStatus.clock), next.title].compactMap { $0 }.joined(separator: " ")).typography(.secondary, .semibold)
            let people = (next.people ?? []).joined(separator: L("、"))
            return showsPeople && !people.isEmpty ? head + Text(" · " + people).typography(.secondary) : head
        }
        return Text(next.who ?? "").typography(.secondary, .semibold) + Text(" " + L("等你回复：%@", next.title ?? "")).typography(.secondary)
    }

    private var accessibilityText: String {
        next.kind == "meeting" ? L("接下来：%@", next.title ?? "") : L("%@ 等你回复：%@", next.who ?? "", next.title ?? "")
    }
}

/// An app's icon by bundle id, or its first letter on a quiet tile when the app is not installed here.
struct AppIconView: View {
    let name: String
    let bundle: String?
    var size: CGFloat = 14

    var body: some View {
        if let icon {
            Image(nsImage: icon).resizable().interpolation(.high).frame(width: size, height: size)
        } else {
            Text(String(name.prefix(1))).typography(.caption, .semibold)
                .frame(width: size, height: size)
                .background(RoundedRectangle(cornerRadius: Radius.small / 2, style: .continuous).fill(Surface.selected.color))
        }
    }

    private var icon: NSImage? {
        guard let bundle, let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundle) else { return nil }
        return NSWorkspace.shared.icon(forFile: url.path)
    }
}

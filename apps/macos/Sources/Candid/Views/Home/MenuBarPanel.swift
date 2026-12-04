import CandidClient
import CandidLocalization
import SwiftUI

/// The menu bar panel (owner's pick A, docs/specs/design-system.md#menu-bar-panel): one status line, four actions (record, screenshot,
/// note, pause), the one next thing, the latest block's name and main line, and 打开 Candid. The status line and the
/// two rows come from `SurfaceStatus` (the core's glance); nothing here reads raw records.
struct MenuBarPanel: View {
    let session: DesktopSession
    let media: MediaWorkspaceStore
    var close: () -> Void = {}
    var openApp: () -> Void = {}
    @AppStorage(Self.activityDetailsKey) private var detailsCollapsed = false
    private var status: SurfaceStatus { .shared }
    static let width: CGFloat = 300
    private static let activityDetailsKey = "desktop.menu.activityDetailsCollapsed"

    static func toggleActivityDetails() {
        let defaults = UserDefaults.standard
        defaults.set(!defaults.bool(forKey: activityDetailsKey), forKey: activityDetailsKey)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s - 2) {
            statusRow
            actions
            if !detailsCollapsed, let next = status.glance?.next {
                HairlineDivider()
                GlanceNextRow(next: next) {
                    TodayNavigation.shared.next = .init(item: next)
                    openApp()
                }
            }
            if !detailsCollapsed, let latest = status.glance?.latest {
                HairlineDivider()
                latestBlock(latest)
            }
            HairlineDivider()
            activityDetailsControl
            openRow
        }
        .padding(Space.s)
        .frame(width: Self.width, alignment: .leading)
        .accessibilityIdentifier("candid.menu-bar")
    }

    // MARK: Status

    @ViewBuilder private var statusRow: some View {
        if status.capture == .problem, let problem = status.problem {
            if problem.id == "core" {
                CoreInterruptionView(openApp: openApp)
            } else {
                FunctionProblemView(title: problem.title, available: problem.available ?? problem.detail,
                                    next: problem.available == nil ? nil : problem.detail,
                                    actionTitle: problem.actionTitle) {
                    if case .settings = problem.fix { openApp() }
                    status.fix(problem)
                }
            }
        } else {
            HStack(spacing: Space.xs - 1) {
                Circle().fill(status.capture == .audio ? Color(nsColor: CandidMark.coral) : Color.secondary.opacity(0.6))
                    .frame(width: 7, height: 7).accessibilityHidden(true)
                Text(status.title).typography(.body, .semibold)
                if let detail = status.detail {
                    Text("· " + detail).typography(.body, digits: true).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer(minLength: 0)
            }
            .frame(minHeight: 22)
            .accessibilityElement(children: .combine)
        }
    }

    // MARK: Four actions

    private var actions: some View {
        let audio = status.audioRecording
        let paused = !status.screenRecording
        return HStack(spacing: Space.xxs + 2) {
            SurfaceTile(symbol: audio ? "stop.fill" : "record.circle", title: audio ? L("停止") : L("录音"),
                        help: L("录音（⌥⌘R）"), tone: audio ? .recording : .plain) { toggleAudio() }
                .disabled(status.isDemo || media.recordingFinishing || (!media.isRecording && !media.canCapture))
            SurfaceTile(symbol: "viewfinder", title: L("截图"), help: L("框选截图（⌥⌘S）")) {
                close()
                Task { await media.captureRegion() }
            }
            .disabled(status.isDemo || !media.canCapture)
            SurfaceTile(symbol: "square.and.pencil", title: L("记一笔"), help: L("记一笔（⌥⌘N）")) {
                close()
                FloatingControl.shared.openNote(session: session, media: media)
            }
            .disabled(status.isDemo)
            SurfaceTile(symbol: paused ? "play.fill" : "pause", title: paused ? L("继续") : L("暂停"),
                        help: paused ? L("继续记录") : L("暂停记录（右键选时长）"), tone: paused ? .active : .plain) {
                Task { if paused { _ = await RecordingControl.shared.start() } else { _ = await RecordingControl.shared.pause() } }
            }
            .contextMenu {
                if !paused {
                    Button(L("暂停 30 分钟")) { Task { _ = await RecordingControl.shared.pause(minutes: 30) } }
                    Button(L("暂停 1 小时")) { Task { _ = await RecordingControl.shared.pause(minutes: 60) } }
                    Button(L("暂停到明天早上")) { Task { _ = await RecordingControl.shared.pause(minutes: Self.minutesUntilMorning()) } }
                }
            }
            .disabled(status.isDemo)
        }
    }

    private func toggleAudio() {
        Task {
            if media.isRecording { await media.stopRecording() } else { await media.startRecording() }
        }
    }

    /// Minutes until 8:00 tomorrow.
    static func minutesUntilMorning(now: Date = Date(), calendar: Calendar = .current) -> Int {
        let tomorrow = calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: now)) ?? now
        let morning = calendar.date(bySettingHour: 8, minute: 0, second: 0, of: tomorrow) ?? tomorrow
        return max(1, Int(morning.timeIntervalSince(now) / 60))
    }

    // MARK: Latest block

    private func latestBlock(_ latest: ContextStatusGlance.Latest) -> some View {
        Button(action: openApp) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: Space.xxs + 2) {
                    Text(L("最近一段 · %@–%@", SurfaceStatus.clock(latest.start), SurfaceStatus.clock(latest.end)))
                        .typography(.caption, digits: true).foregroundStyle(.secondary)
                    Spacer(minLength: 0)
                    HStack(spacing: 3) {
                        ForEach(latest.apps, id: \.name) { AppIconView(name: $0.name, bundle: $0.bundle, size: 14) }
                    }
                }
                if let title = latest.title { Text(title).typography(.headline).lineLimit(1) }
                if let main = latest.main {
                    Text(main).typography(.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private var openRow: some View {
        Button(action: openApp) {
            HStack(spacing: Space.xs) {
                Image(systemName: "macwindow").typography(.secondary).foregroundStyle(.secondary).frame(width: 16)
                Text(L("打开 Candid")).typography(.secondary)
                Spacer()
                Text("⌘O").typography(.caption, digits: true).foregroundStyle(.tertiary)
            }
            .frame(minHeight: 28).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .keyboardShortcut("o", modifiers: .command)
    }

    private var activityDetailsControl: some View {
        let title = detailsCollapsed ? L("显示活动详情") : L("收起活动详情")
        return Button(action: Self.toggleActivityDetails) {
            HStack(spacing: Space.xs) {
                Image(systemName: detailsCollapsed ? "eye" : "eye.slash")
                    .typography(.secondary).foregroundStyle(.secondary).frame(width: 16)
                    .accessibilityHidden(true)
                Text(title).typography(.secondary)
                Spacer(minLength: 0)
            }
            .frame(minHeight: 28).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("candid.menu.activity-details")
    }
}

/// A square action key with an icon over a short label, shared by the menu bar panel and the floating ball's panel.
struct SurfaceTile: View {
    enum Tone { case plain, recording, active }
    let symbol: String
    let title: String
    let help: String
    var tone: Tone = .plain
    var height: CGFloat = 52
    let action: () -> Void
    @ViewState private var hovering = false
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        Button(action: action) {
            VStack(spacing: Space.xxs) {
                Image(systemName: symbol).typography(.section, .regular)
                Text(title).typography(.caption, digits: true).lineLimit(1).minimumScaleFactor(0.75)
            }
            .foregroundStyle(foreground)
            .frame(maxWidth: .infinity).frame(height: height)
            .background(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous).fill(fill))
            .contentShape(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous))
            .opacity(enabled ? 1 : 0.45)
        }
        .buttonStyle(.plain)
        .help(help)
        .onHover { hovering = $0 }
        .accessibilityLabel(title)
    }

    private var foreground: Color {
        switch tone {
        case .plain: .primary
        case .recording: Palette.recording
        case .active: Palette.onAccent
        }
    }

    private var fill: Color {
        switch tone {
        case .plain: hovering && enabled ? Surface.hover.color : Surface.fill.color
        case .recording: Palette.recording.opacity(hovering ? 0.16 : 0.11)
        case .active: Palette.accent.opacity(hovering ? 0.85 : 1)
        }
    }
}

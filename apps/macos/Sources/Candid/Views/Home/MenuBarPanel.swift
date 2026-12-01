import CandidLocalization
import SwiftUI

/// Attention states used by the status item and floating ball.
struct StatusAlert {
    let id: String
    let text: String
}

@MainActor enum StatusAlerts {
    static func current(session: DesktopSession, media: MediaWorkspaceStore) -> [StatusAlert] {
        var alerts: [StatusAlert] = []
        if let error = session.error { alerts.append(.init(id: "error", text: error)) }
        if let error = media.error { alerts.append(.init(id: "media-error", text: error)) }
        if let draft = media.draft {
            alerts.append(.init(id: "draft", text: draft.kind == "audio" ? L("录音已就绪，等你保存") : L("截图已就绪，等你保存")))
        }
        if !session.isDemo, let text = session.storageBudget.message { alerts.append(.init(id: "storage", text: text)) }
        if !session.isDemo, session.screenshotsEnabled, !session.screenPermission {
            alerts.append(.init(id: "screen", text: L("窗口截图需要屏幕录制授权")))
        }
        if !session.isDemo, session.textEnabled, !session.accessibilityPermission {
            alerts.append(.init(id: "ax", text: L("读取文字需要辅助功能授权")))
        }
        return alerts
    }
}

/// Transient menu-bar popover for checking and changing recording state.
struct MenuBarPanel: View {
    @Bindable var session: DesktopSession
    let media: MediaWorkspaceStore
    var openApp: () -> Void = {}

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            HStack(spacing: Space.xs) {
                Circle().fill(session.isRecording || media.isRecording ? Color.red : Color.secondary)
                    .frame(width: 6, height: 6).accessibilityHidden(true)
                Text(statusLine).typography(.body, .semibold)
                Spacer(minLength: Space.xs)
                if let clock = media.recordingClock {
                    Text(clock).typography(.secondary, digits: true).foregroundStyle(.secondary)
                }
            }
            HairlineDivider()
            HStack {
                SecondaryButton(title: session.isRecording ? L("暂停记录") : L("开始记录")) {
                    if session.isRecording { session.pauseRecording() } else { session.startRecording() }
                }
                .disabled(session.isDemo)
                Spacer(minLength: Space.xs)
                PrimaryButton(title: L("打开 Candid"), action: openApp)
            }
        }
        .padding(Space.m)
        .frame(width: 294)
        .accessibilityIdentifier("candid.menu-bar")
    }

    private var statusLine: String {
        if session.isDemo { return L("合成样例") }
        let capture = session.isRecording ? L("正在记录") : L("已暂停")
        if media.isRecording { return L("%@，正在录音", capture) }
        if !session.isRecording, let resume = RecordingControl.shared.resumeAt {
            return capture + " · " + L("%@ 自动继续", resume.clockText)
        }
        return capture
    }
}

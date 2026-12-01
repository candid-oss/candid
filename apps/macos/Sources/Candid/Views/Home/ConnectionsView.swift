import AppKit
import CandidLocalization
import ConsoleCore
import SwiftUI
import TimelineConnectors

/// Kept as an entry alias until the main-window navigation removes the old Connections item.
struct ConnectionsView: View {
    let session: DesktopSession
    let media: MediaWorkspaceStore
    let deviceStore: ConsoleStore?
    let open: (HomePage) -> Void

    var body: some View {
        SettingsHomeView(session: session, deviceSettings: deviceStore.map { AnyView(ConsoleConnectionSettings(store: $0)) },
                         media: media, initialRoute: "capture")
    }
}

struct RecordSettingsPage: View {
    @Bindable var session: DesktopSession
    var media: MediaWorkspaceStore?
    let route: String
    @AppStorage(CapturePreset.preferenceKey) private var preset: CapturePreset = .standard
    @AppStorage(CalendarTimelineSync.consentKey) private var calendarSync = false
    @AppStorage(FloatingPreferences.ballKey) private var floating = false
    @ViewState private var expanded: String?
    @ViewState private var agents = AgentConnectionsModel()
    @ViewState private var connectors: ConnectorsModel?
    @ViewState private var permissionStates: [SystemPermission: SystemPermission.State] = [:]
    @ViewState private var presetWarnings: [String] = []
    @ViewState private var applyingPreset = false

    var body: some View {
        SettingsPage(title: L("记录")) {
            SettingsGroup(title: L("电脑采集")) {
                SettingRow(title: L("状态")) {
                    StatusDot(state: session.isRecording ? .on : .off, text: session.statusText)
                    if session.isRecording {
                        QuietButton(title: L("暂停"), action: session.pauseRecording)
                    } else {
                        PrimaryButton(title: L("开始记录"), action: session.startRecording)
                    }
                }
                .disabled(session.isDemo)
                HairlineDivider()
                SettingRow(title: L("记录档位"), detail: preset.detail) {
                    CapsuleChoice(options: CapturePreset.allCases.map { ($0, $0.title) }, selection: Binding(
                        get: { preset }, set: { level in
                            guard !applyingPreset else { return }
                            applyingPreset = true
                            Task {
                                let model = OnboardingModel(preset: level)
                                await model.apply(session: session, media: media)
                                preset = level
                                presetWarnings = model.skipped
                                applyingPreset = false
                            }
                        }
                    ))
                }
                .disabled(session.isDemo || !session.isReady || applyingPreset)
                ForEach(presetWarnings, id: \.self) { InlineMessage(kind: .warning, text: $0) }
            }
            SettingsGroup(title: L("来源")) {
                source("screen", L("这台 Mac 的屏幕"),
                       status: session.screenshotsEnabled ? L("截图已开启") : L("截图已关闭"),
                       toggle: Binding(get: { session.screenshotsEnabled }, set: session.setScreenshotsEnabled)) {
                    permission(.screen)
                    HairlineDivider()
                    permission(.accessibility)
                }
                HairlineDivider()
                source("audio", L("录音"), status: permissionStatus(.microphone)) {
                    permission(.microphone)
                    if let media {
                        HairlineDivider()
                        SwitchRow(title: L("通话时提醒录音"), isOn: Binding(
                            get: { media.callRecordingReminders }, set: { media.callRecordingReminders = $0 }
                        ))
                        .disabled(session.isDemo)
                    }
                }
                HairlineDivider()
                source("agents", L("AI 会话"), status: agents.rows.contains(where: { $0.consent.activity }) ? L("已纳入活动") : L("未纳入活动")) {
                    ForEach(agents.rows) { row in
                        FoldRow(title: row.description.displayName, detail: AgentConnectionsModel.statusText(row).text) {
                            AgentDetailPane(row: row, model: agents)
                        }
                        HairlineDivider()
                    }
                    if let error = agents.saveError { InlineMessage(kind: .error, text: error) }
                }
                HairlineDivider()
                source("mail", L("邮件"), status: connectors?.mailStatus.text ?? L("检查中…")) {
                    if let connectors { MailConnectorPane(model: connectors, showsRules: false) }
                }
                HairlineDivider()
                source("calendar", L("日历与提醒事项"), status: calendarSync ? L("已开启入库") : L("未开启入库")) {
                    CalendarTimelineSyncToggle()
                    HairlineDivider()
                    permission(.calendar)
                    HairlineDivider()
                    permission(.reminders)
                }
                HairlineDivider()
                source("projects", L("项目文件夹"), status: L("已授权 %@ 个文件夹", connectors?.projectFolders.count ?? 0)) {
                    if let connectors { ProjectFoldersPane(model: connectors, demoPreview: route == "project-preview") }
                }
            }
            SettingsGroup(title: L("排除的应用")) {
                source("scope", L("应用记录范围"), status: L("已排除 %@ 项", session.excludedBundleIDs.count)) {
                    AppScopeSettings(session: session)
                }
            }
            SettingsGroup(title: L("悬浮球")) {
                SwitchRow(title: L("显示悬浮球"), isOn: $floating).disabled(session.isDemo)
                let hotkeys = GlobalHotkeys.shared
                SettingRow(title: L("按住说话的快捷键")) {
                    MenuChoice(options: [(-1, L("关闭"))] + GlobalHotkeys.voiceKeys.enumerated().map { ($0.offset, $0.element.title) },
                               selection: Binding(get: { hotkeys.voiceKeyIndex },
                                                  set: { hotkeys.configureVoice($0 < 0 ? nil : GlobalHotkeys.voiceKeys[$0].binding) }))
                    .disabled(session.isDemo)
                }
                if let error = hotkeys.errors[GlobalHotkeys.voiceID] { InlineMessage(kind: .error, text: error) }
            }
        }
        .task(id: TimelineService.shared.channel?.socketPath) {
            if connectors == nil { connectors = ConnectorsModel(demo: session.isDemo) }
            if route == "project-preview" { expanded = "projects" }
            if ["screen", "audio", "agents", "mail", "calendar", "projects", "scope"].contains(route) { expanded = route }
            await connectors?.refresh()
            if !session.isDemo { await agents.refresh(detect: false) }
        }
        .task(id: expanded) {
            if expanded == "agents", !session.isDemo { await agents.refresh() }
        }
        .onChange(of: TimelineService.shared.dataVersion) { _, _ in Task { await connectors?.refresh() } }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in refreshPermissions() }
        .onAppear(perform: refreshPermissions)
    }

    private func refreshPermissions() {
        guard !session.isDemo else { return }
        for permission in SystemPermission.allCases { permissionStates[permission] = permission.state }
    }

    private func permissionStatus(_ permission: SystemPermission) -> String {
        permissionStates[permission] == .granted ? L("已授权") : L("未授权")
    }

    private func permission(_ permission: SystemPermission) -> some View {
        PermissionSettingsRow(permission: permission, state: permissionStates[permission] ?? .notDetermined, isDemo: session.isDemo) {
            Task { await permission.request(session: session); refreshPermissions() }
        }
    }

    private func source<Content: View>(_ id: String, _ title: String, status: String, toggle: Binding<Bool>? = nil,
                                       @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingRow(title: title, detail: status) {
                if let toggle {
                    Toggle(title, isOn: toggle).toggleStyle(.switch).labelsHidden().controlSize(.small)
                        .disabled(session.isDemo)
                }
                QuietButton(title: expanded == id ? L("收起") : L("管理")) {
                    expanded = expanded == id ? nil : id
                }
                .accessibilityLabel(L("管理 %@", title))
                .accessibilityValue(expanded == id ? L("已展开") : L("已收起"))
            }
            if expanded == id {
                InlinePanel { VStack(alignment: .leading, spacing: Space.s) { content() } }
                    .padding(.bottom, Space.s)
            }
        }
    }
}

struct PermissionSettingsRow: View {
    let permission: SystemPermission
    let state: SystemPermission.State
    let isDemo: Bool
    let request: () -> Void

    var body: some View {
        SettingRow(title: permission.title, detail: permission.detail) {
            if state == .granted {
                StatusDot(state: .on, text: L("已授权"))
            } else {
                QuietButton(title: state == .denied ? L("打开系统设置") : L("授权"), emphasized: true, action: request)
                    .disabled(isDemo)
                    .accessibilityLabel(L("申请%@权限", permission.title))
            }
        }
    }
}

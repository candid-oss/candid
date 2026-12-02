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
                         media: media, initialRoute: "connections")
    }
}

/// Settings → 记录: what this Mac records (screen and audio), at which level, and what it leaves out.
struct RecordSettingsPage: View {
    @Bindable var session: DesktopSession
    var media: MediaWorkspaceStore?
    let route: String
    @AppStorage(CapturePreset.preferenceKey) private var preset: CapturePreset = .standard
    @ViewState private var expanded: String?
    @ViewState private var permissionStates: [SystemPermission: SystemPermission.State] = [:]
    @ViewState private var presetWarnings: [String] = []
    @ViewState private var applyingPreset = false

    static let advancedRoutes: Set<String> = ["sampling", "windows"]

    var body: some View {
        SettingsPage(title: L("记录"), note: L("这台 Mac 记录什么。邮件、日历和其他来源在「连接」里。")) {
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
                SourceRow(id: "screen", title: L("屏幕"), expanded: $expanded,
                          status: session.screenshotsEnabled ? L("截图已开启") : L("截图已关闭"),
                          toggle: Binding(get: { session.screenshotsEnabled }, set: session.setScreenshotsEnabled),
                          toggleDisabled: session.isDemo) {
                    permission(.screen)
                    HairlineDivider()
                    permission(.accessibility)
                }
                HairlineDivider()
                SourceRow(id: "audio", title: L("录音"), expanded: $expanded, status: permissionStatus(.microphone)) {
                    permission(.microphone)
                    if let media {
                        HairlineDivider()
                        SwitchRow(title: L("通话时提醒录音"), isOn: Binding(
                            get: { media.callRecordingReminders }, set: { media.callRecordingReminders = $0 }
                        ))
                        .disabled(session.isDemo)
                    }
                }
            }
            SettingsGroup(title: L("不记录的应用")) {
                SourceRow(id: "scope", title: L("排除的应用"), expanded: $expanded,
                          status: L("已排除 %@ 项", session.excludedBundleIDs.count)) {
                    AppScopeSettings(session: session)
                }
            }
            AdvancedSection(summary: L("采集密度、截图、触发方式、窗口与会话"),
                            initiallyOpen: Self.advancedRoutes.contains(route)) {
                CaptureDetailSettings(session: session)
                SettingsGroup(title: L("窗口与会话")) { WindowSourceConnections(session: session).disabled(session.isDemo) }
            }
        }
        .task(id: route) {
            if ["screen", "audio", "scope"].contains(route) { expanded = route }
        }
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
}

/// Settings → 连接: the other places Candid reads from, and the AI tools that may read Candid.
struct ConnectionsSettingsPage: View {
    @Bindable var session: DesktopSession
    let route: String
    @AppStorage(CalendarTimelineSync.consentKey) private var calendarSync = false
    @ViewState private var expanded: String?
    @ViewState private var agents = AgentConnectionsModel()
    @ViewState private var connectors: ConnectorsModel?
    @ViewState private var permissionStates: [SystemPermission: SystemPermission.State] = [:]

    var body: some View {
        SettingsPage(title: L("连接"), note: L("Candid 还从哪里读资料，以及哪些 AI 工具可以读 Candid。")) {
            SettingsGroup(title: L("数据来源")) {
                SourceRow(id: "agents", title: L("AI 会话"), expanded: $expanded,
                          status: agents.rows.contains(where: { $0.consent.activity }) ? L("已纳入活动") : L("未纳入活动")) {
                    ForEach(agents.rows) { row in
                        FoldRow(title: row.description.displayName, detail: AgentConnectionsModel.statusText(row).text) {
                            AgentDetailPane(row: row, model: agents)
                        }
                        HairlineDivider()
                    }
                    if let error = agents.saveError { InlineMessage(kind: .error, text: error) }
                }
                HairlineDivider()
                SourceRow(id: "mail", title: L("邮件"), expanded: $expanded, status: connectors?.mailStatus.text ?? L("检查中…")) {
                    if let connectors { MailConnectorPane(model: connectors, showsRules: false) }
                }
                HairlineDivider()
                SourceRow(id: "calendar", title: L("日历与提醒事项"), expanded: $expanded,
                          status: calendarSync ? L("已开启入库") : L("未开启入库")) {
                    CalendarTimelineSyncToggle()
                    HairlineDivider()
                    permission(.calendar)
                    HairlineDivider()
                    permission(.reminders)
                }
                HairlineDivider()
                SourceRow(id: "projects", title: L("项目文件夹"), expanded: $expanded,
                          status: L("已授权 %@ 个文件夹", connectors?.projectFolders.count ?? 0)) {
                    if let connectors { ProjectFoldersPane(model: connectors, demoPreview: route == "project-preview") }
                }
                HairlineDivider()
                SourceRow(id: "browser", title: L("浏览器历史"), expanded: $expanded, status: browserStatus) {
                    if let connectors { BrowserConnectorPane(model: connectors) }
                }
            }
            TimelineAccessView(isDemo: session.isDemo, embedded: true)
            AdvancedSection(summary: L("邮件规则"), initiallyOpen: route == "mail-rules") {
                if let connectors {
                    SettingsGroup(title: L("邮件规则")) {
                        MailRulesPanel(model: connectors)
                            .task { await connectors.loadScope() }
                    }
                }
            }
        }
        .task(id: TimelineService.shared.channel?.socketPath) {
            if connectors == nil { connectors = ConnectorsModel(demo: session.isDemo) }
            if route == "project-preview" { expanded = "projects" }
            if ["agents", "mail", "calendar", "projects", "browser"].contains(route) { expanded = route }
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

    private var browserStatus: String {
        guard let connectors else { return L("检查中…") }
        let count = ConnectorsModel.browsers.filter { connectors.browserSource($0.id) != nil }.count
        return count == 0 ? L("未连接") : L("已连接 %@ 个浏览器", count)
    }

    private func refreshPermissions() {
        guard !session.isDemo else { return }
        for permission in SystemPermission.allCases { permissionStates[permission] = permission.state }
    }

    private func permission(_ permission: SystemPermission) -> some View {
        PermissionSettingsRow(permission: permission, state: permissionStates[permission] ?? .notDetermined, isDemo: session.isDemo) {
            Task { await permission.request(session: session); refreshPermissions() }
        }
    }
}

/// A source row: its state on the right, an optional switch, and its settings unfolded in place under it.
struct SourceRow<Content: View>: View {
    let id: String
    let title: String
    @Binding var expanded: String?
    let status: String
    var toggle: Binding<Bool>? = nil
    var toggleDisabled = false
    @ViewBuilder let content: Content

    private var open: Bool { expanded == id }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingRow(title: title, detail: status) {
                if let toggle {
                    Toggle(title, isOn: toggle).toggleStyle(.switch).labelsHidden().controlSize(.small)
                        .disabled(toggleDisabled)
                }
                QuietButton(title: open ? L("收起") : L("管理")) {
                    withAnimation(Motion.snappy) { expanded = open ? nil : id }
                }
                .accessibilityLabel(L("管理 %@", title))
                .accessibilityValue(open ? L("已展开") : L("已收起"))
            }
            if open {
                InlinePanel { VStack(alignment: .leading, spacing: Space.s) { content } }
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

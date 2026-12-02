import AppKit
import CandidLocalization
import DesktopCore
import SwiftUI
import TimelineConnectors

/// First run and the guide reopened from About share the same three steps.
struct OnboardingGate: View {
    let session: DesktopSession
    let media: MediaWorkspaceStore
    @AppStorage(OnboardingModel.doneKey) private var done = false
    @AppStorage(CapturePreset.preferenceKey) private var preset: CapturePreset = .standard
    @ViewState private var model: OnboardingModel?
    @ViewState private var offeringFreshStart = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// A library with a long history that was never organized is offered a fresh start once (docs/data-migration.md#fresh-start).
    private func considerFreshStart() async {
        let args = ProcessInfo.processInfo.arguments
        guard done, model == nil, !session.isDemo, !args.contains("--qa-snapshot-dir"),
              !UserDefaults.standard.bool(forKey: FreshStartModel.offeredKey) else { return }
        let fresh = FreshStartModel.shared
        await fresh.refresh()
        guard let status = fresh.status, status.state == .notStarted, status.freshStart == nil else { return }
        await fresh.loadPlan()
        if let plan = fresh.plan, plan.libraryDays > 7 { offeringFreshStart = true }
    }

    private var shouldShow: Bool {
        let args = ProcessInfo.processInfo.arguments
        if args.contains("--onboarding") { return true }
        return !done && !session.isDemo && !args.contains("--qa-snapshot-dir")
    }

    var body: some View {
        ZStack {
            if offeringFreshStart && model == nil {
                Color.black.opacity(0.28).ignoresSafeArea().onTapGesture { }
                FreshStartOffer(session: session) { offeringFreshStart = false }
            }
            if let model {
                Color.black.opacity(0.28).ignoresSafeArea().onTapGesture { }
                OnboardingView(model: model, session: session, media: media) {
                    if model.started && !session.isDemo { preset = model.preset }
                    if !session.isDemo { done = true }
                    self.model = nil
                }
            }
        }
        .animation(reduceMotion ? nil : Motion.spring, value: model == nil)
        .animation(reduceMotion ? nil : Motion.spring, value: offeringFreshStart)
        .onAppear { if shouldShow, model == nil { model = OnboardingModel(preset: preset) } }
        .onReceive(NotificationCenter.default.publisher(for: .candidShowOnboarding)) { _ in model = OnboardingModel(preset: preset) }
        .onReceive(NotificationCenter.default.publisher(for: .candidShowFreshStart)) { _ in offeringFreshStart = true }
        .task(id: TimelineService.shared.channel?.socketPath) { await considerFreshStart() }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard let line = note.object as? String else { return }
            if line == "freshstart open" { offeringFreshStart = true; return }
            if line == "freshstart close" { offeringFreshStart = false; return }
            guard line == "onboarding close" || line.hasPrefix("onboarding ") else { return }
            if line == "onboarding close" { model = nil; return }
            let route = String(line.dropFirst(11))
            guard let step = OnboardingModel.Step.qa(route) else { return }
            if model == nil { model = OnboardingModel() }
            model?.opensProjectFoldersInQA = route == "projects"
            model?.step = step
        }
    }
}

struct OnboardingView: View {
    @Bindable var model: OnboardingModel
    let session: DesktopSession
    let media: MediaWorkspaceStore
    let close: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ViewState private var models = ModelSettingsModel()
    @ViewState private var agents = AgentConnectionsModel()
    @ViewState private var modelsReady = false
    @ViewState private var starting = false
    @ViewState private var organizationStartFailed = false
    private let organization = OrganizationControl.shared
    @ViewState private var connecting = false

    private var visibleApps: [DesktopApplication] {
        if session.isDemo { return OnboardingApps.samples }
        return Array(session.applications.filter { $0.pid > 0 && $0.bundleID != Bundle.main.bundleIdentifier }.prefix(18))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(L("第 %@ 步，共 %@ 步", model.step.rawValue + 1, OnboardingModel.Step.allCases.count))
                    .typography(.caption).foregroundStyle(.secondary)
                Spacer()
                QuietButton(title: L("跳过引导"), action: close).disabled(connecting || starting)
            }
            .frame(height: ControlHeight.button)
            .padding(.bottom, Space.m)
            ScrollViewReader { proxy in
                ScrollView {
                    page {
                        withAnimation(reduceMotion ? nil : Motion.snappy) {
                            proxy.scrollTo("onboarding-project-folders", anchor: .bottom)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .id(model.opensProjectFoldersInQA)
                }
                .id(model.step)
            }
            .frame(maxHeight: .infinity)
            HairlineDivider().padding(.vertical, Space.m)
            if organizationStartFailed {
                InlineMessage(kind: .error, text: L("未能暂停自动整理，请重试。"))
                    .padding(.bottom, Space.xs)
            }
            footer
        }
        .padding(Space.page)
        .frame(width: 600, height: 560)
        .floatingSurface()
        .animation(reduceMotion ? nil : Motion.snappy, value: model.step)
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in refreshPermissions() }
        .onReceive(DistributedNotificationCenter.default().publisher(for: Notification.Name("com.apple.accessibility.api"))) { _ in refreshPermissions() }
        .onAppear(perform: refreshPermissions)
        .onChange(of: model.preset) { _, _ in refreshPermissions() }
        .onChange(of: model.step) { _, _ in organizationStartFailed = false }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard session.isDemo, ContextPreview.shared.canDrive, let line = note.object as? String else { return }
            switch line {
            case "onboarding next": advance()
            case "onboarding start" where model.step == .history: Task { await start() }
            default: break
            }
        }
    }

    @ViewBuilder private func page(onProjectPreview: @escaping () -> Void) -> some View {
        switch model.step {
        case .capture: capture
        case .ai: modelSetup
        case .history:
            OnboardingHistoryStep(model: model, session: session, visibleApps: visibleApps, onProjectPreview: onProjectPreview)
        }
    }

    private var capture: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            Text(L("记录什么")).typography(.title)
            SettingsGroup(title: L("记录档位")) {
                SettingRow(title: model.preset.title, detail: model.preset.detail) {
                    CapsuleChoice(options: CapturePreset.allCases.map { ($0, $0.title) }, selection: $model.preset)
                }
            }
            SettingsGroup(title: L("需要的权限")) {
                ForEach(model.preset.permissions) { permission in
                    PermissionSettingsRow(permission: permission, state: model.state(permission), isDemo: session.isDemo) {
                        Task { await permission.request(session: session); refreshPermissions() }
                    }
                    if permission != model.preset.permissions.last { HairlineDivider() }
                }
            }
            if model.preset.needsApps && !visibleApps.isEmpty {
                SettingsGroup(title: L("允许读取文字和截图的应用")) {
                    OnboardingApps(apps: visibleApps, selected: Binding(
                        get: { model.allowedApps ?? session.allowedBundleIDs.union(session.textAllowedBundleIDs) },
                        set: { model.allowedApps = $0 }
                    ))
                }
            }
        }
    }

    private var modelSetup: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            Text(L("接上模型")).typography(.title)
            ModelServiceSetup(models: models, isDemo: session.isDemo, connectingChanged: { connecting = $0 },
                              setupChanged: { modelsReady = $0 })
            ForEach(model.servers.filter { $0.found == true && ($0.models ?? 0) > 0 }) { server in
                StatusDot(state: .on, text: L("检测到本机模型服务 %@", server.name))
            }
            ForEach(agents.rows.filter { ["claude_code", "codex"].contains($0.id) && $0.detection?.state == .found }) { row in
                StatusDot(state: .on, text: L("可在「隐私与访问」接入 %@", row.description.displayName))
            }
        }
        .task(id: TimelineService.shared.channel?.socketPath) {
            guard !session.isDemo else { return }
            async let servers: Void = model.detectServers()
            await agents.refresh()
            await servers
        }
    }

    private var footer: some View {
        HStack(spacing: Space.xs) {
            if model.step != .capture {
                QuietButton(title: L("上一步")) { model.step = model.step == .history ? .ai : .capture }
                    .disabled(connecting || starting)
            }
            Spacer()
            switch model.step {
            case .capture:
                PrimaryButton(title: L("继续"), isDefault: true, action: advance)
            case .ai:
                PrimaryButton(title: modelsReady ? L("继续") : L("暂时只记录"), isDefault: true, action: advance)
                    .disabled(connecting)
            case .history:
                PrimaryButton(title: L("开始记录"), isDefault: true) { Task { await start() } }
                    .disabled(starting || !session.isReady || (model.recordsOnly && organization.busy))
            }
        }
    }

    private func refreshPermissions() {
        if !session.isDemo { model.refreshPermissions() }
    }

    private func advance() {
        guard !connecting, !starting else { return }
        organizationStartFailed = false
        model.advance(modelsReady: modelsReady)
    }

    private func start() async {
        guard !starting, session.isReady else { return }
        starting = true
        defer { starting = false }
        organizationStartFailed = false
        guard await model.prepareRecording(organization: organization) else {
            organizationStartFailed = true
            return
        }
        if !session.isDemo {
            await model.apply(session: session, media: media)
            // Only history the user accepted is enabled. Prior authorizations stay as the user set them.
            if model.useAIHistory {
                await agents.enableDetectedHistory()
                if agents.saveError != nil { NotificationCenter.default.post(name: .candidActionError, object: agents.saveError) }
            }
        }
        if !session.isRecording { session.startRecording() }
        guard session.isRecording else { return }
        if session.isDemo { ContextPreview.shared.didStartRecording() }
        model.started = true
        // With a model, Candid starts getting to know the user from what is already here (AI sessions, mail,
        // calendar of the last days) and About me shows how far it got (docs/specs/fresh-start.md#first-run).
        // A library with a long history is offered the fresh start first instead of organizing its old days.
        var firstRun = false, offer = false
        if !session.isDemo && modelsReady && !model.recordsOnly {
            let fresh = FreshStartModel.shared
            await fresh.refresh()
            await fresh.loadPlan()
            if fresh.status?.freshStart == nil, let plan = fresh.plan, plan.libraryDays > 7,
               !UserDefaults.standard.bool(forKey: FreshStartModel.offeredKey) {
                offer = true
            } else {
                firstRun = await fresh.startRun()
            }
        }
        close()
        if offer {
            NotificationCenter.default.post(name: .candidShowFreshStart, object: nil)
        } else if firstRun {
            NotificationCenter.default.post(name: .candidQuickAction, object: "about-me")
        } else {
            FloatingAssistant.shared(session: session, media: media).openToday()
        }
    }

}

struct OnboardingApps: View {
    static let samples = [
        DesktopApplication(bundleID: "test.synthetic.editor", name: L("合成编辑器"), pid: 1),
        DesktopApplication(bundleID: "test.synthetic.browser", name: L("合成浏览器"), pid: 2)
    ]

    let apps: [DesktopApplication]
    @Binding var selected: Set<String>

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 120), spacing: Space.xs, alignment: .leading)],
                  alignment: .leading, spacing: Space.xs) {
            ForEach(apps) { app in
                ToggleChip(title: app.name, isOn: Binding(get: { selected.contains(app.bundleID) }, set: { on in
                    if on { selected.insert(app.bundleID) } else { selected.remove(app.bundleID) }
                }))
            }
        }
    }
}

/// Opens a settings section of the main window, or the guide itself.
enum OnboardingLinks {
    @MainActor static func showGuide() {
        NSApp.windows.first { $0.identifier?.rawValue.hasPrefix("desktop") == true }?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        NotificationCenter.default.post(name: .candidShowOnboarding, object: nil)
    }

    @MainActor static func openSettings(_ tab: String) {
        UserDefaults.standard.set(tab, forKey: "desktop.settings.tab")
        NotificationCenter.default.post(name: .candidQuickAction, object: "settings")
    }
}

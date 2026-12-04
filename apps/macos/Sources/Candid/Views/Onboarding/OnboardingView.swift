import AppKit
import CandidLocalization
import DesktopCore
import SwiftUI

/// The main window hosts the guide. Closing it leaves recording and any authorized connections running.
struct OnboardingGate: View {
    let session: DesktopSession
    let media: MediaWorkspaceStore
    @AppStorage(OnboardingModel.doneKey) private var done = false
    @AppStorage(CapturePreset.preferenceKey) private var preset: CapturePreset = .standard
    @AppStorage("candid.onboarding.firstRecordingSince") private var recordingSince: Double = 0
    @ViewState private var model: OnboardingModel?
    @ViewState private var receipt: OnboardingReceipt?
    @ViewState private var offeringFreshStart = false
    @ViewState private var qaProjectPreview = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private let timeline = TimelineService.shared

    private var shouldShow: Bool {
        let args = ProcessInfo.processInfo.arguments
        if args.contains("--onboarding") { return true }
        return !done && !session.isDemo && !QASnapshot.isActive
    }

    var body: some View {
        ZStack {
            if offeringFreshStart && model == nil {
                backdrop
                FreshStartOffer(session: session) { offeringFreshStart = false }
            } else if let model {
                backdrop
                if model.step == .recording {
                    OnboardingFirstRecordingView(receipt: receipt, recording: session.isRecording,
                                                waitingForFirst: recordingSince > 0,
                                                qaWaiting: ContextPreview.canDriveLive,
                                                resume: session.startRecording,
                                                openHistory: { model.step = .history }, close: close)
                } else if model.step == .history {
                    OnboardingHistoryStep(model: model, session: session,
                                          opensProjectsInQA: qaProjectPreview,
                                          back: { model.step = .recording }, close: close)
                } else {
                    OnboardingView(model: model, session: session, media: media, close: close) {
                        preset = model.preset
                        done = !session.isDemo
                        if $0 > 0 {
                            recordingSince = $0
                            receipt = nil
                        }
                        model.step = .recording
                    } offerFreshStart: {
                        offeringFreshStart = true
                    }
                }
            } else if let receipt {
                VStack {
                    Spacer()
                    OnboardingFirstRecordingView(receipt: receipt, recording: session.isRecording,
                                                resume: session.startRecording,
                                                openHistory: { open(.history, firstRun: true) }, close: close)
                        .padding(Space.page)
                }
                .frame(maxWidth: .infinity, alignment: .trailing)
            }
        }
        .animation(reduceMotion ? nil : Motion.spring, value: model?.step)
        .animation(reduceMotion ? nil : Motion.spring, value: offeringFreshStart)
        .onAppear {
            if shouldShow, model == nil { open(.capture) }
            else if recordingSince > 0 { open(.recording, firstRun: true) }
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidShowOnboarding)) { _ in open(.capture) }
        .onReceive(NotificationCenter.default.publisher(for: .candidShowFreshStart)) { _ in offeringFreshStart = true }
        .task(id: timeline.channel?.socketPath) { await considerFreshStart() }
        .task(id: receiptRead) { await readReceipt() }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard let line = note.object as? String else { return }
            driveQA(line)
        }
    }

    private var backdrop: some View {
        Color.black.opacity(0.28).ignoresSafeArea().onTapGesture { }.accessibilityHidden(true)
    }

    private func open(_ step: OnboardingModel.Step, firstRun: Bool? = nil) {
        let guide = OnboardingModel(preset: preset, firstRun: firstRun ?? !done)
        guide.step = step
        model = guide
    }

    private func close() {
        if receipt != nil { recordingSince = 0 }
        receipt = nil
        if !session.isDemo { done = true }
        qaProjectPreview = false
        model = nil
    }

    /// A library with a long history that was never organized is offered a fresh start once.
    private func considerFreshStart() async {
        guard done, model == nil, !session.isDemo, !QASnapshot.isActive, recordingSince == 0,
              !UserDefaults.standard.bool(forKey: FreshStartModel.offeredKey) else { return }
        let fresh = FreshStartModel.shared
        await fresh.refresh()
        guard let status = fresh.status, status.state == .notStarted, status.freshStart == nil else { return }
        await fresh.loadPlan()
        if let plan = fresh.plan, plan.libraryDays > 7 { offeringFreshStart = true }
    }

    private struct ReceiptRead: Equatable {
        let since: Double
        let version: Int
        let socket: String
    }

    private var receiptRead: ReceiptRead? {
        guard receipt == nil, let channel = timeline.channel, recordingSince > 0 else { return nil }
        return ReceiptRead(since: recordingSince, version: timeline.dataVersion, socket: channel.socketPath)
    }

    private func readReceipt() async {
        guard let request = receiptRead, let channel = timeline.channel,
              let first = try? await OnboardingReceipt.first(since: request.since, channel: channel),
              !Task.isCancelled, request.since == recordingSince else { return }
        receipt = first
    }

    private func driveQA(_ line: String) {
        if line == "freshstart open" { offeringFreshStart = true; return }
        if line == "freshstart close" { offeringFreshStart = false; return }
        guard line.hasPrefix("onboarding ") else { return }
        let route = String(line.dropFirst("onboarding ".count))
        switch route {
        case "close": close()
        case "wait" where ContextPreview.canDriveLive:
            // Drive the receipt from the isolated core without starting macOS screen or app capture.
            recordingSince = Date().timeIntervalSince1970
            receipt = nil
            open(.recording, firstRun: true)
        case "history" where model?.step == .recording:
            model?.step = .history
        default:
            guard let step = OnboardingModel.Step.qa(route) else { return }
            if model == nil { open(step) }
            qaProjectPreview = route == "projects"
            model?.step = step
        }
    }
}

struct OnboardingView: View {
    @Bindable var model: OnboardingModel
    let session: DesktopSession
    let media: MediaWorkspaceStore
    let close: () -> Void
    let beganRecording: (Double) -> Void
    let offerFreshStart: () -> Void
    @ViewState private var models = ModelSettingsModel()
    @ViewState private var modelsReady = false
    @ViewState private var starting = false
    @ViewState private var organizationStartFailed = false
    @ViewState private var connecting = false
    private let organization = OrganizationControl.shared

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(model.step == .capture ? L("记录什么") : L("配置整理")).typography(.title)
                Spacer()
                QuietButton(title: L("跳过引导"), action: close).disabled(connecting || starting)
            }
            .padding(.bottom, Space.m)
            ScrollView {
                Group {
                    if model.step == .capture { OnboardingCapturePage(model: model, session: session) }
                    else { modelSetup }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .id(model.step)
            .disabled(starting)
            HairlineDivider().padding(.vertical, Space.m)
            if organizationStartFailed {
                InlineMessage(kind: .error, text: L("无法保存自动整理状态，请重试。")).padding(.bottom, Space.xs)
            }
            if model.step == .capture {
                Text(model.captureSummary(session: session)).typography(.secondary)
                    .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    .padding(.bottom, Space.s)
                if !hasExistingLibrary {
                    Text(L("可以回看保存的活动和内容，之后再配置模型来生成认识。"))
                        .typography(.secondary).foregroundStyle(.secondary)
                }
            }
            footer
        }
        .padding(Space.page)
        .frame(width: 620, height: 600)
        .floatingSurface()
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in refreshPermissions() }
        .onReceive(DistributedNotificationCenter.default().publisher(for: Notification.Name("com.apple.accessibility.api"))) { _ in refreshPermissions() }
        .onAppear(perform: refreshPermissions)
        .onChange(of: model.preset) { _, _ in refreshPermissions() }
        .onChange(of: model.step) { _, _ in organizationStartFailed = false }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard session.isDemo, ContextPreview.shared.canDrive, let line = note.object as? String else { return }
            switch line {
            case "onboarding next": model.step = .ai
            case "onboarding start": Task { await start(recordsOnly: true) }
            case "onboarding editor content": model.select(.content, for: OnboardingApps.samples[0].bundleID, session: session)
            case "onboarding browser excluded": model.select(.excluded, for: OnboardingApps.samples[1].bundleID, session: session)
            case "onboarding permissions granted": model.previewGrantedPermissions()
            default: break
            }
        }
    }

    private var modelSetup: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            Text(L("模型可以从记录中整理线索，生成带依据的认识。"))
                .typography(.body).foregroundStyle(.secondary)
            ModelServiceSetup(models: models, isDemo: session.isDemo, connectingChanged: { connecting = $0 },
                              setupChanged: { modelsReady = $0 })
            ForEach(model.servers.filter { $0.found == true && ($0.models ?? 0) > 0 }) { server in
                StatusDot(state: .on, text: L("检测到本机模型服务 %@", server.name))
            }
        }
        .task(id: TimelineService.shared.channel?.socketPath) {
            if !session.isDemo { await model.detectServers() }
        }
    }

    private var footer: some View {
        HStack(spacing: Space.xs) {
            if model.step == .ai {
                QuietButton(title: L("上一步")) { model.step = .capture }.disabled(connecting || starting)
            }
            Spacer()
            if model.step == .capture {
                QuietButton(title: L("现在配置整理")) { model.step = .ai }.disabled(starting)
            }
            if model.step == .ai, modelsReady, !hasExistingLibrary {
                QuietButton(title: L("在本机开始记录")) { Task { await start(recordsOnly: true) } }
                    .disabled(!canStart)
                PrimaryButton(title: L("开始记录并整理"), isDefault: true) {
                    Task { await start(recordsOnly: false) }
                }
                .disabled(!canStart)
            } else {
                PrimaryButton(title: session.isRecording ? L("保存记录范围") : L("在本机开始记录"), isDefault: true) {
                    Task { await start(recordsOnly: true) }
                }
                .disabled(!canStart || (model.firstRun && organization.busy))
            }
        }
    }

    private var canStart: Bool { !starting && !connecting && session.isReady }
    private var hasExistingLibrary: Bool {
        !model.firstRun || (!session.isDemo && TimelineService.shared.events > 0)
    }

    private func refreshPermissions() {
        if !session.isDemo { model.refreshPermissions() }
    }

    private func start(recordsOnly: Bool) async {
        guard canStart else { return }
        starting = true
        defer { starting = false }
        organizationStartFailed = false
        let existingLibrary = hasExistingLibrary
        if !session.isDemo,
           !(await model.prepareRecording(recordsOnly: recordsOnly, existingLibrary: existingLibrary, organization: organization)) {
            organizationStartFailed = true
            return
        }
        await model.apply(session: session, media: media, fromGuide: true)
        let alreadyRecording = session.isRecording
        let since = Date().timeIntervalSince1970
        if !alreadyRecording { session.startRecording() }
        guard session.isRecording else { return }
        if session.isDemo { ContextPreview.shared.didStartRecording() }
        if !QASnapshot.isActive { FloatingAssistant.shared(session: session, media: media).openToday() }
        beganRecording(!alreadyRecording && model.firstRun ? since : 0)

        if !session.isDemo, !recordsOnly, !existingLibrary {
            let fresh = FreshStartModel.shared
            await fresh.refresh()
            await fresh.loadPlan()
            if fresh.status?.freshStart == nil, let plan = fresh.plan, plan.libraryDays > 7,
               !UserDefaults.standard.bool(forKey: FreshStartModel.offeredKey) {
                offerFreshStart()
            } else {
                _ = await fresh.startRun()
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

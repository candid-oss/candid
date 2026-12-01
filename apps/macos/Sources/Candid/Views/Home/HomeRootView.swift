import ConsoleCore
import CandidLocalization
import SwiftUI

enum HomePage: Hashable {
    case today, review, aboutMe, settings
    // Legacy QA and integration routes outside the main navigation.
    case connections, device, library, specimen
}

/// The main window shares its backdrop with navigation, search and capture controls.
struct HomeRootView: View {
    @Bindable var session: DesktopSession
    let media: MediaWorkspaceStore
    let deviceStore: ConsoleStore?
    let configurationError: String?
    var showMediaOnLaunch = false

    @AppStorage("desktop.settings.tab") private var settingsTab = "capture"
    @ViewState private var quickNote = QuickNote()
    @ViewState private var actionError: String?
    @ViewState private var showingNote = false
    @FocusState private var searchFocused: Bool
    @AppStorage(FloatingPreferences.ballKey) private var floating = false
    @ViewState private var page: HomePage = .today
    @ViewState private var showingReviewLibrary = false
    @ViewState private var importingMedia = false
    @ViewState private var opensConversation = false
    @ViewState private var ambientTint: Color = .accentColor
    @ViewState private var pendingJump: Date?
    @ViewState private var requestedSkill: String?
    @ViewState private var requestedAutomationRun: String?
    @ViewState private var overlayID: String?
    /// Development reference (`--design-specimen`): adds a chrome button for the design specimen.
    private let showsSpecimen = ProcessInfo.processInfo.arguments.contains("--design-specimen")
    /// Explicit native-control QA stays on demo data and never enables capture.
    private var enablesQuickControls: Bool {
        !TimelineService.isolated(isDemo: session.isDemo)
            || (session.isDemo && ProcessInfo.processInfo.arguments.contains("--qa-snapshot-dir")
                && ProcessInfo.processInfo.arguments.contains("--qa-controls"))
    }
    /// The floating ball also shows on demo data when asked (`--mock --floating-ball`), to try it without capture.
    private var enablesFloatingBall: Bool {
        enablesQuickControls || (session.isDemo && ProcessInfo.processInfo.arguments.contains("--floating-ball"))
    }
    private var forcesFloatingBall: Bool { session.isDemo && ProcessInfo.processInfo.arguments.contains("--floating-ball") }
    /// Today and the floating ball share one conversation.
    private var assistant: FloatingAssistant { FloatingAssistant.shared(session: session, media: media) }

    /// The window surface; `body` adds the routing handlers (split in two so the compiler can type-check it).
    private var surface: some View {
        ZStack(alignment: .top) {
            WindowBackdrop(tint: page == .review && !showingReviewLibrary ? ambientTint : .accentColor)
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            chrome
            VStack(spacing: 10) {
                DraftBar(media: media, openLibrary: openReviewLibrary)
                feedback
            }
            .padding(.top, 58)
            .animation(Motion.bouncy, value: media.draft?.id)
        }
        .overlayPreferenceValue(WindowOverlayKey.self) { overlay in
            if let overlay { overlay.view.transition(.opacity) }
        }
        .overlay { OnboardingGate(session: session, media: media) }
        .animation(Motion.snappy, value: overlayID)
        .onPreferenceChange(WindowOverlayKey.self) { overlayID = $0?.id }
        .ignoresSafeArea()
        .visualStyleFromSettings()
        .onAppear {
            if showMediaOnLaunch { openReviewLibrary() } else if showsSpecimen { page = .specimen }
            if page != .review || showingReviewLibrary { session.setTimelineVisible(false) }
        }
        .onAppear {
            if enablesFloatingBall { FloatingControl.shared.setVisible(floating || forcesFloatingBall, session: session, media: media) }
        }
        .onChange(of: page) { _, destination in
            if destination != .review { searchFocused = false }
        }
        .onChange(of: floating) { _, value in
            if enablesFloatingBall { FloatingControl.shared.setVisible(value || forcesFloatingBall, session: session, media: media) }
        }
    }

    var body: some View {
        routedSurface
            .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
                guard let line = note.object as? String else { return }
                var transaction = Transaction()
                transaction.disablesAnimations = true
                withTransaction(transaction) { handleQA(line) }
            }
            .mediaFileImporter(isPresented: $importingMedia, store: media)
            .sheet(isPresented: Binding(get: { requestedAutomationRun != nil }, set: { if !$0 { requestedAutomationRun = nil } })) { // style-exempt: task workspace sheet
                AIWorkspaceSheet(title: L("技能运行记录")) { AutomationRunsView(requestedRun: requestedAutomationRun) }
            }
    }

    private var routedSurface: some View {
        surface
        .onChange(of: assistant.mainWindowTarget, initial: true) { _, target in
            guard let target else { return }
            switch target {
            case .today: page = .today
            case .conversation: page = .today; opensConversation = true
            case .quickAction(let action): perform(action)
            }
            assistant.mainWindowTarget = nil
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidQuickAction)) { note in
            if note.object as? String == "settings" { page = .settings; raiseMainWindow(); return }
            if let action = note.object as? QuickAction { perform(action) }
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidCaptureAllowedWindow)) { _ in
            if !session.isDemo { session.captureNow() }
        }
        .onReceive(NotificationCenter.default.publisher(for: AIFunctionSettingsView.open)) { _ in
            settingsTab = "ai-functions"; page = .settings
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidRunSkill)) { note in
            requestedSkill = note.object as? String; page = .today
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidAutomationRun)) { note in
            requestedAutomationRun = note.object as? String; settingsTab = "diagnostics"; page = .settings; raiseMainWindow()
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidOpenRecord)) { note in
            guard let id = note.object as? String, let channel = TimelineService.shared.channel else { return }
            Task {
                if let data = try? await channel.send("POST", "/v1/get_event", body: JSONSerialization.data(withJSONObject: ["event_id": id])).checked(),
                   let ref = PiToolResult.records("<candid_data>" + (String(data: data, encoding: .utf8) ?? "") + "</candid_data>").first,
                   let start = AgendaDate.parse(ref.start) { openReviewTimeline(at: start) }
                else { actionError = L("这条来源已不可用") }
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidActionError)) { actionError = $0.object as? String }
        .onReceive(NotificationCenter.default.publisher(for: .candidOpenDay)) { note in if let day = note.object as? Date { openReviewTimeline(at: day) } }
        .onReceive(NotificationCenter.default.publisher(for: .candidOpenSearch)) { note in if let text = note.object as? String { session.searchText = text; openReviewTimeline() } }
        .onReceive(NotificationCenter.default.publisher(for: .candidNoteReference)) { note in
            quickNote.target = note.object as? String; showingNote = true
        }
        .popover(isPresented: $showingNote) { QuickNoteView(model: quickNote) { showingNote = false } }
        .onChange(of: session.isRecording) { _, value in WidgetPublisher.updateFlags(isRecording: value, isMicRecording: media.isRecording) }
        .onChange(of: media.isRecording) { _, value in WidgetPublisher.updateFlags(isRecording: session.isRecording, isMicRecording: value) }
    }

    private func handleQA(_ line: String) {
        switch line {
        case "page today", "page ai": page = .today
        case "page review", "page timeline": openReviewTimeline()
        case "page about-me", "page about": page = .aboutMe
        case "page review-media", "page library": openReviewLibrary()
        case "page connections": page = .connections
        case "page device": page = .device
        case "page settings": page = .settings
        case "page specimen": page = .specimen
        case "ball summon" where enablesFloatingBall:
            FloatingControl.shared.toggleFromShortcut(session: session, media: media)
        case "search": session.searchText = ""; openReviewTimeline()
        default:
            if line.hasPrefix("search ") { session.searchText = String(line.dropFirst(7)); openReviewTimeline() }
        }
    }

    private func perform(_ action: QuickAction) {
        switch action {
        case .search: requestSearch()
        case .compose: ComposePanel.shared.show()
        case .note: quickNote.target = nil; showingNote = true; raiseMainWindow()
        case .marker: if !session.isDemo { session.addMarker() }
        case .screenshot:
            guard !session.isDemo else { return }
            guard media.canCapture else { actionError = L("请先结束正在进行的资料操作"); return }
            Task { await media.captureRegion() }
        case .recording:
            if !session.isDemo {
                Task {
                    if media.isRecording { await media.stopRecording() }
                    else if media.canCapture { await media.startRecording() }
                }
            }
        }
    }

    // MARK: Pages

    @ViewBuilder private var content: some View {
        ZStack {
            switch page {
            case .today:
                AIHomeView(requestedSkill: $requestedSkill, opensConversation: $opensConversation,
                           model: assistant.ai, showInTimeline: { openReviewTimeline(at: $0) })
                    .transition(pageTransition)
            case .review, .library:
                if showingReviewLibrary || page == .library {
                    MediaWorkspaceView(store: media, showInTimeline: { openReviewTimeline(at: $0) },
                                       backToReview: { openReviewTimeline() })
                        .transition(pageTransition)
                } else {
                    TimelineHomeView(session: session, media: media, ambientTint: $ambientTint, pendingJump: $pendingJump,
                                     autofocus: !searchFocused, openLibrary: openReviewLibrary,
                                     importMedia: { importingMedia = true })
                        .transition(pageTransition)
                }
            case .aboutMe:
                AboutMePlaceholder().transition(pageTransition)
            case .connections:
                ConnectionsView(session: session, media: media, deviceStore: deviceStore,
                                open: { target in
                                    if target == .library { openReviewLibrary() } else { page = target }
                                })
                    .transition(pageTransition)
            case .device:
                Group {
                    if let deviceStore {
                        ConsoleView(store: deviceStore, openConnectionSettings: { settingsTab = "console"; page = .settings })
                    } else {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(L("服务地址无效")).typography(.headline)
                            Text(configurationError ?? L("请检查启动参数")).typography(.secondary).foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, Space.page).padding(.top, Space.l)
                    }
                }
                .padding(.top, 52)
                .transition(pageTransition)
            case .settings:
                SettingsHomeView(session: session, deviceSettings: deviceStore.map { AnyView(ConsoleConnectionSettings(store: $0)) }, media: media)
                    .transition(pageTransition)
            case .specimen:
                DesignSpecimenView()
                    .transition(pageTransition)
            }
        }
        .animation(Motion.spring, value: page)
    }

    private var pageTransition: AnyTransition {
        .asymmetric(insertion: Motion.enter, removal: .opacity)
    }

    // MARK: Chrome

    private var chrome: some View {
        HStack(spacing: 10) {
            Color.clear.frame(width: 70, height: 1) // traffic lights
            HomeNav(page: $page)
            Spacer(minLength: 12)
            HStack(spacing: 8) {
                SearchCapsule(text: $session.searchText, focused: $searchFocused, onSearch: requestSearch) { openReviewTimeline() }
                CaptureControls(session: session, media: media, openSettings: { settingsTab = "capture"; page = .settings })
                if showsSpecimen {
                    ChromeButton(systemImage: "swatchpalette", help: L("设计样张"), active: page == .specimen) { page = page == .specimen ? .today : .specimen }
                }
            }
        }
        .padding(.horizontal, 14)
        .frame(height: 52)
    }

    private func openReviewTimeline(at date: Date? = nil) {
        if let date { pendingJump = date }
        showingReviewLibrary = false; page = .review
    }

    private func openReviewLibrary() {
        searchFocused = false
        showingReviewLibrary = true; page = .review
    }

    private func requestSearch() {
        openReviewTimeline()
        raiseMainWindow()
        searchFocused = true
    }

    private func raiseMainWindow() {
        NSApp.windows.first { $0.identifier?.rawValue.hasPrefix("desktop") == true }?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    @ViewBuilder private var feedback: some View {
        let message = actionError ?? session.error ?? media.error ?? session.notice
        if let message {
            let isError = actionError != nil || session.error != nil || media.error != nil
            NoticeCapsule(text: message, isError: isError,
                          onClose: isError ? { actionError = nil; session.dismissError(); media.error = nil } : nil)
            .frame(maxWidth: 620)
            .transition(.move(edge: .top).combined(with: .opacity))
            .animation(Motion.bouncy, value: message)
        }
    }
}

/// Search that grows when focused; typing always lands on the timeline.
private struct SearchCapsule: View {
    @Binding var text: String
    @FocusState.Binding var focused: Bool
    let onSearch: () -> Void
    let onEdit: () -> Void

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").typography(.secondary, .medium).foregroundStyle(.secondary)
            TextField(L("搜索"), text: $text)
                .opacity(focused || !text.isEmpty ? 1 : 0)
                .textFieldStyle(.plain).typography(.body)
                .focused($focused)
                .focusEffectDisabled()
                .accessibilityIdentifier("candid.search")
                .onChange(of: text) { _, _ in onEdit() }
                .onSubmit(onEdit)
            if !text.isEmpty {
                Button { text = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(.tertiary) }
                    .buttonStyle(.plain).accessibilityLabel(L("清除搜索"))
            }
        }
        .padding(.horizontal, focused || !text.isEmpty ? 11 : 8)
        .frame(width: focused || !text.isEmpty ? 220 : 30, height: 30)
        .contentShape(Capsule())
        .onTapGesture(perform: onSearch)
        .background {
            if focused || !text.isEmpty {
                Color.clear.fieldSurface(focused: focused)
            } else {
                Capsule().fill(Surface.fill.color)
            }
        }
        .animation(Motion.bouncy, value: focused)
        .background {
            Button(L("搜索"), action: onSearch).keyboardShortcut("f", modifiers: .command).opacity(0).allowsHitTesting(false)
        }
    }
}


/// Something a page shows over the whole window (a zoomed screenshot). Compared by id only.
struct WindowOverlay: Equatable, @unchecked Sendable {
    let id: String
    let view: AnyView
    static func == (a: Self, b: Self) -> Bool { a.id == b.id }
}
struct WindowOverlayKey: PreferenceKey {
    static let defaultValue: WindowOverlay? = nil
    static func reduce(value: inout WindowOverlay?, nextValue: () -> WindowOverlay?) { value = nextValue() ?? value }
}

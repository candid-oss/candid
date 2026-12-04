import CandidClient
import CandidLocalization
import SwiftUI

enum HomePage: Hashable {
    case today, timeline, conversation, review, aboutMe, settings
    // Legacy QA and integration routes outside the main navigation.
    case connections, library, specimen
}

/// The main window shares its backdrop with navigation, search and capture controls.
struct HomeRootView: View {
    @Bindable var session: DesktopSession
    let media: MediaWorkspaceStore
    var showMediaOnLaunch = false

    @AppStorage("desktop.settings.tab") private var settingsTab = "capture"
    @ViewState private var quickNote = QuickNote()
    @ViewState private var actionError: String?
    @ViewState private var showingNote = false
    @FocusState private var searchFocused: Bool
    @ViewState private var searchText = ""
    @AppStorage(FloatingPreferences.ballKey) private var floating = false
    @ViewState private var page: HomePage = .today
    @ViewState private var windowVisible = true
    @ViewState private var todayFocus: TodayNavigation.Request?
    @ViewState private var openingConversation = false
    @ViewState private var conversationOrigin: HomePage = .today
    private let todayNavigation = TodayNavigation.shared
    @ViewState private var ambientTint: Color = .accentColor
    @ViewState private var pendingJump: Date?
    @ViewState private var requestedAutomationRun: String?
    @ViewState private var overlayID: String?
    @ViewState private var aboutNavigation = ContextAboutNavigation()
    @ViewState private var contextReview: ContextReviewRoute?
    @ViewState private var showingContextProfile = false
    @ViewState private var contextSettingsRoute: String?
    private let contextPreview = ContextPreview.shared
    private var contextSource: ContextSurfaceSource? { ContextSurfaceSource(assistant: assistant, preview: contextPreview) }

    private struct ContextReviewRoute {
        let reference: ContextRef
        let time: Date
        let origin: HomePage
        let access: ContextEvidenceAccess
        let returnToFloating: Bool
    }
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
        enablesQuickControls || forcesFloatingBall
    }
    private var forcesFloatingBall: Bool {
        let arguments = ProcessInfo.processInfo.arguments
        return (session.isDemo || arguments.contains("--qa-snapshot-dir")) && arguments.contains("--floating-ball")
    }
    /// Today and the floating ball share one conversation.
    private var assistant: FloatingAssistant { FloatingAssistant.shared(session: session, media: media) }

    /// The window surface; `body` adds the routing handlers (split in two so the compiler can type-check it).
    private var surface: some View {
        ZStack(alignment: .top) {
            WindowBackdrop(tint: page == .timeline ? ambientTint : .accentColor)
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
            assistant.ai.showCitationInTimeline = openConversationEvidence
            if showMediaOnLaunch { openReviewLibrary() } else if showsSpecimen { page = .specimen }
        }
        .onAppear {
            if enablesFloatingBall { FloatingControl.shared.setVisible(floating || forcesFloatingBall, session: session, media: media) }
        }
        .background {
            DesktopTimelineVisibility(onChange: { windowVisible = $0 || QASnapshot.isActive })
                .frame(width: 0, height: 0).allowsHitTesting(false).accessibilityHidden(true)
        }
        .onChange(of: windowVisible && (page == .today || page == .timeline), initial: true) { _, readsActivities in
            session.setTimelineVisible(readsActivities)
        }
        .onChange(of: page) { _, destination in
            if destination != .timeline {
                searchFocused = false
                contextReview = nil
            }
            if destination != .aboutMe { showingContextProfile = false }
            if destination != .settings { contextSettingsRoute = nil }
        }
        .onReceive(NotificationCenter.default.publisher(for: ModelSettingsModel.configChanged)) { _ in
            if !session.isDemo { assistant.contextModels.reload() }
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
            .sheet(isPresented: Binding(get: { requestedAutomationRun != nil }, set: { if !$0 { requestedAutomationRun = nil } })) { // style-exempt: task workspace sheet
                AIWorkspaceSheet(title: L("技能运行记录")) { AutomationRunsView(requestedRun: requestedAutomationRun) }
            }
    }

    private var windowRoutes: some View {
        surface
        .onChange(of: assistant.mainWindowTarget, initial: true) { _, target in
            guard let target else { return }
            switch target {
            case .today: showToday()
            case .conversation: openConversation(nil)
            case .quickAction(let action): perform(action)
            }
            assistant.mainWindowTarget = nil
        }
        .onChange(of: todayNavigation.next, initial: true) { _, request in
            guard let request else { return }
            showToday()
            session.selectedDate = Date()
            todayFocus = request
            todayNavigation.next = nil
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidQuickAction)) { note in
            if note.object as? String == "settings" { page = .settings; raiseMainWindow(); return }
            if note.object as? String == "about-me" { showingContextProfile = false; page = .aboutMe; raiseMainWindow(); return }
            if let action = note.object as? QuickAction { perform(action) }
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidCaptureAllowedWindow)) { _ in
            if !session.isDemo { session.captureNow() }
        }
        .onReceive(NotificationCenter.default.publisher(for: AIFunctionSettingsView.open)) { _ in
            settingsTab = "ai-functions"; page = .settings
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidRunSkill)) { note in
            guard let id = note.object as? String, let skill = assistant.ai.skills.first(where: { $0.id == id }) else { return }
            FloatingControl.shared.openPanel()
            Task { await assistant.ai.runSkill(skill) }
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidAutomationRun)) { note in
            requestedAutomationRun = note.object as? String; settingsTab = "diagnostics"; page = .settings; raiseMainWindow()
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidOpenRecord)) { note in
            guard let id = note.object as? String else { return }
            Task {
                await assistant.ai.openRecord(id)
                actionError = assistant.ai.citationProblem
            }
        }
    }

    private var routedSurface: some View {
        windowRoutes
        .onReceive(NotificationCenter.default.publisher(for: .candidContextThread)) { note in
            openConversation(note.object as? AIConversation)
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidContextSettings)) { note in
            guard let route = note.object as? String else { return }
            openContextSettings(route)
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidContextEvidence)) { note in
            guard let record = note.object as? ContextEvidenceRecord else { return }
            openContextEvidence(record, returnToFloating: true)
            raiseMainWindow()
        }
        .onReceive(NotificationCenter.default.publisher(for: .candidActionError)) { actionError = $0.object as? String }
        .onReceive(NotificationCenter.default.publisher(for: .candidOpenDay)) { note in if let day = note.object as? Date { openReviewTimeline(at: day) } }
        .onReceive(NotificationCenter.default.publisher(for: .candidOpenSearch)) { note in if let text = note.object as? String { searchText = text; openReviewTimeline(keepingSearch: true) } }
        .onReceive(NotificationCenter.default.publisher(for: .candidNoteReference)) { note in
            quickNote.target = note.object as? String; showingNote = true
        }
        .popover(isPresented: $showingNote) { QuickNoteView(model: quickNote) { showingNote = false } }
        .onChange(of: session.selectedDate) { _, day in
            if let contextReview, !Calendar.current.isDate(day, inSameDayAs: contextReview.time) {
                self.contextReview = nil
            }
        }
        .onChange(of: session.isRecording) { _, value in WidgetPublisher.updateFlags(isRecording: value, isMicRecording: media.isRecording) }
        .onChange(of: media.isRecording) { _, value in WidgetPublisher.updateFlags(isRecording: session.isRecording, isMicRecording: value) }
    }

    private func handleQA(_ line: String) {
        if contextPreview.canDrive, line.hasPrefix("context scenario "),
           let scenario = ContextSamples.Scenario(rawValue: String(line.dropFirst("context scenario ".count))) {
            contextPreview.select(scenario)
            session.selectedDate = contextPreview.day
            aboutNavigation = ContextAboutNavigation()
            contextReview = nil
            showingContextProfile = false
            return
        }
        switch line {
        case "page today": showToday()
        case "page ai": openConversation(nil)
        case "menu next":
            if let next = SurfaceStatus.shared.glance?.next { todayNavigation.next = .init(item: next) }
        case "page review", "page timeline": openReviewTimeline()
        case "page about-me", "page about": showingContextProfile = false; page = .aboutMe
        case "page review-media", "page library": openReviewLibrary()
        case "page connections": page = .connections
        case "page settings": page = .settings
        case "page specimen": page = .specimen
        case "ball summon" where enablesFloatingBall:
            FloatingControl.shared.toggleFromShortcut(session: session, media: media)
        case "ball open" where (contextPreview.canDrive || ContextPreview.canDriveLive) && enablesFloatingBall: FloatingControl.shared.openPanel()
        case "ball close" where contextPreview.canDrive || ContextPreview.canDriveLive: FloatingControl.shared.closePanel()
        case "context review back" where contextPreview.canDrive || ContextPreview.canDriveLive: returnFromContextEvidence()
        case "context profile" where contextPreview.canDrive || ContextPreview.canDriveLive: openContextProfile()
        case "context about entry" where contextPreview.canDrive:
            openAboutEntry(ContextSamples.entryID)
        case _ where ContextPreview.canDriveLive && line.hasPrefix("context about entry "):
            openAboutEntry(String(line.dropFirst("context about entry ".count)))
        case "context status" where contextPreview.canDrive: snapshotContextStatus()
        case "context status" where ContextPreview.canDriveLive: snapshotLiveContextStatus()
        case "search": searchText = ""; openReviewTimeline()
        default:
            if line.hasPrefix("search ") {
                searchText = String(line.dropFirst(7))
                openReviewTimeline(keepingSearch: true)
            }
            if line.hasPrefix("conversation "), let id = UUID(uuidString: String(line.dropFirst("conversation ".count))),
               QASnapshot.isActive {
                openConversation(AIConversation(id: id))
            }
            if ContextPreview.canDriveLive, line.hasPrefix("context day "),
               let date = ContextDates.date(String(line.dropFirst("context day ".count))) {
                session.selectedDate = date
                openReviewTimeline()
            }
        }
    }

    private func snapshotContextStatus() {
        guard let samples = contextPreview.samples else { return }
        let route = String(describing: page)
        let isRecording = session.isRecording
        let organizationEnabled = OrganizationControl.shared.enabled
        let rawActivities = session.timelineEvents.count
        let rawReferenceVisible = session.timelineEvents.contains { $0.id == ContextSamples.rawRecordID }
        let openReference = contextReview?.reference.id
        Task {
            let loops = try? await samples.channel.read(.loops(owner: .me))
            let entries = try? await samples.channel.read(.aboutMe())
            let attention = try? await samples.channel.read(.attention)
            QASnapshot.writeContextStatus([
                "page": route, "recording": isRecording, "model_configured": samples.scenario.modelConfigured,
                "organization_enabled": organizationEnabled as Any? ?? NSNull(),
                "raw_activities": rawActivities, "raw_reference_visible": rawReferenceVisible,
                "open_reference": openReference as Any? ?? NSNull(),
                "open_loops": loops?.items.count as Any? ?? NSNull(),
                "entry_line": entries?.items.first?.line as Any? ?? NSNull(),
                "entry_audience": entries?.items.first?.audience.rawValue as Any? ?? NSNull(),
                "questions": attention?.items.count as Any? ?? NSNull()
            ])
        }
    }

    private func snapshotLiveContextStatus() {
        guard let source = contextSource else { return }
        let activePage = String(describing: page)
        let ref = contextReview?.reference
        let date = ContextDates.key(session.selectedDate)
        let ballOpen = assistant.expanded
        let mainConversationOpen = page == .conversation
        let conversation = assistant.ai.conversation
        Task {
            let entries = try? await source.channel.read(.aboutMe())
            let blocks = try? await source.channel.read(.dayBlocks(date))
            let prompts = try? await source.channel.readIfPublished(.attention)
            let referenceAvailable = if let ref { (try? await source.evidence.resolve(ref)) != nil } else { false }
            QASnapshot.writeContextStatus([
                "page": activePage, "qa_source": "core", "recording": session.isRecording,
                "model_configured": source.modelConfigured, "ball_open": ballOpen,
                "main_conversation_open": mainConversationOpen, "conversation_id": conversation.id.uuidString,
                "conversation_turns": conversation.messages.filter { $0.role == .user }.count,
                "blocks": blocks?.items.count as Any? ?? NSNull(), "entries": entries?.items.count as Any? ?? NSNull(),
                "prompts_available": prompts != nil, "reference_open": ref != nil, "reference_available": referenceAvailable,
                // The day's screen records as the timeline has them, and why the last read failed (a system message).
                "events": session.timelineEvents.count, "load_error": session.error.map { String($0.prefix(120)) } as Any? ?? NSNull()
            ])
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
                TodayHomeView(session: session, media: media, model: assistant.ai, source: contextSource,
                              visible: windowVisible, next: todayFocus, openTimeline: { openReviewTimeline(at: $0) },
                              openConversation: openConversation, openSettings: openContextSettings,
                              openEvidence: { openContextEvidence($0) })
                    .requiresCandidCore()
                    .transition(pageTransition)
            case .timeline:
                TimelineHomeView(session: session, media: media, ambientTint: $ambientTint, pendingJump: $pendingJump,
                                 search: $searchText, autofocus: !searchFocused, windowVisibility: windowVisible,
                                 openLibrary: openReviewLibrary, returnToToday: showToday,
                                 evidenceTime: contextReview?.time, evidencePreview: reviewEvidence,
                                 context: contextSource?.channel, revision: contextSource?.revision ?? 0)
                    .accessibilityIdentifier("candid.timeline")
                    .requiresCandidCore()
                    .transition(pageTransition)
            case .conversation:
                TodayConversationView(model: assistant.ai, day: session.selectedDate, back: dismissConversation)
                    .transition(pageTransition)
            case .review, .library:
                MediaWorkspaceView(store: media, showInTimeline: { openReviewTimeline(at: $0) },
                                   backToReview: { openReviewTimeline() })
                    .transition(pageTransition)
            case .aboutMe:
                aboutMe.requiresCandidCore().transition(pageTransition)
            case .connections:
                ConnectionsView(session: session, media: media,
                                open: { target in
                                    if target == .library { openReviewLibrary() } else { page = target }
                                })
                    .transition(pageTransition)
            case .settings:
                SettingsHomeView(session: session,
                                 media: media, initialRoute: contextSettingsRoute)
                    .transition(pageTransition)
            case .specimen:
                DesignSpecimenView()
                    .transition(pageTransition)
            }
        }
        .animation(Motion.spring, value: page)
    }

    @ViewBuilder private var aboutMe: some View {
        if let source = contextSource {
            Group {
                if showingContextProfile {
                    ContextCollaborationView(channel: source.channel, allowsInstallation: source.previewIdentity == nil,
                                             revision: source.revision) { showingContextProfile = false }
                } else {
                    ContextAboutView(channel: source.channel, evidence: source.evidence,
                                     modelConfigured: source.modelConfigured, revision: source.revision,
                                     showsLiveProgress: source.previewIdentity == nil, navigation: aboutNavigation,
                                     modelName: assistant.contextModels.taskModelLabel, openModel: { openContextSettings("ai") },
                                     openSources: { openContextSettings("capture") }, openReview: { record, _ in openContextEvidence(record) },
                                     openProfile: openContextProfile, openConversation: { openConversation(nil) })
                }
            }
            .padding(.top, 62)
        } else if session.isDemo {
            AboutMePlaceholder()
        } else {
            AboutMePlaceholder(loading: true)
        }
    }

    private func openAboutEntry(_ id: String) {
        aboutNavigation.expanded = id
        showingContextProfile = false
        page = .aboutMe
    }

    private func openContextProfile() {
        page = .aboutMe
        showingContextProfile = true
    }

    private var reviewEvidence: ContextReviewEvidenceView? {
        guard let route = contextReview else { return nil }
        return ContextReviewEvidenceView(ref: route.reference, evidence: route.access,
                                         returnToOrigin: returnFromContextEvidence)
    }

    private func openContextSettings(_ route: String) {
        contextSettingsRoute = route
        page = .settings
        raiseMainWindow()
    }

    private func openContextEvidence(_ record: ContextEvidenceRecord, returnToFloating: Bool = false) {
        guard let source = contextSource else { return }
        routeEvidence(record, access: source.evidence, returnToFloating: returnToFloating)
    }

    private func openConversationEvidence(_ record: ContextEvidenceRecord, _ access: ContextEvidenceAccess) {
        let returnToFloating = assistant.expanded
        FloatingControl.shared.closePanel()
        routeEvidence(record, access: access, returnToFloating: returnToFloating)
        raiseMainWindow()
    }

    private func routeEvidence(_ record: ContextEvidenceRecord, access: ContextEvidenceAccess,
                               returnToFloating: Bool = false) {
        let origin = page
        openReviewTimeline(at: record.time, retainingEvidence: true)
        contextReview = ContextReviewRoute(reference: record.ref, time: record.time, origin: origin, access: access,
                                           returnToFloating: returnToFloating)
    }

    private func returnFromContextEvidence() {
        guard let route = contextReview else { return }
        contextReview = nil
        page = route.origin
        if route.returnToFloating { FloatingControl.shared.openPanel() }
    }

    private var pageTransition: AnyTransition {
        .asymmetric(insertion: Motion.enter, removal: .identity)
    }

    // MARK: Chrome

    private var chrome: some View {
        HStack(spacing: 10) {
            Color.clear.frame(width: 70, height: 1) // traffic lights
            HomeNav(page: Binding(get: {
                if page == .conversation { return conversationOrigin == .aboutMe ? .aboutMe : .today }
                return page == .timeline ? .today : page
            },
                                  set: { if $0 == .today { showToday() } else { page = $0 } }))
            Spacer(minLength: 12)
            HStack(spacing: 8) {
                SearchCapsule(text: $searchText, focused: $searchFocused, onSearch: requestSearch) { openReviewTimeline(keepingSearch: true) }
                OrganizedUntilLabel(context: TimelineDayContext.shared)
                CaptureControls(session: session, media: media, openSettings: { settingsTab = "capture"; page = .settings })
                if showsSpecimen {
                    ChromeButton(systemImage: "swatchpalette", help: L("设计样张"), active: page == .specimen) { page = page == .specimen ? .today : .specimen }
                }
            }
        }
        .padding(.horizontal, 14)
        .frame(height: 52)
    }

    private func showToday() {
        contextReview = nil
        searchText = ""
        todayFocus = nil
        page = .today
    }

    /// The day timeline, at an exact moment when opened from a record.
    private func openReviewTimeline(at date: Date? = nil, retainingEvidence: Bool = false, keepingSearch: Bool = false) {
        if !retainingEvidence { contextReview = nil }
        if !keepingSearch { searchText = "" }
        if let date {
            if !Calendar.current.isDate(date, inSameDayAs: session.selectedDate) { session.selectedDate = date }
            pendingJump = date
        }
        page = .timeline
    }

    private func openConversation(_ conversation: AIConversation?) {
        let model = assistant.ai
        guard let conversation, conversation.id != model.conversation.id else {
            showConversation()
            return
        }
        guard !openingConversation, !model.turnRunning else { return }
        openingConversation = true
        Task {
            defer { openingConversation = false }
            let origin = page
            await model.open(conversation)
            if page == origin { showConversation() }
        }
    }

    private func showConversation() {
        if page != .conversation { conversationOrigin = page }
        FloatingControl.shared.closePanel()
        page = .conversation
        if !QASnapshot.isActive { raiseMainWindow() }
    }

    private func dismissConversation() {
        if conversationOrigin == .today { showToday() } else { page = conversationOrigin }
    }

    private func openReviewLibrary() {
        contextReview = nil
        searchFocused = false
        page = .review
    }

    private func requestSearch() {
        openReviewTimeline(keepingSearch: true)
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
            TextField(L("搜索"), text: Binding(get: { text }, set: { text = $0; onEdit() }))
                .opacity(focused || !text.isEmpty ? 1 : 0)
                .textFieldStyle(.plain).typography(.body)
                .focused($focused)
                .focusEffectDisabled()
                .accessibilityIdentifier("candid.search")
                .onSubmit(onEdit)
            if !text.isEmpty {
                Button { text = ""; onEdit() } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(.tertiary) }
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

/// 「整理到 16:40」 next to the capture controls: how far organizing has read today. Hidden until it has read something.
private struct OrganizedUntilLabel: View {
    let context: TimelineDayContext

    var body: some View {
        if context.date == ContextDates.key(Date()), let until = context.organizedUntil {
            Text(L("整理到 %@", until.clockText))
                .typography(.secondary, digits: true).foregroundStyle(.secondary)
                .help(L("整理已读到今天这个时刻；更晚的记录会在空闲时整理"))
        }
    }
}

import CandidLocalization
import SwiftUI

/// Today's agenda and conversation share one scroll surface and a bottom composer.
struct AIHomeView: View {
    @Binding var requestedSkill: String?
    @Binding var opensConversation: Bool
    @Binding var selectedDay: Date
    @ViewState private var model: AIPageModel
    @ViewState private var showingSkills: Bool
    @ViewState private var showingHistory: Bool
    @FocusState private var composerFocused: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var showInTimeline: ((Date) -> Void)?
    var todayContext: ContextTodayView?

    init(requestedSkill: Binding<String?> = .constant(nil),
         opensConversation: Binding<Bool> = .constant(false), selectedDay: Binding<Date> = .constant(Date()), model: AIPageModel,
         showInTimeline: ((Date) -> Void)? = nil, showingSkills: Bool = false, showingHistory: Bool = false,
         todayContext: ContextTodayView? = nil) {
        _requestedSkill = requestedSkill
        _opensConversation = opensConversation
        _selectedDay = selectedDay
        _model = ViewState(wrappedValue: model)
        _showingSkills = ViewState(initialValue: showingSkills)
        _showingHistory = ViewState(initialValue: showingHistory)
        self.showInTimeline = showInTimeline
        self.todayContext = todayContext
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            ScrollViewReader { reader in
                ScrollView {
                    VStack(alignment: .leading, spacing: Space.m) {
                        if let todayContext {
                            embeddedToday(todayContext)
                        } else {
                            header
                        }
                        if showingHistory { AIHistoryPanel(model: model) { showingHistory = false } }
                        if showingSkills { AISkillsPanel(model: model) { showingSkills = false } }
                        if todayContext == nil { AITodayColumn(model: model).padding(.top, Space.xs) }
                        AIChatTranscript(model: model)
                    }
                    .padding(.bottom, Space.s)
                }
                .scrollIndicators(.hidden)
                .onChange(of: opensConversation, initial: true) { _, requested in
                    guard requested else { return }
                    scrollToConversation(reader)
                    composerFocused = true
                    opensConversation = false
                }
                .onChange(of: model.conversation.messages.last?.id) { _, _ in scrollToConversation(reader) }
                .onChange(of: model.conversation.messages.last?.text) { _, _ in
                    if model.turnRunning { scrollToConversation(reader, animated: false) }
                }
                .onChange(of: model.context) { _, context in
                    if !context.isEmpty { composerFocused = true }
                }
            }
            AIChatComposer(model: model, selectedDay: $selectedDay, dateSelectedOnPage: todayContext != nil,
                           focused: $composerFocused)
        }
        .padding(.horizontal, Space.page).padding(.top, 62).padding(.bottom, Space.m)
        // Today's two columns (story and side) need the room; the conversation alone reads fine at this width too.
        .frame(maxWidth: todayContext == nil ? 820 : 1180, maxHeight: .infinity, alignment: .topLeading)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityIdentifier("candid.today")
        .onAppear { model.showInTimeline = showInTimeline }
        .task(id: TimelineService.shared.phase == .ready) { await model.refresh() }
        .onChange(of: model.pendingSkill?.id) { _, skill in
            if skill != nil { composerFocused = true }
        }
        .task(id: requestedSkill) {
            if let id = requestedSkill, let skill = model.skills.first(where: { $0.id == id }) {
                await model.runSkill(skill)
                if requestedSkill == id { requestedSkill = nil }
            }
        }
        .onChange(of: TimelineService.shared.dataVersion) { _, _ in Task { await model.refreshCore() } }
        .environment(\.openURL, OpenURLAction { url in
            ConversationEvidence.openLink(url, using: model) ? .handled : .systemAction
        })
    }

    private static let dateStyle = Date.FormatStyle()
        .month(.wide).day().weekday(.wide)
        .locale(Locale(identifier: Localization.language.rawValue))

    private var header: some View {
        HStack(alignment: .firstTextBaseline, spacing: Space.s) {
            Text(L("今天")).typography(.title).accessibilityAddTraits(.isHeader)
            Text(model.currentTime.formatted(Self.dateStyle))
                .typography(.secondary, digits: true).foregroundStyle(.secondary)
            Spacer(minLength: Space.xs)
            conversationMenu
        }
    }

    private func embeddedToday(_ view: ContextTodayView) -> some View {
        var view = view
        view.embedded = true
        view.headerAccessory = AnyView(conversationMenu)
        return view.id(view.previewIdentity)
    }

    private var conversationMenu: some View {
        MenuButton(title: L("对话")) {
            Button(L("新对话")) { Task { await model.newConversation(); composerFocused = true } }
                .disabled(model.turnRunning)
            Button(L("历史对话")) { showingHistory.toggle(); showingSkills = false }
            Button(L("技能")) { showingSkills.toggle(); showingHistory = false }
        }
    }

    private func scrollToConversation(_ reader: ScrollViewProxy, animated: Bool = true) {
        guard let last = model.conversation.messages.last else { return }
        withAnimation(animated && !reduceMotion ? Motion.spring : nil) { reader.scrollTo(last.id, anchor: .bottom) }
    }
}

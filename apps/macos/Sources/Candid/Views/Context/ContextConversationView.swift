import CandidLocalization
import SwiftUI

/// The main window reads and writes the floating assistant's active conversation.
struct ContextConversationView: View {
    @Bindable var model: AIPageModel
    let day: Date
    let dismiss: () -> Void
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            HStack(alignment: .firstTextBaseline) {
                Text(L("问 Candid")).typography(.title).accessibilityAddTraits(.isHeader)
                Spacer()
                QuietButton(title: L("返回"), action: dismiss).keyboardShortcut(.cancelAction)
            }
            transcript
            if let problem = model.citationProblem ?? model.agentProblem {
                InlineMessage(kind: .warning, text: problem)
            }
            composer
        }
        .padding(Space.page)
        .frame(maxWidth: 820, maxHeight: .infinity)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityIdentifier("candid.main-conversation")
        .onAppear { focused = true }
        .environment(\.openURL, OpenURLAction { url in
            ConversationEvidence.openLink(url, using: model) ? .handled : .systemAction
        })
    }

    private var transcript: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: Space.m) {
                    ForEach(model.conversation.messages) { message in
                        messageRow(message)
                    }
                    if model.turnRunning, let last = model.conversation.messages.last, last.text.isEmpty {
                        Text(model.liveCall.map { PiToolResult.live($0.tool, arguments: $0.arguments) } ?? L("正在想…"))
                            .typography(.secondary).foregroundStyle(.secondary)
                    }
                    Color.clear.frame(height: 1).id("conversation-end").accessibilityHidden(true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .onChange(of: model.conversation.messages.last?.id, initial: true) { _, _ in
                proxy.scrollTo("conversation-end", anchor: .bottom)
            }
        }
    }

    @ViewBuilder private func messageRow(_ message: AIChatMessage) -> some View {
        switch message.role {
        case .user:
            InlinePanel {
                Text(message.text).typography(.body).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        case .assistant:
            if !message.text.isEmpty {
                AIReplyView(text: AIMarkdown.citations(message.replyMarkdown, label: model.recordLabel))
            }
        case .note:
            InlineMessage(kind: .note, text: message.text)
        }
    }

    private var composer: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            if let skill = model.pendingSkill {
                QuietButton(title: skill.title + " ×") { model.pendingSkill = nil }
            }
            ForEach(model.context) { item in
                QuietButton(title: item.chip + " ×") { model.removeContext(item) }
            }
            ForEach(model.mentions, id: \.eventID) { reference in
                QuietButton(title: reference.label) { model.pickMention(reference) }
            }
            HStack(spacing: Space.s) {
                TextField(L("问 Candid…"), text: $model.draft)
                    .textFieldStyle(.plain).typography(.body)
                    .focused($focused)
                    .onChange(of: model.draft) { model.draftChanged() }
                    .onSubmit(send)
                    .padding(Space.s)
                    .fieldSurface(focused: focused)
                    .accessibilityIdentifier("candid.main-conversation.input")
                if model.turnRunning {
                    QuietButton(title: L("停止")) { model.stopTurn() }
                } else {
                    PrimaryButton(title: L("发送"), action: send)
                        .disabled(model.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && model.context.isEmpty && model.pendingSkill == nil)
                }
            }
        }
    }

    private func send() {
        Task { await model.send(in: .day(day)) }
    }
}

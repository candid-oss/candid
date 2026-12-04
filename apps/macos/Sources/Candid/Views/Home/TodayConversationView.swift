import AIProviders
import CandidLocalization
import SwiftUI

/// The main-window continuation of the conversation shared with the floating panel.
struct TodayConversationView: View {
    let model: AIPageModel
    let day: Date
    let back: () -> Void
    @ViewState private var selectedDay = Date()
    @FocusState private var composerFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            HStack(spacing: Space.s) {
                ChromeButton(systemImage: "chevron.backward", help: L("返回"), action: back)
                Text(model.conversation.title).typography(.title).lineLimit(1)
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                ChipButton(title: L("新对话"), systemImage: "plus") {
                    Task { if await model.newConversation() { composerFocused = true } }
                }
                .disabled(model.turnRunning)
            }
            ScrollViewReader { proxy in
                ScrollView {
                    AIChatTranscript(model: model).padding(.vertical, Space.s)
                }
                .onChange(of: model.conversation.messages.last?.id, initial: true) { _, _ in scrollToLast(proxy) }
                .onChange(of: model.conversation.messages.last?.text) { _, _ in
                    if model.turnRunning { scrollToLast(proxy) }
                }
            }
            AIChatComposer(model: model, selectedDay: $selectedDay, focused: $composerFocused)
        }
        .padding(.horizontal, Space.page).padding(.top, 62).padding(.bottom, Space.m)
        .frame(maxWidth: 820, maxHeight: .infinity, alignment: .topLeading)
        .frame(maxWidth: .infinity)
        .onAppear { selectedDay = day; composerFocused = true }
        .task(id: TimelineService.shared.channel?.socketPath) { await model.refreshCore() }
        .environment(\.openURL, OpenURLAction { url in
            ConversationEvidence.openLink(url, using: model) ? .handled : .systemAction
        })
        .accessibilityIdentifier("candid.today.conversation")
    }

    private func scrollToLast(_ proxy: ScrollViewProxy) {
        if let last = model.conversation.messages.last?.id { proxy.scrollTo(last, anchor: .bottom) }
    }
}

/// Conversation messages, including proposals and linked evidence.
struct AIChatTranscript: View {
    @Bindable var model: AIPageModel

    var body: some View {
        LazyVStack(alignment: .leading, spacing: Space.m) {
            ForEach(model.conversation.messages) { message in
                AIMessageView(model: model, message: message, live: model.turnRunning && message.id == model.conversation.messages.last?.id)
                    .id(message.id)
            }
        }
    }
}

/// The input remains visible while the user reads the agenda or conversation.
struct AIChatComposer: View {
    @Bindable var model: AIPageModel
    @Binding var selectedDay: Date
    @FocusState.Binding var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            if !model.context.isEmpty { contextRow }
            if let problem = model.citationProblem ?? model.agentProblem { InlineMessage(kind: .warning, text: problem) }
            composer
        }
    }

    private var contextRow: some View {
        HStack(spacing: Space.xxs) {
            Text(L("上下文")).typography(.caption).foregroundStyle(.tertiary)
            ForEach(model.context) { item in
                HStack(spacing: 3) {
                    Text(item.chip).typography(.caption, .medium).lineLimit(1)
                    Button { model.removeContext(item) } label: { Image(systemName: "xmark").typography(.caption, .bold).foregroundStyle(.secondary) }
                        .buttonStyle(.plain).accessibilityLabel(L("移除上下文 %@", item.title))
                }
                .padding(.horizontal, Space.xs).frame(height: ControlHeight.chip)
                .background(Capsule().fill(Surface.fill.color))
            }
            Spacer(minLength: 0)
        }
    }

    private var composer: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            if !model.mentions.isEmpty {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(model.mentions, id: \.eventID) { ref in
                        Button { model.pickMention(ref) } label: {
                            HStack(spacing: Space.xs) {
                                Image(systemName: "plus.circle.fill").foregroundStyle(Palette.accent).accessibilityHidden(true)
                                Text(ref.label).typography(.secondary, .medium).foregroundStyle(Palette.accent)
                                Text(ref.title ?? "").typography(.secondary).foregroundStyle(.secondary).lineLimit(1)
                                Spacer(minLength: 0)
                            }
                            .padding(.horizontal, Space.xs).frame(height: ControlHeight.field)
                            .background(RoundedRectangle(cornerRadius: Radius.small, style: .continuous).fill(Surface.wash.color))
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain).padding(.bottom, 2)
                    }
                }
                .transition(Motion.unfold)
            }
            if let skill = model.pendingSkill {
                HStack(spacing: Space.xxs) {
                    Tag(text: L("技能 · ") + skill.title, tint: Palette.accent)
                    if let input = skill.input { Text(input).typography(.caption).foregroundStyle(.secondary) }
                    Spacer(minLength: 0)
                    ChipButton(title: L("不用技能"), systemImage: "xmark") { model.pendingSkill = nil }
                }
            }
            TextField(L("问 Candid…"), text: $model.draft, axis: .vertical)
                .textFieldStyle(.plain).typography(.body).lineLimit(1...4)
                .accessibilityIdentifier("candid.today.composer")
                .help(L("输入 @ 引用一条记录"))
                .focused($focused)
                .focusEffectDisabled()
                .onSubmit { send() }
                .onChange(of: model.draft) { _, _ in model.draftChanged() }
            HStack(spacing: Space.xxs) {
                if model.pendingSkill == nil { questionDate }
                Spacer(minLength: Space.xs)
                if model.turnRunning {
                    RunButton(title: L("发送"), runningTitle: model.liveCall.map { PiToolResult.live($0.tool, arguments: $0.arguments) } ?? L("正在回答…"),
                              running: true, start: {}, cancel: { model.cancelRun() })
                } else {
                    PrimaryButton(title: L("发送"), action: send)
                        .disabled(model.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && model.context.isEmpty)
                }
            }
        }
        .padding(Space.s)
        .fieldSurface(focused: focused, radius: Radius.large)
    }

    private var questionDate: some View {
        HStack(spacing: Space.xxs) {
            Text(L("问这一天")).typography(.caption).foregroundStyle(.secondary)
            DatePicker(L("提问日期"), selection: $selectedDay, displayedComponents: .date)
                .labelsHidden().accessibilityLabel(L("提问日期"))
        }
        .environment(\.locale, Locale(identifier: Localization.language.rawValue))
    }

    private func send() {
        let scope = ConversationContext.day(selectedDay)
        Task { await model.send(in: scope) }
    }

}

/// The AI gradient mark beside Pi's answers.
struct AIMark: View {
    var body: some View {
        Image(systemName: "sparkle").typography(.secondary, .semibold).foregroundStyle(Palette.ai).accessibilityHidden(true)
    }
}

struct AIMessageView: View {
    @Bindable var model: AIPageModel
    let message: AIChatMessage
    let live: Bool

    var body: some View {
        switch message.role {
        case .user:
            VStack(alignment: .trailing, spacing: Space.xxs) {
                if !message.context.isEmpty {
                    HStack(spacing: Space.xxs) { ForEach(message.context) { Tag(text: $0.chip) } }
                }
                Text(message.text).typography(.body).textSelection(.enabled)
                    .padding(.horizontal, Space.s).padding(.vertical, Space.xs)
                    .background(UnevenRoundedRectangle(topLeadingRadius: Radius.large, bottomLeadingRadius: Radius.large,
                                                       bottomTrailingRadius: 4, topTrailingRadius: Radius.large, style: .continuous)
                        .fill(Palette.accent.opacity(0.13)))
            }
            .frame(maxWidth: .infinity, alignment: .trailing)
            .padding(.leading, Space.xxl)
        case .note:
            InlineMessage(kind: .warning, text: message.text)
        case .assistant:
            HStack(alignment: .top, spacing: Space.xs) {
                AIMark().padding(.top, 3)
                VStack(alignment: .leading, spacing: Space.xs) {
                    if let call = model.liveCall, live {
                        HStack(spacing: Space.xs) {
                            ProgressView().controlSize(.mini)
                            Text(PiToolResult.live(call.tool, arguments: call.arguments)).typography(.secondary).foregroundStyle(.secondary)
                        }
                        .transition(.opacity)
                    } else if message.text.isEmpty && live {
                        HStack(spacing: Space.xs) { ProgressView().controlSize(.mini); Text(L("正在想…")).typography(.secondary).foregroundStyle(.secondary) }
                    }
                    if !message.replyMarkdown.isEmpty {
                        AIMarkdownView(text: message.replyMarkdown, label: model.recordLabel)
                    }
                    ForEach(message.actions) { action in AIActionCard(model: model, action: action) }
                    if message.stopped == true { Text(L("已停止")).typography(.caption).foregroundStyle(.tertiary) }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.trailing, Space.xl)
        }
    }

}

/// Pi's Markdown: headings, paragraphs, lists, quotes, code blocks, tables and rules; record citations as chips.
struct AIMarkdownView: View {
    let text: String
    let label: (String) -> String

    var body: some View {
        let blocks = AIMarkdown.blocks(AIMarkdown.citations(text, label: label))
        VStack(alignment: .leading, spacing: Space.xs) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in view(block) }
        }
        .textSelection(.enabled)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func inline(_ s: String) -> Text { Text(Self.styled(s)) }

    /// Inline Markdown with chip links tinted (Text cannot hold views, so a chip is a tinted, shaded link run).
    static func styled(_ s: String) -> AttributedString {
        var a = AIMarkdown.inline(s)
        for run in a.runs where run.link?.scheme == AIMarkdown.recordScheme {
            a[run.range].foregroundColor = Palette.accent
            a[run.range].backgroundColor = Palette.accent.opacity(0.1)
        }
        return a
    }

    @ViewBuilder private func view(_ block: AIMarkdownBlock) -> some View {
        switch block {
        case .heading(let level, let t):
            inline(t).typography(level <= 2 ? .section : .headline).padding(.top, Space.xxs)
        case .paragraph(let t):
            inline(t).typography(.body)
        case .listItem(let marker, let depth, let t):
            HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                Text(marker).typography(.body, digits: true).foregroundStyle(.secondary).frame(minWidth: 14, alignment: .trailing)
                inline(t).typography(.body)
            }
            .padding(.leading, CGFloat(depth) * Space.m)
        case .quote(let t):
            HStack(spacing: Space.xs) {
                Capsule().fill(Surface.selected.color).frame(width: 3)
                inline(t).typography(.body).foregroundStyle(.secondary)
            }
        case .code(_, let t):
            ScrollView(.horizontal, showsIndicators: false) {
                Text(t).typography(.secondary).monospaced().padding(Space.s)
            }
            .background(RoundedRectangle(cornerRadius: Radius.small, style: .continuous).fill(Surface.fill.color))
        case .table(let rows):
            Grid(alignment: .leading, horizontalSpacing: Space.s, verticalSpacing: Space.xxs) {
                ForEach(Array(rows.enumerated()), id: \.offset) { r, row in
                    GridRow { ForEach(Array(row.enumerated()), id: \.offset) { _, cell in inline(cell).typography(.secondary, r == 0 ? .semibold : nil) } }
                    if r == 0 { HairlineDivider() }
                }
            }
        case .rule:
            HairlineDivider()
        }
    }
}


/// Writes and proposals are still handled by the shared model, with its existing approval check.
private struct AIActionCard: View {
    let model: AIPageModel
    let action: AIChatAction

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            Text(action.summary).typography(.body).fixedSize(horizontal: false, vertical: true)
            if let proposal = model.proposal(action.id), proposal.status == "pending" || proposal.status == "failed" {
                HStack {
                    QuietButton(title: L("批准"), emphasized: true) { Task { await model.approve(proposal) } }
                    QuietButton(title: L("拒绝")) { Task { await model.reject(proposal) } }
                }
                .disabled(model.working.contains("proposal:" + proposal.id))
                if let problem = model.problems["proposal:" + proposal.id] {
                    InlineMessage(kind: .error, text: problem)
                }
            } else if action.kind == .write && action.status == "done" {
                QuietButton(title: L("撤销")) { Task { await model.undo(action) } }
                    .disabled(model.working.contains("write:" + action.id))
                if let problem = model.problems["write:" + action.id] {
                    InlineMessage(kind: .error, text: problem)
                }
            } else if action.status == "undone" {
                Text(L("已撤销")).typography(.secondary).foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(Space.s)
        .panelSurface()
    }
}

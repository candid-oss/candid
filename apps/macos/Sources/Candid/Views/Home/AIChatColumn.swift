import AIProviders
import CandidLocalization
import SwiftUI

/// Conversation messages, including proposals and linked evidence.
struct AIChatTranscript: View {
    @Bindable var model: AIPageModel

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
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
    let dateSelectedOnPage: Bool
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
        Group {
            if dateSelectedOnPage {
                let date = selectedDay.formatted(.dateTime.year().month().day().locale(Locale(identifier: Localization.language.rawValue)))
                Text(L("问 %@ 的记录", date)).typography(.caption).foregroundStyle(.secondary)
            } else {
                HStack(spacing: Space.xxs) {
                    Text(L("问这一天")).typography(.caption).foregroundStyle(.secondary)
                    DatePicker(L("提问日期"), selection: $selectedDay, displayedComponents: .date)
                        .labelsHidden().accessibilityLabel(L("提问日期"))
                }
                .environment(\.locale, Locale(identifier: Localization.language.rawValue))
            }
        }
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
    @ViewState private var stepsOpen = false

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
                    steps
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

    @ViewBuilder private var steps: some View {
        if let summary = message.stepsSummary {
            VStack(alignment: .leading, spacing: Space.xxs) {
                Button { withAnimation(Motion.snappy) { stepsOpen.toggle() } } label: {
                    HStack(spacing: 3) {
                        Text(summary).typography(.caption).lineLimit(1)
                        if !(message.calls ?? []).isEmpty { Image(systemName: stepsOpen ? "chevron.up" : "chevron.down").typography(.caption) }
                    }
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, Space.xs).frame(height: ControlHeight.chip)
                    .background(Capsule().fill(Surface.fill.color)).contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(summary + (stepsOpen ? L("，收起") : L("，展开每次调用")))
                if stepsOpen {
                    VStack(alignment: .leading, spacing: Space.xxs) {
                        ForEach(message.calls ?? []) { call in
                            HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                                Image(systemName: call.state == .failed ? "xmark.circle" : call.state == .running ? "circle.dotted" : "checkmark.circle")
                                    .typography(.caption).foregroundStyle(call.state == .failed ? Palette.warning : .secondary)
                                Text(PiToolResult.step(call.tool)).typography(.caption, .semibold)
                                Text(call.arguments == "{}" ? "" : call.arguments).typography(.caption).monospaced().foregroundStyle(.secondary).lineLimit(2)
                                Spacer(minLength: 0)
                                if let outcome = call.outcome { Text(outcome).typography(.caption).foregroundStyle(.tertiary).lineLimit(1) }
                            }
                        }
                    }
                    .padding(Space.xs)
                    .background(RoundedRectangle(cornerRadius: Radius.small, style: .continuous).fill(Surface.wash.color))
                    .transition(Motion.unfold)
                }
            }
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

/// A write (done, 撤销) or a proposal (拒绝 / 批准) under Pi's answer, as in mockup ④.
struct AIActionCard: View {
    @Bindable var model: AIPageModel
    let action: AIChatAction

    var body: some View {
        Group {
            if action.kind == .proposal, let proposal = model.proposal(action.id) {
                ProposalRow(model: model, proposal: proposal, compact: true)
            } else if action.kind == .proposal {
                row(symbol: "exclamationmark", tint: Palette.warning, text: action.summary, trailing: Tag(text: label(action.status)))
            } else {
                let key = "write:" + action.id
                VStack(alignment: .leading, spacing: Space.xxs) {
                    row(symbol: action.status == "undone" ? "arrow.uturn.backward" : "checkmark", tint: action.status == "undone" ? .secondary : Palette.success,
                        text: action.summary,
                        trailing: HStack(spacing: Space.xxs) {
                            Text(action.status == "undone" ? L("已撤销") : L("本库 · 已完成")).typography(.caption).foregroundStyle(.tertiary)
                            if action.status == "done" { ChipButton(title: L("撤销"), systemImage: "arrow.uturn.backward") { Task { await model.undo(action) } }.disabled(model.working.contains(key)) }
                        })
                    if let problem = model.problems[key] { InlineMessage(kind: .error, text: problem) }
                }
            }
        }
        .padding(.horizontal, Space.s).padding(.vertical, Space.xs)
        .frame(maxWidth: .infinity, alignment: .leading)
        .panelSurface(radius: Radius.medium)
        .overlay {
            if action.kind == .proposal && ["pending", "failed"].contains(model.proposal(action.id)?.status ?? action.status) {
                RoundedRectangle(cornerRadius: Radius.medium, style: .continuous).strokeBorder(Palette.warning.opacity(0.4), lineWidth: 1)
            }
        }
    }

    private func label(_ status: String) -> String {
        ["pending": L("等你批准"), "approved": L("正在执行"), "executed": L("已完成"), "failed": L("失败"), "rejected": L("已拒绝")][status] ?? status
    }

    private func row(symbol: String, tint: Color, text: String, trailing: some View) -> some View {
        HStack(spacing: Space.xs) {
            AIActionIcon(symbol: symbol, tint: tint)
            Text(text).typography(.body).lineLimit(2)
            Spacer(minLength: Space.xs)
            trailing
        }
    }
}

/// The small tinted square in front of an action card.
struct AIActionIcon: View {
    let symbol: String
    let tint: Color
    var body: some View {
        Image(systemName: symbol).typography(.caption, .bold).foregroundStyle(tint)
            .frame(width: 22, height: 22)
            .background(RoundedRectangle(cornerRadius: Radius.small, style: .continuous).fill(tint.opacity(0.15)))
            .accessibilityHidden(true)
    }
}

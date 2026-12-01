import AppKit
import CandidLocalization
import SwiftUI

// What the floating ball and its panel draw. Window handling and mouse input live in FloatingControl.swift.

extension FloatingBallState {
    var title: String {
        switch self {
        case .recording: L("正在记录")
        case .recordingAudio: L("正在录音")
        case .paused: L("已暂停")
        case .problem: L("需要处理")
        }
    }
}

// MARK: Ball

struct FloatingBallView: View {
    let assistant: FloatingAssistant

    var body: some View {
        let state = assistant.state
        let phase = assistant.voice.phase
        let mark = CandidMark.state(recordingScreen: assistant.screenRecording, recordingAudio: assistant.audioRecording,
                                   alerting: state.problem != nil || assistant.pendingCount > 0 || phase.hasError)
        let captureTitle = assistant.audioRecording ? FloatingBallState.recordingAudio.title : state.title
        let status = phase.statusText ?? captureTitle
        Group {
            switch phase {
            case .listening:
                VoiceBars(levels: Array(assistant.voice.levels.suffix(5)), height: 15)
            case .transcribing:
                ProgressView().controlSize(.small)
            default:
                Image(nsImage: CandidMark.menuBarImage(mark))
                    .resizable().frame(width: 20, height: 20)
            }
        }
        .frame(width: FloatingControl.ballSize, height: FloatingControl.ballSize)
        .floatingSurface(radius: Radius.large, castsShadow: false)
        .frame(width: FloatingControl.windowSize, height: FloatingControl.windowSize)
        .help(state.problem ?? (assistant.voiceEnabled ? L("Candid：点按打开，按住说话") : L("Candid：点按打开")))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(L("Candid 悬浮球，%@", status) + (assistant.pendingCount > 0 ? L("，%@ 条待确认", String(assistant.pendingCount)) : ""))
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { FloatingControl.shared.togglePanel() }
        .visualStyleFromSettings()
    }
}

private extension VoiceInputController.Phase {
    var hasError: Bool {
        if case .failed = self { return true }
        return false
    }
    var statusText: String? {
        switch self {
        case .idle: nil
        case .listening: L("正在听")
        case .transcribing: L("正在识别…")
        case .failed: L("语音识别失败")
        }
    }
}

/// The level while speaking: bars, newest on the right.
struct VoiceBars: View {
    let levels: [Float]
    var height: CGFloat = 22
    var body: some View {
        HStack(alignment: .center, spacing: 2) {
            ForEach(Array(levels.enumerated()), id: \.offset) { _, level in
                Capsule().fill(Palette.accent)
                    .frame(width: 3, height: max(3, CGFloat(level) * height))
            }
        }
        .frame(height: height)
        .animation(.linear(duration: 0.08), value: levels)
        .accessibilityHidden(true)
    }
}

// MARK: Panel

struct FloatingPanelView: View {
    @Bindable var assistant: FloatingAssistant
    let resized: (CGFloat) -> Void
    @FocusState private var focused: Bool
    @ViewState private var detailHeight: CGFloat = 0

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            header
            if !assistant.showingSettings { input }
            if hasDetails { details }
        }
        .padding(Space.m)
        .frame(width: FloatingControl.panelWidth, alignment: .topLeading)
        .fixedSize(horizontal: false, vertical: true)
        .floatingSurface(castsShadow: false)
        .background(GeometryReader { geometry in Color.clear.preference(key: FloatingPanelHeight.self, value: geometry.size.height) })
        .onPreferenceChange(FloatingPanelHeight.self) { resized($0) }
        .frame(maxHeight: .infinity, alignment: .top)
        .onChange(of: assistant.focusRequest) { _, _ in focused = true }
        .onChange(of: assistant.showingSettings) { _, showing in if !showing { focused = true } }
        .onAppear { focused = true }
    }

    private var hasDetails: Bool {
        assistant.showingSettings || assistant.exchange != nil || assistant.pendingCount > 0
            || !assistant.problems.isEmpty || assistant.notice != nil
    }

    private var details: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Space.s) {
                if assistant.showingSettings {
                    FloatingSettingsView(voice: assistant.voice) { assistant.showingSettings = false }
                } else {
                    ForEach(assistant.problems.prefix(2), id: \.self) { InlineMessage(kind: .warning, text: $0) }
                    if let exchange = assistant.exchange { answer(exchange.question, exchange.answer) }
                    if assistant.pendingCount > 0 { pending }
                    if let notice = assistant.notice { InlineMessage(kind: .note, text: notice) }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { detailHeight = $0 }
        }
        .frame(height: min(detailHeight, FloatingControl.detailHeightLimit))
    }

    // MARK: Header

    private var header: some View {
        let audio = assistant.audioRecording
        let recording = assistant.screenRecording
        return HStack(spacing: Space.xs) {
            Image(systemName: audio ? "waveform" : recording ? "record.circle.fill" : "pause.fill")
                .typography(.caption, .semibold).foregroundStyle(audio || recording ? Palette.recording : .secondary)
                .accessibilityHidden(true)
            Text(audio ? L("正在录音") : recording ? L("正在记录") : L("已暂停"))
                .typography(.secondary, .medium)
            if audio, let clock = assistant.media.recordingClock {
                Text(clock).typography(.secondary, digits: true).foregroundStyle(.secondary)
            }
            QuietButton(title: recording ? L("暂停记录") : L("开始记录")) { assistant.toggleRecording() }
                .disabled(assistant.session.isDemo)
            Spacer(minLength: 0)
            actions
            ChromeButton(systemImage: "xmark", help: L("收起")) { FloatingControl.shared.closePanel() }
                .keyboardShortcut(.cancelAction)
        }
    }

    private var actions: some View {
        ChromeMenu(systemImage: "ellipsis", help: L("更多")) {
            Button {
                if assistant.draftFromVoice { Task { await assistant.saveNote() } } else { assistant.quick(.note) }
            } label: { Label(L("记一笔"), systemImage: "square.and.pencil") }
            Button { assistant.compose() } label: { Label(L("帮我写"), systemImage: "pencil.line") }
            Button { assistant.quick(.search) } label: { Label(L("搜索"), systemImage: "magnifyingglass") }
            Divider() // style-exempt: system menu separator
            Button {
                Task {
                    if assistant.media.isRecording { await assistant.media.stopRecording() }
                    else { await assistant.media.startRecording() }
                }
            } label: {
                Label(assistant.audioRecording ? L("停止录音") : L("开始录音"),
                      systemImage: assistant.audioRecording ? "stop.fill" : "waveform")
            }
            .disabled(assistant.session.isDemo || assistant.media.recordingFinishing
                      || (!assistant.media.isRecording && !assistant.media.canCapture))
            Button { assistant.showingSettings.toggle() } label: { Label(L("悬浮球设置"), systemImage: "gearshape") }
        }
    }

    // MARK: Input

    @ViewBuilder private var input: some View {
        let voice = assistant.voice
        HStack(alignment: .bottom, spacing: Space.xxs) {
            switch voice.phase {
            case .listening:
                HStack(alignment: .center, spacing: Space.xs) {
                    VoiceBars(levels: Array(voice.levels.suffix(6)), height: 18)
                    VStack(alignment: .leading, spacing: Space.xxs) {
                        Text(voice.phase.statusText ?? "").typography(.secondary, .semibold)
                        if !voice.partial.isEmpty { Text(voice.partial).typography(.body).lineLimit(4) }
                    }
                    Spacer(minLength: 0)
                }
                .frame(minHeight: ControlHeight.field)
                ChromeButton(systemImage: "stop.fill", help: L("结束说话"), active: true) { assistant.endVoice() }
                    .disabled(assistant.session.isDemo)
            case .transcribing:
                HStack(spacing: Space.xs) {
                    ProgressView().controlSize(.small)
                    Text(voice.phase.statusText ?? "").typography(.body).foregroundStyle(.secondary)
                    Spacer(minLength: 0)
                }
                .frame(minHeight: ControlHeight.field)
            default:
                let prompt = L("问 Candid…")
                TextField("", text: $assistant.draft, axis: .vertical)
                    .textFieldStyle(.plain).typography(.body).lineLimit(1...5)
                    .focused($focused).focusEffectDisabled()
                    .accessibilityLabel(prompt)
                    .accessibilityIdentifier("candid.floating.composer")
                    .padding(.vertical, Space.xs)
                    .overlay(alignment: .leading) {
                        if assistant.draft.isEmpty {
                            Text(prompt).typography(.body).foregroundStyle(Palette.inputPrompt)
                                .padding(.leading, 2)
                                .allowsHitTesting(false).accessibilityHidden(true)
                        }
                    }
                    .onSubmit { Task { await assistant.ask() } }
                    .onChange(of: assistant.draft) { _, value in if value.isEmpty { assistant.draftFromVoice = false } }
                if assistant.voiceEnabled {
                    ChromeButton(systemImage: "mic", help: L("开始听写")) { assistant.beginVoice() }
                        .disabled(assistant.session.isDemo)
                }
                if !assistant.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    ChromeButton(systemImage: "arrow.up", help: L("发送（回车）"), prominent: true) {
                        Task { await assistant.ask() }
                    }
                    .disabled(assistant.ai.turnRunning)
                }
            }
        }
        .padding(.leading, Space.s).padding(.trailing, Space.xxs)
        .padding(.vertical, Space.xxs)
        .fieldSurface(focused: focused && !voice.isActive, radius: Radius.medium)
        if case .failed(let why) = voice.phase {
            HStack(alignment: .top, spacing: Space.xs) {
                InlineMessage(kind: .error, text: why)
                Spacer(minLength: 0)
                QuietButton(title: L("知道了")) { voice.dismissError(); focused = true }.fixedSize()
            }
        }
    }

    // MARK: Answer

    private func answer(_ question: AIChatMessage, _ reply: AIChatMessage?) -> some View {
        let ai = assistant.ai
        let running = ai.turnRunning && reply == ai.conversation.messages.last
        return VStack(alignment: .leading, spacing: Space.xs) {
            Text(question.text).typography(.secondary, .medium).foregroundStyle(.secondary).lineLimit(2)
            if let reply, !reply.text.isEmpty {
                Text(AIMarkdown.inline(AIMarkdown.citations(reply.text, label: ai.recordLabel)))
                    .typography(.body).foregroundStyle(reply.role == .note ? Palette.danger : .primary)
                    .lineLimit(12).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            } else if ai.turnRunning {
                HStack(spacing: Space.xs) {
                    ProgressView().controlSize(.small)
                    Text(ai.liveCall.map { PiToolResult.live($0.tool, arguments: $0.arguments) } ?? L("正在想…"))
                        .typography(.secondary).foregroundStyle(.secondary)
                }
            }
            HStack(spacing: Space.xxs) {
                if running || (reply == nil && ai.turnRunning) { QuietButton(title: L("停止")) { assistant.stopAnswer() } }
                Spacer(minLength: 0)
                QuietButton(title: L("在今天继续"), emphasized: true) { assistant.continueInAI() }
            }
        }
        .padding(Space.s)
        .background(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous).fill(Surface.wash.color))
    }

    // MARK: Pending

    private var pending: some View {
        let ai = assistant.ai
        let items = Array(ai.items.prefix(3))
        let proposals = Array(assistant.proposals.prefix(max(0, 3 - items.count)))
        return VStack(alignment: .leading, spacing: Space.xs) {
            HStack {
                Text(L("待确认 %@", String(assistant.pendingCount))).typography(.secondary, .semibold)
                Spacer()
                if assistant.pendingCount > items.count + proposals.count {
                    QuietButton(title: L("全部")) { assistant.openToday() }
                }
            }
            ForEach(items) { item in
                PendingRow(symbol: item.isEvent ? "calendar" : "checklist", title: item.title, detail: item.origin,
                           confirm: item.isEvent ? L("加到日历") : L("加到提醒"), working: ai.working.contains("item:" + item.id),
                           problem: ai.problems["item:" + item.id],
                           onConfirm: { Task { await ai.add(item) } }, onIgnore: { Task { await ai.ignore(item) } })
            }
            ForEach(proposals) { proposal in
                PendingRow(symbol: proposal.kind.contains("calendar") ? "calendar" : "checklist", title: proposal.title, detail: proposal.what,
                           confirm: L("批准"), working: ai.working.contains("proposal:" + proposal.id),
                           problem: ai.problems["proposal:" + proposal.id],
                           onConfirm: { Task { await ai.approve(proposal) } }, onIgnore: { Task { await ai.reject(proposal) } })
            }
        }
    }

}

private struct PendingRow: View {
    let symbol: String
    let title: String
    let detail: String
    let confirm: String
    let working: Bool
    let problem: String?
    let onConfirm: () -> Void
    let onIgnore: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xxs) {
            HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                Image(systemName: symbol).typography(.secondary).foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 1) {
                    Text(title).typography(.body).lineLimit(2)
                    if !detail.isEmpty { Text(detail).typography(.caption).foregroundStyle(.secondary).lineLimit(1) }
                }
                Spacer(minLength: Space.xxs)
                if working {
                    ProgressView().controlSize(.small)
                } else {
                    QuietButton(title: L("忽略"), action: onIgnore)
                    QuietButton(title: confirm, emphasized: true, action: onConfirm)
                }
            }
            if let problem { InlineMessage(kind: .error, text: problem) }
        }
    }
}

private struct FloatingPanelHeight: PreferenceKey {
    static let defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) { value = max(value, nextValue()) }
}

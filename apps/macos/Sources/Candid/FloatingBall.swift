import AppKit
import CandidLocalization
import SwiftUI

// What the floating ball and its panel draw (owner's pick B, 「会伸长的胶囊」, docs/specs/design-system.md#floating-ball). Window
// handling and mouse input live in FloatingControl.swift.

// MARK: Ball

/// A quiet 48 pt ball; when something is happening it stretches inward into a capsule that says it: the recording
/// time, the words being spoken, 「录这场会？」, or the one problem. The ball itself stays at the end as the knob.
struct FloatingBallView: View {
    let assistant: FloatingAssistant
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        content
            .frame(width: assistant.capsuleWidth, height: FloatingControl.ballSize)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: assistant.anchoredRight ? .trailing : .leading)
            .padding(FloatingControl.margin)
            .visualStyleFromSettings()
    }

    @ViewBuilder private var content: some View {
        switch assistant.capsule {
        case .idle:
            CandidMarkView(state: assistant.status.mark, size: 22)
                .frame(width: FloatingControl.ballSize, height: FloatingControl.ballSize)
                .floatingSurface(radius: FloatingControl.ballSize / 2, castsShadow: false)
                .help(assistant.voiceEnabled ? L("Candid：点按打开，按住说话") : L("Candid：点按打开"))
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(L("Candid 悬浮球，%@", assistant.status.title))
                .accessibilityAddTraits(.isButton)
                .accessibilityAction { FloatingControl.shared.togglePanel() }
        case .recording(let clock):
            BallCapsule(anchoredRight: assistant.anchoredRight, knob: knob(screenMark)) { RecordingCapsule(clock: clock, stop: assistant.toggleAudio) }
        case .problem(let problem):
            BallCapsule(anchoredRight: assistant.anchoredRight, knob: knob(.attention)) {
                Text(problem.short).typography(.body, .medium).lineLimit(1)
                    .contentShape(Rectangle())
                    .onTapGesture { FloatingControl.shared.openPanel(focus: false) }
                    .help(problem.title + " · " + problem.detail)
            }
        case .voice:
            BallCapsule(anchoredRight: assistant.anchoredRight, knob: AnyView(voiceKnob)) {
                VoiceCapsuleText(voice: assistant.voice)
            }
        case .call(let offer):
            BallCapsule(anchoredRight: assistant.anchoredRight, knob: AnyView(knob(screenMark).overlay(Halo(animated: !reduceMotion)))) {
                CallCapsule(offer: offer, accept: assistant.acceptCall, dismiss: { assistant.withdrawCall() })
            }
        case .notice(let text):
            BallCapsule(anchoredRight: assistant.anchoredRight, knob: knob(screenMark)) {
                Text(text).typography(.body, .medium).lineLimit(1)
            }
        }
    }

    private var screenMark: CandidMark.State { assistant.status.screenRecording ? .recording : .paused }

    private func knob(_ state: CandidMark.State) -> AnyView {
        AnyView(CandidMarkView(state: state, size: 20)
            .frame(width: BallMetrics.knob, height: BallMetrics.knob)
            .background(Circle().fill(Surface.fill.color)))
    }

    private var voiceKnob: some View {
        VoiceBars(levels: Array(assistant.voice.levels.suffix(5)), height: 17, color: Palette.onAccent)
            .frame(width: BallMetrics.knob, height: BallMetrics.knob)
            .background(Circle().fill(Palette.accent))
    }
}

private enum BallMetrics {
    /// The ball inside a capsule or the panel.
    static let knob: CGFloat = 40
}

/// The stretched ball: content on the inner side, the knob (the ball) at the screen edge.
private struct BallCapsule<Content: View>: View {
    let anchoredRight: Bool
    let knob: AnyView
    @ViewBuilder let content: Content

    var body: some View {
        HStack(spacing: Space.xs) {
            if !anchoredRight { knob }
            content.frame(maxWidth: .infinity, alignment: .leading)
            if anchoredRight { knob }
        }
        .padding(.leading, anchoredRight ? 14 : 4).padding(.trailing, anchoredRight ? 4 : 14)
        .frame(height: FloatingControl.ballSize)
        .floatingSurface(radius: FloatingControl.ballSize / 2, castsShadow: false)
    }
}

/// Recording: red dot and the time; hovering shows the stop key.
private struct RecordingCapsule: View {
    let clock: String
    let stop: () -> Void
    @ViewState private var hovering = false

    var body: some View {
        HStack(spacing: Space.xs) {
            Circle().fill(Palette.recording).frame(width: 8, height: 8).accessibilityHidden(true)
            Text(clock).typography(.section, digits: true).monospacedDigit()
            if hovering {
                ChromeButton(systemImage: "stop.fill", help: L("停止录音"), action: stop)
                    .transition(.opacity)
            }
        }
        .onHover { hovering = $0 }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(L("录音中 %@", clock))
    }
}

/// The words while speaking, newest at the end, the beginning fading out.
private struct VoiceCapsuleText: View {
    let voice: VoiceInputController

    var body: some View {
        HStack(spacing: 1) {
            Text(text).typography(.body).foregroundStyle(failed ? Palette.danger : .primary)
                .lineLimit(1).truncationMode(.head)
            if voice.phase == .listening { Caret() }
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
        .mask(LinearGradient(stops: [.init(color: .clear, location: 0), .init(color: .black, location: 0.1)], startPoint: .leading, endPoint: .trailing))
        .contentShape(Rectangle())
        .onTapGesture { if failed { voice.dismissError() } }
        .accessibilityLabel(text)
    }

    private var failed: Bool { if case .failed = voice.phase { true } else { false } }

    private var text: String {
        switch voice.phase {
        case .failed(let why): why
        case .transcribing: voice.partial.isEmpty ? L("正在转成文字…") : voice.partial
        default: voice.partial.isEmpty ? L("在听…") : voice.partial
        }
    }
}

private struct Caret: View {
    @ViewState private var on = true
    var body: some View {
        Rectangle().fill(Color.primary).frame(width: 1.5, height: 14)
            .opacity(on ? 1 : 0)
            .onAppear { withAnimation(.easeInOut(duration: 0.5).repeatForever()) { on = false } }
            .accessibilityHidden(true)
    }
}

/// 「录设计评审？ [录下来] ×」 on the capsule; replaces the old top-right window.
struct CallCapsule: View {
    let offer: CallOffer
    let accept: () -> Void
    let dismiss: () -> Void

    var body: some View {
        HStack(spacing: Space.xs) {
            AppIconView(name: offer.appName, bundle: offer.bundleID, size: 22)
            Text(offer.meeting.map { L("录%@？", $0) } ?? L("录这场会？")).typography(.body, .semibold).lineLimit(1)
                .fixedSize()
                .help(L("%@ 在用麦克风。录双方声音，会议结束自动停。", offer.appName))
            Button(action: accept) {
                Text(L("录下来")).typography(.body, .semibold).foregroundStyle(Palette.onAccent)
                    .padding(.horizontal, Space.s).frame(height: 28)
                    .background(Capsule().fill(Palette.accent))
                    .fixedSize()
            }
            .buttonStyle(.plain)
            .keyboardShortcut(.defaultAction)
            ChromeButton(systemImage: "xmark", help: L("不用"), action: dismiss)
        }
    }
}

/// The coral ring that pulses twice around the knob when a meeting starts.
private struct Halo: View {
    let animated: Bool
    @ViewState private var grown = false
    var body: some View {
        Circle().strokeBorder(Color(nsColor: CandidMark.coral).opacity(0.55), lineWidth: 1.5)
            .padding(-3)
            .scaleEffect(grown ? 1.08 : 0.92)
            .opacity(grown ? 0.6 : 1)
            .onAppear { if animated { withAnimation(.easeOut(duration: 1.6).repeatCount(2, autoreverses: false)) { grown = true } } }
            .accessibilityHidden(true)
    }
}

/// The level while speaking: bars, newest on the right.
struct VoiceBars: View {
    let levels: [Float]
    var height: CGFloat = 22
    var color: Color = Palette.accent
    var body: some View {
        HStack(alignment: .center, spacing: 2.5) {
            ForEach(Array(levels.enumerated()), id: \.offset) { _, level in
                Capsule().fill(color)
                    .frame(width: 3, height: max(4, CGFloat(level) * height))
            }
        }
        .frame(height: height)
        .animation(.linear(duration: 0.08), value: levels)
        .accessibilityHidden(true)
    }
}

// MARK: Panel

/// The capsule grown into a panel, the ball staying in its corner: a field (type or hold to talk), three actions
/// (record, screenshot, note) and at most one next thing. No capture switch, no spinner, no explanations.
struct FloatingPanelView: View {
    @Bindable var assistant: FloatingAssistant
    let resized: (CGFloat) -> Void
    @FocusState private var focused: Bool
    @ViewState private var detailHeight: CGFloat = 0
    private var status: SurfaceStatus { .shared }

    var body: some View {
        let right = assistant.anchoredRight
        let up = assistant.panelExpandsUp
        VStack(alignment: .leading, spacing: Space.s - 2) {
            if !up { composer(right: right, up: up) }
            panelDetails.padding(.horizontal, Space.xxs)
            if up { composer(right: right, up: up) }
        }
        .padding(up ? .bottom : .top, Space.xxs)
        .padding(up ? .top : .bottom, Space.s)
        .padding(right ? .trailing : .leading, Space.xxs).padding(right ? .leading : .trailing, Space.s)
        .frame(maxWidth: FloatingControl.panelWidth, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
        .floatingSurface(radius: FloatingControl.ballSize / 2, castsShadow: false)
        .background(GeometryReader { geometry in Color.clear.preference(key: FloatingPanelHeight.self, value: geometry.size.height) })
        .onPreferenceChange(FloatingPanelHeight.self) { resized($0) }
        .frame(maxHeight: .infinity, alignment: up ? .bottom : .top)
        .onChange(of: assistant.focusRequest) { _, _ in focused = true }
        .onAppear { focused = true }
        .onKeyPress(.escape) {
            if assistant.noteMode { assistant.noteMode = false; return .handled }
            return .ignored
        }
    }

    private func composer(right: Bool, up: Bool) -> some View {
        HStack(alignment: up ? .bottom : .top, spacing: Space.xs) {
            if !right { knob }
            input.frame(minHeight: BallMetrics.knob)
            if right { knob }
        }
    }

    private var panelDetails: some View {
        VStack(alignment: .leading, spacing: Space.s - 2) {
            tiles
            if hasDetails { details }
            if let next = status.glance?.next {
                HairlineDivider()
                GlanceNextRow(next: next, showsPeople: false, open: assistant.openToday)
            }
        }
    }

    // MARK: Knob

    /// The ball in its corner: the recording ring and minutes while recording audio. Clicking it closes the panel.
    private var knob: some View {
        Button { FloatingControl.shared.closePanel() } label: {
            Group {
                if status.audioRecording, let clock = status.audioClock {
                    RecordingRing(clock: clock)
                } else {
                    CandidMarkView(state: status.mark, size: 20)
                        .frame(width: BallMetrics.knob, height: BallMetrics.knob)
                        .background(Circle().fill(Surface.fill.color))
                }
            }
            .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .help(L("收起"))
        .keyboardShortcut(.cancelAction)
        .accessibilityLabel(L("收起"))
    }

    // MARK: Field

    @ViewBuilder private var input: some View {
        let voice = assistant.voice
        HStack(alignment: .center, spacing: Space.xxs) {
            switch voice.phase {
            case .listening:
                VoiceBars(levels: Array(voice.levels.suffix(5)), height: 16)
                Text(voice.partial.isEmpty ? L("在听…") : voice.partial).typography(.body).lineLimit(3)
                    .frame(maxWidth: .infinity, alignment: .leading)
                ChromeButton(systemImage: "stop.fill", help: L("结束说话"), active: true) { assistant.endVoice() }
                    .disabled(assistant.session.isDemo)
            case .transcribing:
                Text(voice.partial.isEmpty ? L("正在转成文字…") : voice.partial).typography(.body).foregroundStyle(.secondary).lineLimit(3)
                    .frame(maxWidth: .infinity, alignment: .leading)
            default:
                let prompt = assistant.noteMode ? L("记一笔…") : L("问 Candid…")
                TextField("", text: $assistant.draft, axis: .vertical)
                    .textFieldStyle(.plain).typography(.body).lineLimit(1...5)
                    .focused($focused).focusEffectDisabled()
                    .accessibilityLabel(prompt)
                    .accessibilityIdentifier("candid.floating.composer")
                    .overlay(alignment: .leading) {
                        if assistant.draft.isEmpty {
                            Text(prompt).typography(.body).foregroundStyle(Palette.inputPrompt)
                                .allowsHitTesting(false).accessibilityHidden(true)
                        }
                    }
                    .onSubmit { Task { await assistant.submit() } }
                if assistant.voiceEnabled {
                    HoldToTalk(begin: assistant.beginVoice, end: assistant.endVoice)
                        .disabled(assistant.session.isDemo)
                }
                if !assistant.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    ChromeButton(systemImage: assistant.noteMode ? "checkmark" : "arrow.up",
                                 help: assistant.noteMode ? L("记下（回车）") : L("发送（回车）"), prominent: true) {
                        Task { await assistant.submit() }
                    }
                    .disabled(assistant.ai.turnRunning && !assistant.noteMode)
                }
            }
        }
        .padding(.leading, Space.s - 2).padding(.trailing, Space.xxs)
        .frame(minHeight: 32)
        .fieldSurface(focused: focused && !voice.isActive, radius: Radius.medium)
    }

    // MARK: Three actions

    private var tiles: some View {
        let audio = status.audioRecording
        return HStack(spacing: Space.xxs + 2) {
            SurfaceTile(symbol: audio ? "stop.fill" : "record.circle",
                        title: audio ? L("停止 · %@", status.audioClock ?? "") : L("录音"),
                        help: audio ? L("停止录音") : L("录音（⌥⌘R）"), tone: audio ? .recording : .plain, height: 50) { assistant.toggleAudio() }
                .disabled(assistant.session.isDemo || assistant.media.recordingFinishing || (!assistant.media.isRecording && !assistant.media.canCapture))
            SurfaceTile(symbol: "viewfinder", title: L("截图"), help: L("框选截图（⌥⌘S）"), height: 50) { assistant.screenshot() }
                .disabled(assistant.session.isDemo || !assistant.media.canCapture)
            SurfaceTile(symbol: "square.and.pencil", title: L("记一笔"), help: L("记一笔（⌥⌘N）"),
                        tone: assistant.noteMode ? .active : .plain, height: 50) { Task { await assistant.noteTapped() } }
                .disabled(assistant.session.isDemo)
        }
    }

    // MARK: Details (only when there is something)

    private var hasDetails: Bool {
        assistant.voiceFailure != nil || status.problem != nil || assistant.exchange != nil || assistant.notice != nil
    }

    private var details: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Space.xs) {
                if assistant.voiceFailure != nil {
                    FunctionProblemView(title: L("语音没转成文字"), available: L("仍可在输入框里打字。"),
                                        actionTitle: L("继续打字")) { assistant.voice.dismissError(); focused = true }
                }
                if let problem = status.problem {
                    if problem.id == "core" {
                        CoreInterruptionView(openApp: {
                            FloatingControl.shared.closePanel()
                            FloatingControl.shared.reopenMainWindow?()
                        })
                    } else {
                        FunctionProblemView(title: problem.title, available: problem.available ?? problem.detail,
                                            next: problem.available == nil ? nil : problem.detail,
                                            actionTitle: problem.actionTitle) { status.fix(problem) }
                    }
                }
                if let exchange = assistant.exchange { answer(exchange.question, exchange.answer) }
                if let notice = assistant.notice { InlineMessage(kind: .note, text: notice) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { detailHeight = $0 }
        }
        .frame(height: min(detailHeight, FloatingControl.detailHeightLimit, max(40, assistant.panelHeightLimit - 210)))
    }

    private func answer(_ question: AIChatMessage, _ reply: AIChatMessage?) -> some View {
        let ai = assistant.ai
        let running = ai.turnRunning && (reply == nil || reply == ai.conversation.messages.last)
        return VStack(alignment: .leading, spacing: Space.xs) {
            Text(question.text).typography(.secondary, .medium).foregroundStyle(.secondary).lineLimit(2)
            if let reply, !reply.text.isEmpty {
                FloatingConversationReply(message: reply, model: ai)
            } else if ai.turnRunning {
                Text(ai.liveCall.map { PiToolResult.live($0.tool, arguments: $0.arguments) } ?? L("正在想…"))
                    .typography(.secondary).foregroundStyle(.secondary)
            }
            if running {
                HStack { Spacer(minLength: 0); QuietButton(title: L("停止")) { assistant.stopAnswer() } }
            }
        }
        .padding(Space.s)
        .background(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous).fill(Surface.wash.color))
    }
}

/// The knob while recording audio: a ring filling once an hour around the minutes.
private struct RecordingRing: View {
    let clock: String
    var body: some View {
        let minutes = Self.minutes(clock)
        ZStack {
            Circle().stroke(Surface.hairline, lineWidth: 2.5)
            Circle().trim(from: 0, to: CGFloat(minutes % 60) / 60)
                .stroke(Palette.recording, style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                .rotationEffect(.degrees(-90))
            (Text("\(minutes)").typography(.headline, digits: true) + Text("′").typography(.caption).foregroundStyle(.secondary))
        }
        .padding(1.25)
        .frame(width: BallMetrics.knob, height: BallMetrics.knob)
        .accessibilityLabel(L("录音中 %@", clock))
    }

    /// "47:12" → 47, "1:02:05" → 62.
    static func minutes(_ clock: String) -> Int {
        let parts = clock.split(separator: ":").compactMap { Int($0) }
        return parts.count == 3 ? parts[0] * 60 + parts[1] : parts.count == 2 ? parts[0] : 0
    }
}

/// The microphone in the field: hold to talk, release to put the words in the field.
private struct HoldToTalk: View {
    let begin: () -> Void
    let end: () -> Void
    @ViewState private var pressing = false
    @ViewState private var hovering = false

    var body: some View {
        Image(systemName: "mic").typography(.headline, .medium).foregroundStyle(pressing ? .primary : .secondary)
            .frame(width: ControlHeight.field - 4, height: ControlHeight.field - 4)
            .background(Circle().fill(pressing ? Surface.selected.color : hovering ? Surface.hover.color : .clear))
            .contentShape(Circle())
            .onHover { hovering = $0 }
            .gesture(DragGesture(minimumDistance: 0)
                .onChanged { _ in if !pressing { pressing = true; begin() } }
                .onEnded { _ in pressing = false; end() })
            .help(L("按住说话"))
            .accessibilityLabel(L("按住说话"))
            .accessibilityAddTraits(.isButton)
    }
}

/// Inline answer with the same live citation lookup as Today.
struct FloatingConversationReply: View {
    let message: AIChatMessage
    let model: AIPageModel

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            Text(AIMarkdown.inline(AIMarkdown.citations(message.replyMarkdown, label: model.recordLabel)))
                .typography(.body).foregroundStyle(message.role == .note ? Palette.danger : .primary)
                .lineLimit(12).textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .environment(\.openURL, OpenURLAction { url in
                    ConversationEvidence.openLink(url, using: model) ? .handled : .systemAction
                })
            if let problem = model.citationProblem {
                InlineMessage(kind: .warning, text: problem)
            }
        }
    }
}

private struct FloatingPanelHeight: PreferenceKey {
    static let defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) { value = max(value, nextValue()) }
}

extension FloatingAssistant {
    var voiceFailure: String? { if case .failed(let why) = voice.phase { why } else { nil } }
}

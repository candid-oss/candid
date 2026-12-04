import AIProviders
import AppKit
import CandidClient
import CandidLocalization
import Observation
import SwiftUI

/// The floating ball's own switches, kept in user defaults next to the existing `candid.floating`. The speech
/// engine keys are read by voice input until the voice-engine work moves model choice into Settings → AI; the ball
/// no longer shows a picker for them.
enum FloatingPreferences {
    /// The ball as a whole (the key the old floating toolbar used). On unless the user turned it off.
    static let ballKey = "candid.floating"
    /// Voice input: holding the ball or the panel's microphone.
    static let voiceKey = "candid.floating.voice"
    static let engineKey = "candid.voice.engine"
    static let cloudProviderKey = "candid.voice.cloud.provider"
    static let cloudModelKey = "candid.voice.cloud.model"
    static let positionKey = "candid.floating.position"
    static let defaultCloudModel = "whisper-1"

    static func voiceEnabled(_ defaults: UserDefaults = .standard) -> Bool { defaults.object(forKey: voiceKey) as? Bool ?? true }
    static func engine(_ defaults: UserDefaults = .standard) -> VoiceEngineChoice {
        VoiceEngineChoice(rawValue: defaults.string(forKey: engineKey) ?? "") ?? .automatic
    }
    static func cloudProvider(_ defaults: UserDefaults = .standard) -> String { defaults.string(forKey: cloudProviderKey) ?? "" }
    static func cloudModel(_ defaults: UserDefaults = .standard) -> String {
        let model = defaults.string(forKey: cloudModelKey)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return model.isEmpty ? defaultCloudModel : model
    }
}

// MARK: Voice

/// Hold-to-talk: opens the microphone, shows the level, transcribes on release with the chosen engine (falling
/// back down the order), and hands the words to whoever asked.
@MainActor @Observable final class VoiceInputController {
    enum Phase: Equatable { case idle, listening, transcribing, failed(String) }
    private(set) var phase = Phase.idle
    /// Recent levels for the waveform, oldest first.
    private(set) var levels: [Float] = Array(repeating: 0, count: 24)
    /// Live words from the system recognizer while speaking.
    private(set) var partial = ""
    /// The engine 「自动」 or the user's choice resolves to right now.
    private(set) var resolved: VoiceEngineKind?
    private(set) var lastEngine: VoiceEngineKind?

    private let recorder: any VoiceCapture
    private let authorizeMicrophone: () async -> Bool
    private let authorizeSystemSpeech: () async -> Bool
    private var live: LiveTranscription?
    private var liveKind: VoiceEngineKind?
    private var started: Date?
    private var task: Task<Void, Never>?
    private var hold: UUID?
    private let defaults: UserDefaults
    let engines: [any SpeechEngine]

    init(defaults: UserDefaults = .standard, engines: [any SpeechEngine]? = nil,
         recorder: any VoiceCapture = VoiceRecorder(),
         authorizeMicrophone: @escaping () async -> Bool = { await VoiceRecorder.authorize() },
         authorizeSystemSpeech: @escaping () async -> Bool = { await SystemVoiceEngine.authorize() }) {
        self.defaults = defaults
        self.engines = engines ?? Self.standardEngines(defaults: defaults)
        self.recorder = recorder
        self.authorizeMicrophone = authorizeMicrophone
        self.authorizeSystemSpeech = authorizeSystemSpeech
    }

    static func standardEngines(defaults: UserDefaults) -> [any SpeechEngine] {
        let secrets = AIRuntime.shared.secrets
        return [
            CoreVoiceEngine(),
            CloudVoiceEngine(target: { @MainActor in
                CloudVoiceTarget.resolve(providerID: FloatingPreferences.cloudProvider(defaults), model: FloatingPreferences.cloudModel(defaults), config: AIRuntime.shared.config())
            }, secret: { try secrets.secretWithoutPrompt(for: $0) }),
            SystemVoiceEngine()
        ]
    }

    var choice: VoiceEngineChoice { FloatingPreferences.engine(defaults) }
    var isActive: Bool { phase == .listening || phase == .transcribing }

    func refreshResolved() async { resolved = await VoiceEngines.pick(choice, from: engines)?.kind }

    /// Microphone on. The best engine is chosen now; the system one also writes live words.
    @discardableResult func begin() -> Task<Void, Never>? {
        guard phase != .listening, phase != .transcribing else { return nil }
        let id = UUID()
        let pressedAt = Date()
        hold = id
        partial = ""; levels = Array(repeating: 0, count: levels.count)
        phase = .listening
        let task = Task { await openMicrophone(hold: id, pressedAt: pressedAt) }
        self.task = task
        return task
    }

    private func openMicrophone(hold id: UUID, pressedAt: Date) async {
        guard hold == id else { return }
        let authorized = await authorizeMicrophone()
        guard hold == id else { return }
        guard authorized else {
            finishHold()
            phase = .failed(VoiceInputError.microphonePermission.localizedDescription)
            return
        }
        let engine = await VoiceEngines.pick(choice, from: engines)
        guard hold == id else { return }
        resolved = engine?.kind
        live = nil; liveKind = nil
        if let engine = engine as? LiveSpeechEngine {
            // macOS recognition needs its own permission; the built-in model only the microphone.
            let permitted = engine.kind == .system ? await authorizeSystemSpeech() : true
            guard hold == id else { return }
            if permitted {
                live = try? engine.startLive(onPartial: { [weak self] text in
                    Task { @MainActor in if self?.hold == id { self?.partial = text } }
                })
                liveKind = live == nil ? nil : engine.kind
            }
        }
        do {
            try recorder.start(live: live, onLevel: { [weak self] level in
                Task { @MainActor in if self?.hold == id { self?.push(level) } }
            })
            started = pressedAt
        } catch {
            live?.cancel(); live = nil
            finishHold()
            phase = .failed(error.localizedDescription)
        }
    }

    /// Microphone off; returns the words, or nil (and an explained `.failed`) when there are none.
    func end() -> Task<String?, Never>? {
        guard phase == .listening else { return nil }
        finishHold()
        guard let started else { phase = .idle; return nil }
        self.started = nil
        let clip = recorder.stop()
        let held = Date().timeIntervalSince(started)
        guard held >= 0.4, clip.seconds >= 0.3 else { live?.cancel(); live = nil; phase = .failed(VoiceInputError.tooShort.localizedDescription); return nil }
        phase = .transcribing
        return Task { await transcribe(clip) }
    }

    private func transcribe(_ clip: VoiceClip) async -> String? {
        defer { if phase == .transcribing { phase = .idle } }
        var tried: Set<VoiceEngineKind> = []
        if let live, let kind = liveKind {
            self.live = nil
            tried.insert(kind)
            if let text = try? await live.finish(), !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                lastEngine = kind
                return text.trimmingCharacters(in: .whitespacesAndNewlines)
            }
        }
        do {
            let outcome = try await VoiceEngines.transcribe(clip, choice: choice, engines: engines, skipping: tried)
            lastEngine = outcome.engine
            return outcome.text
        } catch {
            phase = .failed(error.localizedDescription)
            return nil
        }
    }

    func cancel() {
        guard phase == .listening else { return }
        finishHold()
        if started != nil { _ = recorder.stop(); started = nil }
        live?.cancel(); live = nil
        phase = .idle
    }

    private func finishHold() {
        hold = nil
        task?.cancel()
        task = nil
    }

    func dismissError() { if case .failed = phase { phase = .idle } }

    /// Render the actual listening views without opening a recorder or speech engine.
    func preview(_ phase: Phase, partial: String = "") {
        self.phase = phase
        self.partial = partial
        levels = [0.24, 0.49, 0.66, 0.87, 0.57, 0.36]
    }

    private func push(_ level: Float) {
        guard phase == .listening else { return }
        levels.removeFirst()
        levels.append(level)
    }
}

// MARK: The assistant behind the ball

/// A call app started using the microphone: the ball asks 「录这场会？」 next to itself for 20 seconds.
struct CallOffer: Equatable {
    let appName: String
    let bundleID: String
    /// The calendar meeting going on now, when the core's glance has one: 「录设计评审？」.
    var meeting: String?
    let start: () -> Void
    let dismiss: () -> Void
    static func == (a: CallOffer, b: CallOffer) -> Bool { a.appName == b.appName && a.bundleID == b.bundleID && a.meeting == b.meeting }
}

/// The floating ball's model: the shared AI conversation (the same `AIPageModel` Today shows), the input field,
/// voice, the call offer, and what the ball shows. One per app.
@MainActor @Observable final class FloatingAssistant {
    private static var instance: FloatingAssistant?
    let session: DesktopSession
    let media: MediaWorkspaceStore
    let ai: AIPageModel
    @ObservationIgnored lazy var contextModels = ModelSettingsModel()
    let voice = VoiceInputController()
    let note = QuickNote()

    enum MainWindowTarget: Equatable { case today, conversation, quickAction(QuickAction) }
    var mainWindowTarget: MainWindowTarget?

    var expanded = false
    var draft = ""
    /// 记一笔 was chosen with an empty field: the field takes a note and Return saves it.
    var noteMode = false
    /// Bumped to move typing focus into the input field.
    private(set) var focusRequest = 0
    /// The question asked from the ball, so its answer can be shown under it.
    private(set) var askedAt: UUID?
    private(set) var notice: String?
    private(set) var callOffer: CallOffer?
    /// Which outer corner holds the knob. Recomputed when the window is placed, never as content changes.
    var anchoredRight = true
    var panelExpandsUp = false
    var panelHeightLimit: CGFloat = 420
    @ObservationIgnored private var noticeTask: Task<Void, Never>?
    @ObservationIgnored private var callTask: Task<Void, Never>?

    /// The one AI page model, shared with Today so both show the same conversation.
    static func shared(session: DesktopSession, media: MediaWorkspaceStore) -> FloatingAssistant {
        if let instance { return instance }
        let made = FloatingAssistant(session: session, media: media, ai: makeModel(session: session))
        instance = made
        return made
    }
    static var current: FloatingAssistant? { instance }

    /// Today and the floating panel share the history in their running core.
    static func makeModel(session: DesktopSession, channel: @escaping () -> LocalChannel? = { TimelineService.shared.channel },
                          agent: AIChatAgent? = nil) -> AIPageModel {
        let isolated = TimelineService.isolated(isDemo: session.isDemo)
        let scratch = URL(fileURLWithPath: session.dataLocation, isDirectory: true).appendingPathComponent("AI", isDirectory: true).appendingPathComponent("pi", isDirectory: true)
        let pi = agent ?? (isolated ? PiAgent(channel: channel, directory: scratch) : PiAgent(channel: channel))
        return AIPageModel(agenda: session.isDemo ? DemoAgenda() : EventKitAgenda(), channel: channel, agent: pi)
    }

    init(session: DesktopSession, media: MediaWorkspaceStore, ai: AIPageModel) {
        self.session = session; self.media = media; self.ai = ai
    }

    // MARK: What the ball shows

    /// The ball is a quiet circle unless something is happening; then it stretches into a capsule that says it
    /// (docs/specs/design-system.md#floating-ball). One at a time, most urgent first.
    enum Capsule: Equatable {
        case idle
        case voice
        case call(CallOffer)
        case problem(SurfaceStatus.Problem)
        case recording(String)
        case notice(String)
    }

    var status: SurfaceStatus { .shared }

    var capsule: Capsule {
        switch voice.phase {
        case .listening, .transcribing, .failed: return .voice
        case .idle: break
        }
        if let callOffer { return .call(callOffer) }
        if let problem = status.problem { return .problem(problem) }
        if status.audioRecording { return .recording(status.audioClock ?? "") }
        if !expanded, let notice { return .notice(notice) }
        return .idle
    }

    var capsuleWidth: CGFloat {
        switch capsule {
        case .idle: FloatingControl.ballSize
        case .recording: 172
        case .call, .problem, .notice: 276
        case .voice: FloatingControl.capsuleMaxWidth
        }
    }

    /// The question asked from the ball and its answer (nil until something was asked here).
    var exchange: (question: AIChatMessage, answer: AIChatMessage?)? {
        guard let askedAt, let i = ai.conversation.messages.firstIndex(where: { $0.id == askedAt }) else { return nil }
        let answer = ai.conversation.messages[(i + 1)...].first { $0.role != .user }
        return (ai.conversation.messages[i], answer)
    }

    func refresh() async { await ai.refreshCore() }

    // MARK: Actions

    /// 问 Candid: through Today's conversation (Pi, `agent_chat`), saved and recorded like any other turn.
    func ask() async {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, !ai.turnRunning else { return }
        let originalDraft = draft
        guard let sent = await ai.sendFromFloating(text) else { return }
        askedAt = sent
        if draft == originalDraft { draft = "" }
    }

    func stopAnswer() { ai.stopTurn() }

    /// Return in the field: saves the note in note mode, otherwise asks.
    func submit() async {
        if noteMode { await saveNote() } else { await ask() }
    }

    /// 记一笔: with words in the field they become the note; an empty field switches to note mode.
    func noteTapped() async {
        if draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { noteMode.toggle(); requestFocus() } else { await saveNote() }
    }

    func saveNote() async {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        note.target = nil
        note.text = text
        if await note.save() { draft = ""; noteMode = false; flash(L("已记下")) } else { flash(note.error ?? L("笔记未保存，可重试")) }
    }

    func toggleAudio() {
        Task {
            if media.isRecording { await media.stopRecording() } else if media.canCapture { await media.startRecording() }
        }
    }

    func screenshot() {
        FloatingControl.shared.closePanel()
        Task { await media.captureRegion() }
    }

    /// The next row and the latest block open Today in the main window.
    func openToday() { openMain(.today) }

    func requestFocus() { focusRequest += 1 }

    private func openMain(_ target: MainWindowTarget) {
        FloatingControl.shared.closePanel()
        mainWindowTarget = target
        FloatingControl.shared.reopenMainWindow?()
        NSApp.activate(ignoringOtherApps: true)
    }

    // MARK: Call offer

    /// Shown next to the ball; withdrawn after 20 seconds without an answer.
    func offer(_ offer: CallOffer) {
        var offer = offer
        if offer.meeting == nil, let next = status.glance?.next, next.kind == "meeting",
           let start = next.start, abs(Double(start) / 1000 - Date().timeIntervalSince1970) < 10 * 60 {
            offer.meeting = next.title
        }
        callOffer = offer
        callTask?.cancel()
        callTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(20))
            guard !Task.isCancelled, let self, self.callOffer == offer else { return }
            self.withdrawCall(answered: false)
        }
    }

    func acceptCall() {
        guard let offer = callOffer else { return }
        callTask?.cancel()
        callOffer = nil
        offer.start()
    }

    /// The offer goes away: the user said no, it timed out, or the call app let go of the microphone.
    func withdrawCall(answered: Bool = true) {
        guard let offer = callOffer else { return }
        callTask?.cancel()
        callOffer = nil
        offer.dismiss()
    }

    // MARK: Voice

    var voiceEnabled: Bool { FloatingPreferences.voiceEnabled() }

    /// Hold the ball (or the panel's microphone): the words show live in the capsule.
    func beginVoice() {
        guard voiceEnabled, !session.isDemo else { return }
        voice.begin()
    }

    func endVoice() {
        guard let transcription = voice.end() else { return }
        Task {
            guard let text = await transcription.value else { return }
            acceptTranscript(text)
        }
    }

    /// Released: the words go into the panel's field; Return asks.
    private func acceptTranscript(_ text: String) {
        draft = draft.isEmpty ? text : draft + " " + text
        FloatingControl.shared.openPanel(focus: true)
    }

    // MARK: QA previews (mock launches and `--qa-snapshot-dir`)

    static var canPreview: Bool { QASnapshot.isActive || ProcessInfo.processInfo.arguments.contains("--mock") }

    func previewVoice(_ phase: VoiceInputController.Phase, text: String = "") {
        guard Self.canPreview else { return }
        voice.preview(phase, partial: text)
        if phase == .idle && !text.isEmpty { acceptTranscript(text) }
    }

    func previewCall(app: String, bundle: String, meeting: String?) {
        guard Self.canPreview else { return }
        offer(CallOffer(appName: app, bundleID: bundle, meeting: meeting, start: {}, dismiss: {}))
    }

    func flash(_ text: String) {
        notice = text
        noticeTask?.cancel()
        noticeTask = Task { try? await Task.sleep(for: .seconds(2.5)); if !Task.isCancelled { notice = nil } }
    }
}

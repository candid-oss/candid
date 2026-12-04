import AIProviders
import AVFoundation
import Carbon
import Foundation
import Testing
@testable import Candid

/// A scripted recognizer: available or not, and what it answers.
private final class FakeEngine: SpeechEngine, @unchecked Sendable {
    let kind: VoiceEngineKind
    let isAvailable: Bool
    let answer: Result<String, Error>
    private(set) var calls = 0
    init(_ kind: VoiceEngineKind, available: Bool = true, answer: Result<String, Error> = .success("你好")) {
        self.kind = kind; self.isAvailable = available; self.answer = answer
    }
    func available() async -> Bool { isAvailable }
    func transcribe(_ clip: VoiceClip) async throws -> String { calls += 1; return try answer.get() }
}

private let clip = VoiceClip(samples: Array(repeating: 0.1, count: 16_000))

enum VoiceStartStage: CaseIterable { case microphone, engine, systemSpeech }

@MainActor private final class VoiceStartGate {
    private var reply: CheckedContinuation<Bool, Never>?
    private var arrived: CheckedContinuation<Void, Never>?

    func waitForStart() async {
        if reply == nil { await withCheckedContinuation { arrived = $0 } }
    }

    func pause() async -> Bool {
        await withCheckedContinuation {
            reply = $0
            arrived?.resume()
            arrived = nil
        }
    }

    func resume() {
        reply?.resume(returning: true)
        reply = nil
    }
}

@MainActor private final class CountingCapture: VoiceCapture {
    private(set) var starts = 0
    func start(live: LiveTranscription?, onLevel: @escaping @Sendable (Float) -> Void) throws { starts += 1 }
    func stop() -> VoiceClip { clip }
}

private final class SuspendedLiveVoice: LiveSpeechEngine {
    let kind = VoiceEngineKind.system
    let availability: @Sendable () async -> Bool
    init(availability: @escaping @Sendable () async -> Bool) { self.availability = availability }
    func available() async -> Bool { await availability() }
    func startLive(onPartial: @escaping @Sendable (String) -> Void) throws -> LiveTranscription {
        Issue.record("A released gesture started live recognition")
        throw CancellationError()
    }
    func transcribe(_ clip: VoiceClip) async throws -> String { throw CancellationError() }
}

@MainActor @Test(arguments: VoiceStartStage.allCases)
func releasingVoiceWhileStartupIsSuspendedNeverStartsCapture(stage: VoiceStartStage) async throws {
    let gate = VoiceStartGate()
    let recorder = CountingCapture()
    let engine = SuspendedLiveVoice { stage == .engine ? await gate.pause() : true }
    let voice = VoiceInputController(engines: [engine], recorder: recorder,
        authorizeMicrophone: { stage == .microphone ? await gate.pause() : true },
        authorizeSystemSpeech: { stage == .systemSpeech ? await gate.pause() : true })
    let start = try #require(voice.begin())
    await gate.waitForStart()
    #expect(voice.end() == nil)
    gate.resume()
    await start.value
    #expect(recorder.starts == 0)
    #expect(voice.phase == .idle)
}

@Test func voiceEngineOrderPutsTheChoiceFirstThenBestToLastResort() {
    #expect(VoiceEngines.order(.automatic) == [.local, .cloud, .system])
    #expect(VoiceEngines.order(.local) == [.local, .cloud, .system])
    #expect(VoiceEngines.order(.cloud) == [.cloud, .local, .system])
    #expect(VoiceEngines.order(.system) == [.system, .local, .cloud])
}

@Test func voicePickTakesTheFirstAvailableEngine() async {
    let engines: [any SpeechEngine] = [FakeEngine(.local, available: false), FakeEngine(.cloud), FakeEngine(.system)]
    #expect(await VoiceEngines.pick(.automatic, from: engines)?.kind == .cloud)
    #expect(await VoiceEngines.pick(.system, from: engines)?.kind == .system)
    // The chosen engine is unavailable: fall to the next one in order.
    #expect(await VoiceEngines.pick(.local, from: engines)?.kind == .cloud)
    let none: [any SpeechEngine] = [FakeEngine(.local, available: false), FakeEngine(.system, available: false)]
    #expect(await VoiceEngines.pick(.automatic, from: none) == nil)
}

@Test func voiceTranscriptionFallsBackWhenAnEngineFailsOrIsUnavailable() async throws {
    let local = FakeEngine(.local, answer: .failure(VoiceInputError.failed("500")))
    let cloud = FakeEngine(.cloud, available: false)
    let system = FakeEngine(.system, answer: .success("  明天下午三点开会  "))
    let outcome = try await VoiceEngines.transcribe(clip, choice: .automatic, engines: [local, cloud, system])
    #expect(outcome.text == "明天下午三点开会")
    #expect(outcome.engine == .system)
    #expect(Set(outcome.skipped.keys) == [.local, .cloud])
    #expect(local.calls == 1 && cloud.calls == 0 && system.calls == 1)
}

@Test func voiceTranscriptionSkipsAnEngineAlreadyTriedLive() async throws {
    let system = FakeEngine(.system)
    let local = FakeEngine(.local, answer: .success("本机"))
    let outcome = try await VoiceEngines.transcribe(clip, choice: .system, engines: [system, local], skipping: [.system])
    #expect(outcome.engine == .local)
    #expect(system.calls == 0)
}

@Test func cancelledVoiceTranscriptionDoesNotSendTheClipToAnotherEngine() async {
    let local = FakeEngine(.local, answer: .failure(CancellationError()))
    let cloud = FakeEngine(.cloud)
    await #expect(throws: CancellationError.self) {
        try await VoiceEngines.transcribe(clip, choice: .automatic, engines: [local, cloud])
    }
    #expect(cloud.calls == 0)
}

@Test func deniedMicrophonePermissionDoesNotRequestAgain() async {
    for denied in [AVAuthorizationStatus.denied, .restricted] {
        #expect(await !VoiceRecorder.authorize(status: denied, request: {
            Issue.record("Microphone permission was already refused")
            return true
        }))
    }
    #expect(await !VoiceRecorder.authorize(status: .notDetermined, request: { false }))
    #expect(await VoiceRecorder.authorize(status: .notDetermined, request: { true }))
}

@Test func voiceSilenceDoesNotFallBackAndNothingAvailableIsExplained() async {
    let local = FakeEngine(.local, answer: .success("   "))
    let cloud = FakeEngine(.cloud)
    await #expect(throws: VoiceInputError.nothingHeard) {
        try await VoiceEngines.transcribe(clip, choice: .automatic, engines: [local, cloud])
    }
    #expect(cloud.calls == 0)
    do {
        _ = try await VoiceEngines.transcribe(clip, choice: .automatic, engines: [FakeEngine(.local, available: false)])
        Issue.record("expected unavailable")
    } catch let error as VoiceInputError {
        guard case .unavailable = error else { Issue.record("expected unavailable, got \(error)"); return }
    } catch { Issue.record("unexpected \(error)") }
    do {
        _ = try await VoiceEngines.transcribe(clip, choice: .cloud, engines: [FakeEngine(.cloud, answer: .failure(VoiceInputError.failed("401")))])
        Issue.record("expected failure")
    } catch let error as VoiceInputError {
        guard case .failed(let why) = error else { Issue.record("expected failed, got \(error)"); return }
        #expect(why.contains("401"))
    } catch { Issue.record("unexpected \(error)") }
}

@Test func cloudVoiceTargetReusesAnExistingSourceReadOnly() throws {
    let openai = AIProvider(providerID: "openai", name: "OpenAI", api: .openaiChat, baseURL: "https://api.example.test/v1/", secretRef: "ref-openai", destination: .cloud)
    let anthropic = AIProvider(providerID: "claude", name: "Claude", api: .anthropicMessages, baseURL: "https://claude.example.test", destination: .cloud)
    var disabled = AIProvider(providerID: "off", name: "Off", api: .openaiChat, baseURL: "https://off.example.test/v1", destination: .cloud)
    disabled.enabled = false
    let config = ProviderConfig(providers: [openai, anthropic, disabled], models: [])
    let target = try #require(CloudVoiceTarget.resolve(providerID: "openai", model: " whisper-1 ", config: config))
    #expect(target.model == ModelRef(providerID: "openai", modelID: "whisper-1"))
    #expect(target.secretRef == "ref-openai")
    #expect(CloudVoiceTarget.resolve(providerID: "claude", model: "whisper-1", config: config) == nil)
    #expect(CloudVoiceTarget.resolve(providerID: "off", model: "whisper-1", config: config) == nil)
    #expect(CloudVoiceTarget.resolve(providerID: "openai", model: "", config: config) == nil)
    #expect(CloudVoiceTarget.resolve(providerID: "missing", model: "whisper-1", config: config) == nil)
    #expect(CloudVoiceTarget.candidates(config).map(\.providerID) == ["openai"])
}

@Test func cloudVoiceEngineNeedsATargetAndAKey() async {
    let target = CloudVoiceTarget(model: ModelRef(providerID: "openai", modelID: "whisper-1"), secretRef: "ref")
    #expect(await CloudVoiceEngine(target: { target }, secret: { _ in "sk-test" }).available())
    #expect(await !CloudVoiceEngine(target: { target }, secret: { _ in nil }).available())
    #expect(await !CloudVoiceEngine(target: { nil }, secret: { _ in "sk-test" }).available())
}

@Test func voiceClipEncodesAWav() {
    let wav = clip.wav
    #expect(wav.count == 44 + 16_000 * 2)
    #expect(String(data: wav.prefix(4), encoding: .ascii) == "RIFF")
    #expect(String(data: wav[8..<12], encoding: .ascii) == "WAVE")
}

@Test func voicePreferencesDefaultToAutomaticWithVoiceOn() throws {
    let name = "synthetic.voice." + UUID().uuidString
    let defaults = try #require(UserDefaults(suiteName: name))
    defer { defaults.removePersistentDomain(forName: name) }
    #expect(FloatingPreferences.voiceEnabled(defaults))
    #expect(FloatingPreferences.engine(defaults) == .automatic)
    #expect(FloatingPreferences.cloudModel(defaults) == "whisper-1")
    defaults.set("system", forKey: FloatingPreferences.engineKey)
    defaults.set(false, forKey: FloatingPreferences.voiceKey)
    #expect(FloatingPreferences.engine(defaults) == .system)
    #expect(!FloatingPreferences.voiceEnabled(defaults))
}

@MainActor @Test func glanceTimesReadLikeAPerson() {
    let now = Date(timeIntervalSince1970: 1_800_000_000)
    let ms = { (offset: TimeInterval) in Int64((now.timeIntervalSince1970 + offset) * 1000) }
    #expect(SurfaceStatus.relative(.init(kind: "meeting", title: "SYNTHETIC review", start: ms(28 * 60)), now: now) == "28 分钟后")
    #expect(SurfaceStatus.relative(.init(kind: "meeting", title: "SYNTHETIC review", start: ms(-60)), now: now) == "已开始")
    #expect(SurfaceStatus.relative(.init(kind: "reply", title: "SYNTHETIC draft", who: "SYNTHETIC", since: ms(-2 * 3600 - 60)), now: now) == "2 小时")
    #expect(SurfaceStatus.relative(.init(kind: "reply", title: "SYNTHETIC draft", who: "SYNTHETIC", since: ms(-20)), now: now) == "1 分钟")
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = TimeZone(identifier: "Asia/Shanghai")!
    let evening = calendar.date(from: DateComponents(year: 2027, month: 1, day: 15, hour: 22))!
    #expect(MenuBarPanel.minutesUntilMorning(now: evening, calendar: calendar) == 10 * 60)
}

@MainActor @Test func floatingShortcutStartsOnOptionSpaceAndPreservesAnExplicitOff() throws {
    let name = "synthetic.hotkeys." + UUID().uuidString
    let defaults = try #require(UserDefaults(suiteName: name))
    defer { defaults.removePersistentDomain(forName: name) }
    let model = GlobalHotkeys(defaults: defaults)
    #expect(model.floatingBinding == .init(key: 49, modifiers: UInt32(Carbon.optionKey)))
    #expect(model.floatingKeyIndex == 0)
    model.configureFloating(nil)
    #expect(GlobalHotkeys(defaults: defaults).floatingBinding == nil)
    model.configureFloating(GlobalHotkeys.floatingKeys[1].binding)
    #expect(GlobalHotkeys(defaults: defaults).floatingKeyIndex == 1)
}

/// Real Qwen3-ASR on this Mac: `CANDID_VOICE_WAV=<16 kHz mono 16-bit wav>` with the voice service running.

import AIProviders
import AppKit
import DesktopCore
import DesktopPlatform
import Foundation
import Observation

@MainActor @Observable
final class DesktopRecognitionSession {
    private(set) var ocrPolicy: DesktopRecognitionPolicy
    private(set) var visionPolicy: DesktopRecognitionPolicy
    /// Models, prompts and keys live in 设置 → 模型 (roles 「图像理解」 and 「文字识别」); this session only decides
    /// when to recognise and keeps the per-request output ceiling.
    var maximumTokens: Int { didSet { defaults.set(maximumTokens, forKey: "desktop.vision.maximumTokens") } }
    var useOCRReference: Bool { didSet { defaults.set(useOCRReference, forKey: "desktop.vision.useOCRReference") } }

    private var activeKind: DesktopRecognitionKind?
    private(set) var activeScreenshotID: String?
    private(set) var resultRevision = 0
    /// Why automatic recognition waits on the core's power gate (`waiting_power`, `waiting_thermal`,
    /// `waiting_manual`), per kind; nil when it may run.
    private(set) var powerWait: [DesktopRecognitionKind: String] = [:]

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let ocr = DesktopOCR()
    @ObservationIgnored private var automaticEnabled = false
    @ObservationIgnored private var powerObserver: NSObjectProtocol?
    @ObservationIgnored private var store: DesktopStore?
    /// Screenshots whose original could not be read this session; automatic passes skip them.
    @ObservationIgnored private var unreadable: Set<String> = []
    @ObservationIgnored private var timer: Task<Void, Never>?
    @ObservationIgnored private var job: Task<Void, Never>?
    @ObservationIgnored private var retryAfter: [DesktopRecognitionKind: Date] = [:]
    @ObservationIgnored private var lastAutomaticKind: DesktopRecognitionKind = .vision
    @ObservationIgnored private var configObserver: NSObjectProtocol?
    /// System OCR of uncompressed frames, by screenshot ID: run at capture, before the original is stored as WebP.
    @ObservationIgnored private var frameOCR: [String: Task<FrameOCR, any Error>] = [:]
    @ObservationIgnored private var frameOCRTail: Task<FrameOCR, any Error>?

    /// A capture-time OCR result with what it cost, for the energy ledger.
    private struct FrameOCR: Sendable {
        let result: DesktopRecognitionResult
        let start: BackgroundPower.Mark
        let end: BackgroundPower.Mark
    }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        ocrPolicy = Self.readPolicy(.ocr, from: defaults)
        visionPolicy = Self.readPolicy(.vision, from: defaults)
        maximumTokens = defaults.object(forKey: "desktop.vision.maximumTokens") as? Int ?? DesktopVisionClient.defaultMaximumTokens
        useOCRReference = defaults.object(forKey: "desktop.vision.useOCRReference") as? Bool ?? true
        configObserver = NotificationCenter.default.addObserver(forName: ModelSettingsModel.configChanged, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.connectionChanged() }
        }
    }

    func attach(to store: DesktopStore, automaticEnabled: Bool) {
        self.store = store
        self.automaticEnabled = automaticEnabled
        if automaticEnabled {
            // The core's gate changed (power, heat, pace): look again.
            powerObserver = NotificationCenter.default.addObserver(forName: BackgroundPower.changed, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.wake() }
            }
            wake()
        }
    }

    func stop() {
        frameOCR.values.forEach { $0.cancel() }
        frameOCR = [:]; frameOCRTail = nil
        store = nil
        timer?.cancel()
        job?.cancel()
        automaticEnabled = false
        if let powerObserver { NotificationCenter.default.removeObserver(powerObserver) }
        powerObserver = nil
    }

    func policy(_ kind: DesktopRecognitionKind) -> DesktopRecognitionPolicy {
        kind == .ocr ? ocrPolicy : visionPolicy
    }

    func setPolicy(_ policy: DesktopRecognitionPolicy, for kind: DesktopRecognitionKind) {
        let previous = self.policy(kind)
        guard policy != previous else { return }
        var updated = policy
        if previous.mode == .manual && policy.mode != .manual { updated.automaticSince = Date() }
        if kind == .ocr { ocrPolicy = updated } else { visionPolicy = updated }
        if let data = try? JSONEncoder().encode(updated) { defaults.set(data, forKey: "desktop.recognition.\(kind.rawValue)") }
        if activeKind == kind { job?.cancel() }
        retryAfter[kind] = nil
        wake()
    }

    func wake() {
        timer?.cancel()
        guard store != nil, automaticEnabled, job == nil,
              DesktopRecognitionKind.allCases.contains(where: { policy($0).mode != .manual }) else { return }
        timer = Task { [weak self] in await self?.evaluate() }
    }

    /// Whether capture should hand over the uncompressed frame: automatic OCR of new screenshots with the system
    /// engine, allowed by the core's power gate at its last answer. Otherwise the stored WebP is recognised later.
    var wantsRawFrames: Bool {
        store != nil && ocrPolicy.mode == .immediate && powerWait[.ocr] == nil && AIRuntime.shared.model(for: "ocr") == nil
    }

    /// Starts system OCR on the uncompressed frame; the automatic pass uses it when it reaches this screenshot.
    /// Frames are recognised one at a time, in capture order.
    func recognizeRawFrame(_ frame: DesktopRawFrame, screenshotID: String) {
        guard wantsRawFrames else { return }
        // Results the automatic pass never collected (deleted screenshot, policy changed) are dropped, not hoarded.
        while frameOCR.count >= 16, let stale = frameOCR.keys.first { frameOCR.removeValue(forKey: stale)?.cancel() }
        let previous = frameOCRTail
        let task = Task.detached(priority: .utility) { () throws -> FrameOCR in
            _ = try? await previous?.value
            try Task.checkCancellation()
            let start = BackgroundPower.Mark.now()
            let result = try DesktopOCR.recognize(frame: frame.image)
            return FrameOCR(result: result, start: start, end: .now())
        }
        frameOCR[screenshotID] = task
        frameOCRTail = task
    }

    /// A manual run is 「现在处理」: it passes the power gate (power v1 §2.2).
    func runManually(_ kind: DesktopRecognitionKind, screenshot: DesktopRecord) {
        guard job == nil else { return }
        start(kind, screenshot: screenshot, automatic: false)
    }

    func cancel() {
        if let activeKind { retryAfter[activeKind] = Date().addingTimeInterval(60) }
        job?.cancel()
    }

    private func connectionChanged() {
        if activeKind == .vision { job?.cancel() }
        retryAfter[.vision] = nil
        wake()
    }

    private func evaluate() async {
        guard let store, job == nil else { return }
        var nextWake: Date?
        func schedule(_ time: Date) { nextWake = min(nextWake ?? time, time) }
        defer {
            if !Task.isCancelled, job == nil, let nextWake {
                timer = Task { [weak self] in
                    do { try await Task.sleep(for: .seconds(max(0.1, nextWake.timeIntervalSinceNow))) } catch { return }
                    await self?.evaluate()
                }
            }
        }
        let now = Date()
        let kinds: [DesktopRecognitionKind] = lastAutomaticKind == .ocr ? [.vision, .ocr] : [.ocr, .vision]
        for kind in kinds {
            let policy = policy(kind)
            guard policy.mode != .manual else { continue }
            if kind == .vision, AIRuntime.shared.model(for: "vision") == nil { continue }
            // The core's power gate decides; a change there posts `BackgroundPower.changed`, which wakes this pass.
            let (work, role) = Self.work(kind)
            let wait = await BackgroundPower.shared.allows(work, local: work == .vision ? BackgroundPower.modelIsLocal(role: role) : nil)
            guard !Task.isCancelled, job == nil else { return }
            powerWait[kind] = wait
            if wait != nil { continue }
            if let retry = retryAfter[kind], retry > now { schedule(retry); continue }
            do {
                let record = try await store.pendingRecognition(kind, since: policy.earliestAutomaticDate, skip: unreadable)
                guard !Task.isCancelled, job == nil else { return }
                guard let record else { continue }
                lastAutomaticKind = kind
                start(kind, screenshot: record, automatic: true)
                return
            } catch {
                let retry = now.addingTimeInterval(300)
                retryAfter[kind] = retry
                schedule(retry)
            }
        }
    }

    /// Which registered app work a recognition kind is, and the model role it would use.
    private static func work(_ kind: DesktopRecognitionKind) -> (AppBackgroundWork, String) {
        if kind == .ocr { return (AIRuntime.shared.model(for: "ocr") == nil ? .ocr : .vision, "ocr") }
        return (.vision, "vision")
    }

    private func start(_ kind: DesktopRecognitionKind, screenshot: DesktopRecord, automatic: Bool) {
        guard let store, let hash = screenshot.imageHash else { return }
        activeKind = kind
        activeScreenshotID = screenshot.id
        let requestPrompt = kind == .vision ? AIRuntime.shared.prompt(for: "vision") : ""
        job = Task(priority: .utility) { [self] in
            defer {
                activeKind = nil
                activeScreenshotID = nil
                job = nil
                wake()
            }
            do {
                if kind == .ocr, let early = frameOCR.removeValue(forKey: screenshot.id), let frame = try? await early.value {
                    try Task.checkCancellation()
                    try await store.saveRecognition(frame.result, kind: kind, screenshot: screenshot)
                    BackgroundPower.shared.account(.ocr, subject: screenshot.id, cpuMs: frame.end.cpuMs - frame.start.cpuMs, wallMs: frame.end.wallMs - frame.start.wallMs)
                    resultRevision &+= 1
                    return
                }
                let (jpeg, evidence) = try await store.recognitionInput(screenshot) // the stored original: WebP or JPEG
                try Task.checkCancellation()
                let mark = BackgroundPower.Mark.now()
                let result: DesktopRecognitionResult
                switch kind {
                case .ocr:
                    if automatic, let previous = try await store.existingOCR(forImageHash: hash), previous.ocrLines != nil { result = previous }
                    else if AIRuntime.shared.model(for: "ocr") != nil { result = try await modelOCR(DesktopImageEncoder.jpegForModels(jpeg)) }
                    else { result = try await ocr.recognize(jpeg) }
                case .vision:
                    let reference = useOCRReference ? try await store.recognitionResults(for: screenshot.id)[.ocr] : nil
                    var context = ["app": screenshot.appName]
                    if !screenshot.windowTitle.isEmpty { context["windowTitle"] = screenshot.windowTitle }
                    if let focus = screenshot.context, focus.isProtected != true, focus.textStatus != "protected" {
                        context["focusedRole"] = focus.focusedRole
                        context["focusedLabel"] = focus.focusedLabel
                        context["selectedText"] = focus.selectedText
                    }
                    try Task.checkCancellation()
                    result = try await modelVision(DesktopImageEncoder.jpegForModels(jpeg), prompt: requestPrompt, ocrReference: reference, windowContext: context,
                                                   axEvidence: evidence ?? screenshot.context?.axEvidence)
                }
                try Task.checkCancellation()
                BackgroundPower.shared.account(Self.work(kind).0, subject: screenshot.id, since: mark)
                try await store.saveRecognition(result, kind: kind, screenshot: screenshot)
                resultRevision &+= 1
            } catch {
                guard !Task.isCancelled else { return }
                if automatic, error as? DesktopStoreError == .missingImage || error as? DesktopStoreError == .deletedRecord {
                    unreadable.insert(screenshot.id)
                } else {
                    retryAfter[kind] = Date().addingTimeInterval(300)
                }
            }
        }
    }

    // MARK: Model roles

    /// 「图像理解」 uses the configured role and sends its visual evidence through the core.
    private func modelVision(_ jpeg: Data, prompt: String, ocrReference: DesktopRecognitionResult?, windowContext: [String: String],
                             axEvidence: DesktopAXEvidence?) async throws -> DesktopRecognitionResult {
        let prepared = try DesktopVisionClient.prepare(jpeg, prompt: prompt, ocrReference: ocrReference, windowContext: windowContext,
                                                       axEvidence: axEvidence)
        let request = ChatRequest(messages: [ChatMessage(.user, prepared.instruction, images: [ChatImage(data: prepared.image)])],
                                  maxTokens: min(max(maximumTokens, 256), 8_192), temperature: 0)
        let response = try await AIRuntime.shared.client.complete(request, role: "vision", context: CallContext(feature: "vision"))
        return try DesktopVisionClient.finish(response.text, finishReason: response.finishReason,
                                              source: response.servedModel ?? "vision", prepared: prepared)
    }

    /// 「文字识别」 assigned to a model: plain transcription, no line positions (the system engine keeps those).
    private func modelOCR(_ jpeg: Data) async throws -> DesktopRecognitionResult {
        let request = ChatRequest(messages: [ChatMessage(.user, AIRuntime.shared.prompt(for: "ocr"), images: [ChatImage(data: jpeg)])],
                                  maxTokens: min(max(maximumTokens, 256), 8_192), temperature: 0)
        let response = try await AIRuntime.shared.client.complete(request, role: "ocr", context: CallContext(feature: "ocr"))
        let text = response.text.trimmingCharacters(in: .whitespacesAndNewlines)
        if response.finishReason == "length" || response.finishReason == "max_tokens" { throw DesktopRecognitionError.incompleteLayout }
        return DesktopRecognitionResult(source: response.servedModel ?? "ocr", text: text)
    }

    private static func readPolicy(_ kind: DesktopRecognitionKind, from defaults: UserDefaults) -> DesktopRecognitionPolicy {
        guard let data = defaults.data(forKey: "desktop.recognition.\(kind.rawValue)"),
              let policy = try? JSONDecoder().decode(DesktopRecognitionPolicy.self, from: data) else { return DesktopRecognitionPolicy() }
        return policy
    }
}

import AppKit
import CandidLocalization
import SwiftUI

/// The floating ball can be dragged anywhere or docked at either screen edge. Both windows
/// are non-activating panels and show on every desktop and over full-screen apps.
///
/// Click: open or close the panel. Hold: speak (voice input), release to stop. Drag: move; let go near the left or
/// right edge to dock.
@MainActor final class FloatingControl {
    static let shared = FloatingControl()
    static let ballSize: CGFloat = 48
    /// The hit area is larger than the ball's outline.
    static let margin: CGFloat = 5
    static var windowSize: CGFloat { ballSize + margin * 2 }
    /// The widest the capsule grows (voice input).
    static let capsuleMaxWidth: CGFloat = 320
    static let panelWidth: CGFloat = 300
    static let detailHeightLimit: CGFloat = 224

    private var ball: NSPanel?
    private var panel: FloatingKeyPanel?
    private var panelHeight: CGFloat = 160
    private var assistant: FloatingAssistant?
    private var outsideClicks: Any?
    private var screenObserver: NSObjectProtocol?
    private var qaObserver: NSObjectProtocol?
    private var docked: Edge?
    private var persistentVisibility = false
    private var watchingCapsule = false
    /// The ball's own square (the knob) in screen coordinates; the window grows from it toward the screen's middle.
    private var home = NSRect(x: 0, y: 0, width: FloatingControl.windowSize, height: FloatingControl.windowSize)
    var reopenMainWindow: (() -> Void)?
    enum Edge: String { case left, right }

    var isVisible: Bool { ball?.isVisible == true || panel?.isVisible == true }

    func setVisible(_ visible: Bool, session: DesktopSession, media: MediaWorkspaceStore) {
        persistentVisibility = visible
        guard visible else { closePanel(); ball?.orderOut(nil); return }
        showBall(session: session, media: media)
        Task { await assistant?.refresh() }
    }

    func toggleFromShortcut(session: DesktopSession, media: MediaWorkspaceStore) {
        if panel?.isVisible == true { closePanel(); return }
        showBall(session: session, media: media)
        openPanel(focus: true)
    }

    /// 记一笔 from the menu bar: the ball's panel with the field taking a note.
    func openNote(session: DesktopSession, media: MediaWorkspaceStore) {
        showBall(session: session, media: media)
        assistant?.noteMode = true
        openPanel(focus: true)
    }

    /// A call app took the microphone: the ball (shown just for this when the user keeps it hidden) asks next to itself.
    func offerCall(_ offer: CallOffer, session: DesktopSession, media: MediaWorkspaceStore) {
        showBall(session: session, media: media)
        assistant?.offer(offer)
        Task { await SurfaceStatus.shared.refresh() }
    }

    /// The call is over or answered elsewhere: the question goes away (and a ball shown only for it hides again).
    func withdrawCall() {
        assistant?.withdrawCall()
    }

    private func showBall(session: DesktopSession, media: MediaWorkspaceStore) {
        let assistant = FloatingAssistant.shared(session: session, media: media)
        self.assistant = assistant
        if ball == nil { makeBall(assistant); restorePosition() }
        guard ball?.isVisible != true, panel?.isVisible != true else { return }
        layoutBall()
        ball?.orderFrontRegardless()
        watchCapsule()
    }

    /// The ball hides again when it was only shown for a moment (the shortcut, a call offer) and nothing is left.
    private func hideIfTransient() {
        guard !persistentVisibility, panel?.isVisible != true, assistant?.capsule == .idle else { return }
        ball?.orderOut(nil)
    }

    // MARK: Ball window

    private func makeBall(_ assistant: FloatingAssistant) {
        let size = Self.windowSize
        let window = FloatingBallPanel(contentRect: NSRect(x: 0, y: 0, width: size, height: size),
                                       styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        Self.configure(window)
        window.acceptsMouseMovedEvents = true
        let host = BallHostingView(rootView: FloatingBallView(assistant: assistant))
        host.sizingOptions = []
        host.frame = NSRect(x: 0, y: 0, width: size, height: size)
        host.onClick = { [weak self] in self?.togglePanel() }
        host.onHoldBegan = { [weak self] in
            guard let self, let assistant = self.assistant, assistant.voiceEnabled, !assistant.session.isDemo else { return false }
            assistant.beginVoice(); return true
        }
        host.onHoldEnded = { [weak self] in self?.assistant?.endVoice() }
        host.onDrag = { [weak self] origin in self?.move(to: origin) }
        host.onDragEnded = { [weak self] in self?.dragEnded() }
        host.knobOrigin = { [weak self] in self?.home.origin }
        host.isKnob = { [weak self] point in self?.knobContains(point) ?? true }
        window.contentView = host
        self.ball = window
        qaObserver = NotificationCenter.default.addObserver(forName: QASnapshot.command, object: nil, queue: .main) { [weak self] note in
            let line = note.object as? String ?? ""
            MainActor.assumeIsolated { self?.qa(line) }
        }
        screenObserver = NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.restorePosition() }
        }
    }

    static func configure(_ window: NSPanel) {
        window.level = .floating
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        window.isOpaque = false
        window.backgroundColor = .clear
        window.hasShadow = false
        window.hidesOnDeactivate = false
        window.isMovable = false
        window.isReleasedWhenClosed = false
    }

    private func layoutBall() {
        guard let ball else { return }
        let total = (assistant?.capsuleWidth ?? Self.ballSize) + Self.margin * 2
        let x = (assistant?.anchoredRight ?? true) ? home.maxX - total : home.minX
        let frame = NSRect(x: x, y: home.minY, width: total, height: home.height)
        if frame != ball.frame { ball.setFrame(frame, display: true) }
    }

    /// Whether a point in the ball window's view hits the knob (where click, hold and drag work); the rest of a
    /// stretched capsule belongs to its own buttons.
    private func knobContains(_ point: NSPoint) -> Bool {
        guard let ball else { return true }
        let width = ball.frame.width
        let right = assistant?.anchoredRight ?? true
        return right ? point.x >= width - Self.windowSize : point.x <= Self.windowSize
    }

    /// Re-run layout and transient hiding whenever what the capsule shows changes.
    private func watchCapsule() {
        guard !watchingCapsule else { return }
        watchingCapsule = true
        withObservationTracking { _ = assistant?.capsule } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.watchingCapsule = false
                self.watchCapsule()
                self.layoutBall()
                self.hideIfTransient()
            }
        }
    }

    // MARK: Position and docking

    private func screen(for point: NSPoint) -> NSScreen? {
        NSScreen.screens.first { $0.frame.contains(point) } ?? NSScreen.main ?? NSScreen.screens.first
    }

    private func restorePosition() {
        let stored = UserDefaults.standard.string(forKey: FloatingPreferences.positionKey)?.split(separator: ",")
        var origin: NSPoint
        if let stored, stored.count >= 2, let x = Double(stored[0]), let y = Double(stored[1]),
           NSScreen.screens.contains(where: { $0.visibleFrame.insetBy(dx: -Self.windowSize, dy: -Self.windowSize).contains(NSPoint(x: x + Self.windowSize / 2, y: y + Self.windowSize / 2)) }) {
            origin = NSPoint(x: x, y: y)
            docked = stored.count > 2 ? Edge(rawValue: String(stored[2])) : nil
        } else {
            let frame = (NSScreen.main ?? NSScreen.screens.first)?.visibleFrame ?? .zero
            docked = .right
            origin = NSPoint(x: frame.maxX - Self.windowSize, y: frame.minY + frame.height * 0.3)
        }
        home.origin = origin
        settleBall()
    }

    private func savePosition() {
        let o = home.origin
        UserDefaults.standard.set("\(Int(o.x)),\(Int(o.y))" + (docked.map { "," + $0.rawValue } ?? ""), forKey: FloatingPreferences.positionKey)
    }

    /// Dragging moves the knob; the capsule follows.
    private func move(to origin: NSPoint) {
        docked = nil
        home.origin = origin
        layoutBall()
    }

    private func dragEnded() {
        guard let screen = screen(for: NSPoint(x: home.midX, y: home.midY)) else { return }
        let visible = screen.visibleFrame
        if home.midX - visible.minX < Self.windowSize { docked = .left }
        else if visible.maxX - home.midX < Self.windowSize { docked = .right }
        else { docked = nil }
        settleBall()
        savePosition()
    }

    private func settleBall() {
        guard let screen = screen(for: NSPoint(x: home.midX, y: home.midY)) else { return }
        let visible = screen.visibleFrame
        home.origin = FloatingPanelPlacement.ballOrigin(home, docked: docked, in: visible)
        assistant?.anchoredRight = FloatingPanelPlacement.anchoredRight(over: home, docked: docked, in: visible,
                                                                      width: Self.capsuleMaxWidth + Self.margin * 2)
        layoutBall()
        if panel?.isVisible == true { resolvePanelDirection(); placePanel() }
    }

    // MARK: Panel

    func togglePanel() { panel?.isVisible == true ? closePanel() : openPanel(focus: true) }

    /// The capsule grows into the panel: the panel takes the ball's corner and the ball window steps aside.
    func openPanel(focus: Bool = false) {
        guard let assistant, isVisible else { return }
        if panel == nil {
            let window = FloatingKeyPanel(contentRect: NSRect(x: 0, y: 0, width: Self.panelWidth + Self.margin * 2, height: panelHeight),
                                          styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            Self.configure(window)
            window.hasShadow = true
            let hosting = NSHostingView(rootView: FloatingPanelView(assistant: assistant, resized: { [weak self] height in self?.resize(height) }).visualStyleFromSettings())
            hosting.sizingOptions = []
            window.contentView = hosting
            panel = window
        }
        assistant.expanded = true
        if panel?.isVisible != true { resolvePanelDirection() }
        placePanel()
        if panel?.isVisible != true {
            panel?.orderFrontRegardless()
            ball?.orderOut(nil)
            SurfaceStatus.shared.opened("ball")
            Task { await assistant.refresh() }
        }
        if focus { panel?.makeKey(); assistant.requestFocus() }
        watchOutsideClicks()
    }

    func closePanel() {
        guard panel?.isVisible == true else { return }
        if assistant?.voice.phase == .listening { assistant?.voice.cancel() }
        assistant?.expanded = false
        assistant?.noteMode = false
        panel?.orderOut(nil)
        SurfaceStatus.shared.closed("ball")
        if persistentVisibility || assistant?.capsule != .idle {
            layoutBall()
            ball?.orderFrontRegardless()
        }
        if let outsideClicks { NSEvent.removeMonitor(outsideClicks) }
        outsideClicks = nil
    }

    private func resize(_ height: CGFloat) {
        let height = ceil(height)
        guard abs(height - panelHeight) > 0.5 else { return }
        panelHeight = height
        if panel?.isVisible == true { placePanel() }
    }

    private func resolvePanelDirection() {
        guard let assistant, let screen = screen(for: NSPoint(x: home.midX, y: home.midY)) else { return }
        let knob = home.insetBy(dx: Self.margin, dy: Self.margin)
        let visible = screen.visibleFrame
        assistant.panelExpandsUp = FloatingPanelPlacement.expandsUp(over: knob, in: visible,
                                                                   desiredHeight: max(panelHeight, 420))
        assistant.panelHeightLimit = assistant.panelExpandsUp ? visible.maxY - knob.minY : knob.maxY - visible.minY
    }

    /// Anchor the panel to the ball for the entire session, including when the input and answer grow.
    private func placePanel() {
        guard let panel, let screen = screen(for: NSPoint(x: home.midX, y: home.midY)) else { return }
        panel.setFrame(FloatingPanelPlacement.panelFrame(over: home.insetBy(dx: Self.margin, dy: Self.margin), in: screen.visibleFrame,
                                                        size: CGSize(width: Self.panelWidth, height: panelHeight),
                                                        anchoredRight: assistant?.anchoredRight ?? true,
                                                        expandsUp: assistant?.panelExpandsUp ?? false),
                       display: true)
    }

    /// A click anywhere outside the panel closes it (as a popover would), except while listening.
    private func watchOutsideClicks() {
        guard outsideClicks == nil else { return }
        outsideClicks = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.assistant?.voice.isActive != true else { return }
                if self.panel?.frame.contains(NSEvent.mouseLocation) == true { return }
                self.closePanel()
            }
        }
    }
}

// MARK: Self-test (QASnapshot)

extension FloatingControl {
    /// `ball …` commands. Window commands always work; state previews work in mock launches and QA instances
    /// (`--qa-snapshot-dir`), drawing a state without starting a recording, a call or the microphone.
    func qa(_ line: String) {
        guard line.hasPrefix("ball "), let assistant else { return }
        let command = String(line.dropFirst(5))
        switch command {
        case "open": openPanel(focus: true)
        case "close": closePanel()
        case "note": assistant.noteMode = true; openPanel(focus: true)
        case "hold": assistant.beginVoice()
        case "release": assistant.endVoice()
        default:
            if command.hasPrefix("draft ") { openPanel(); assistant.draft = String(command.dropFirst(6)) }
            else if command.hasPrefix("ask ") { openPanel(); assistant.draft = String(command.dropFirst(4)); Task { await assistant.ask() } }
            else if FloatingAssistant.canPreview { previewAction(command, assistant: assistant) }
        }
    }

    private func previewAction(_ command: String, assistant: FloatingAssistant) {
        let status = SurfaceStatus.shared
        switch command {
        case "dock left", "dock right":
            docked = command == "dock left" ? .left : .right
            if let screen = screen(for: NSPoint(x: home.midX, y: home.midY)) {
                home.origin.x = docked == .left ? screen.visibleFrame.minX : screen.visibleFrame.maxX - Self.windowSize
            }
            settleBall()
        case "place bottom-right":
            if let screen = screen(for: NSPoint(x: home.midX, y: home.midY)) {
                docked = .right
                home.origin = NSPoint(x: screen.visibleFrame.maxX - Self.windowSize, y: screen.visibleFrame.minY)
                settleBall()
            }
        case "recording screen": status.applyPreview("recording")
        case "recording audio": status.applyPreview("audio")
        case "recording clear": status.applyPreview("clear")
        case "call": assistant.previewCall(app: L("腾讯会议"), bundle: "com.tencent.meeting", meeting: nil)
        case "call clear": assistant.withdrawCall()
        case "voice recognizing": assistant.previewVoice(.transcribing)
        case "voice failed": assistant.previewVoice(.failed(VoiceInputError.tooShort.localizedDescription))
        case "voice clear": assistant.previewVoice(.idle)
        case "escape":
            if let panel { QASnapshot.sendKey(characters: "\u{1B}", code: 53, to: panel) }
        default:
            if command.hasPrefix("state ") {
                status.applyPreview(String(command.dropFirst(6)))
            } else if command.hasPrefix("call ") {
                assistant.previewCall(app: L("腾讯会议"), bundle: "com.tencent.meeting", meeting: String(command.dropFirst(5)))
            } else if command.hasPrefix("voice listening ") {
                assistant.previewVoice(.listening, text: String(command.dropFirst(16)))
            } else if command.hasPrefix("voice result ") {
                assistant.previewVoice(.idle, text: String(command.dropFirst(13)))
            }
        }
    }

    /// The ball and the panel as they sit on screen, drawn from the app's own windows (no screen capture permission).
    func snapshot(to url: URL) {
        let windows = [ball, panel].compactMap { $0 }.filter(\.isVisible)
        guard let first = windows.first else { return }
        let union = windows.dropFirst().reduce(first.frame) { $0.union($1.frame) }.insetBy(dx: -12, dy: -12)
        let image = NSImage(size: union.size)
        image.lockFocus()
        NSColor.windowBackgroundColor.setFill()
        NSRect(origin: .zero, size: union.size).fill()
        for window in windows {
            guard let view = window.contentView, let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { continue }
            view.cacheDisplay(in: view.bounds, to: rep)
            let rect = NSRect(x: window.frame.minX - union.minX, y: window.frame.minY - union.minY,
                              width: window.frame.width, height: window.frame.height)
            // Keep the hosting view's transparent corners over the screenshot background.
            let layer = NSImage(size: view.bounds.size)
            layer.addRepresentation(rep)
            layer.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1)
        }
        image.unlockFocus()
        guard let tiff = image.tiffRepresentation, let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) else { return }
        try? png.write(to: url)
        if ProcessInfo.processInfo.arguments.contains("--qa-ball-geometry"), let assistant {
            let isPanel = first === panel
            let offset = Self.ballSize / 2 + (isPanel ? 0 : Self.margin)
            let x = assistant.anchoredRight ? first.frame.maxX - offset : first.frame.minX + offset
            let y = isPanel && assistant.panelExpandsUp ? first.frame.minY + offset : first.frame.maxY - offset
            let fields = ["knobX": x, "knobY": y, "width": first.frame.width, "height": first.frame.height]
            if let data = try? JSONEncoder().encode(fields) {
                try? data.write(to: url.deletingPathExtension().appendingPathExtension("json"), options: .atomic)
            }
        }
    }
}

/// The ball's window never becomes key, so clicking it leaves focus where it was.
final class FloatingBallPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

/// The panel can take typing without activating Candid.
final class FloatingKeyPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
    override func cancelOperation(_ sender: Any?) { FloatingControl.shared.closePanel() }
}

/// Mouse handling for the ball: click, hold (voice), drag, hover. SwiftUI only draws it.
final class BallHostingView: NSHostingView<FloatingBallView> {
    var onClick: () -> Void = {}
    /// Returns whether holding started something (voice); otherwise the release counts as a click.
    var onHoldBegan: () -> Bool = { false }
    var onHoldEnded: () -> Void = {}
    var onDrag: (NSPoint) -> Void = { _ in }
    var onDragEnded: () -> Void = {}
    var knobOrigin: () -> NSPoint? = { nil }
    /// Whether a point (view coordinates) is on the knob; elsewhere on a stretched capsule its buttons take the click.
    var isKnob: (NSPoint) -> Bool = { _ in true }
    static let holdDelay: Duration = .milliseconds(350)

    private var pressStart: NSPoint?
    private var originStart: NSPoint?
    private var dragging = false
    private var holding = false
    private var holdTask: Task<Void, Never>?
    private var passThrough = false

    required init(rootView: FloatingBallView) { super.init(rootView: rootView) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    override func mouseDown(with event: NSEvent) {
        passThrough = !isKnob(convert(event.locationInWindow, from: nil))
        if passThrough { super.mouseDown(with: event); return }
        pressStart = NSEvent.mouseLocation
        originStart = knobOrigin()
        dragging = false; holding = false
        holdTask?.cancel()
        holdTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: Self.holdDelay)
            guard let self, !Task.isCancelled, self.pressStart != nil, !self.dragging else { return }
            self.holding = self.onHoldBegan()
        }
    }

    override func mouseDragged(with event: NSEvent) {
        if passThrough { super.mouseDragged(with: event); return }
        guard let start = pressStart, let origin = originStart, !holding else { return }
        let now = NSEvent.mouseLocation
        if !dragging, hypot(now.x - start.x, now.y - start.y) > 4 { dragging = true; holdTask?.cancel() }
        if dragging { onDrag(NSPoint(x: origin.x + now.x - start.x, y: origin.y + now.y - start.y)) }
    }

    override func mouseUp(with event: NSEvent) {
        if passThrough { passThrough = false; super.mouseUp(with: event); return }
        holdTask?.cancel()
        defer { pressStart = nil; dragging = false; holding = false }
        if holding { onHoldEnded() } else if dragging { onDragEnded() } else { onClick() }
    }

    override func rightMouseDown(with event: NSEvent) {
        if isKnob(convert(event.locationInWindow, from: nil)) { onClick() } else { super.rightMouseDown(with: event) }
    }
}

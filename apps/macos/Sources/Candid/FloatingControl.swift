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
    static let ballSize: CGFloat = 38
    /// The hit area is larger than the ball's outline.
    static let margin: CGFloat = 5
    static var windowSize: CGFloat { ballSize + margin * 2 }
    static let panelWidth: CGFloat = 340
    static let detailHeightLimit: CGFloat = 224

    private var ball: NSPanel?
    private var panel: FloatingKeyPanel?
    private var panelHeight: CGFloat = 200
    private var assistant: FloatingAssistant?
    private var outsideClicks: Any?
    private var screenObserver: NSObjectProtocol?
    private var qaObserver: NSObjectProtocol?
    private var docked: Edge?
    private var persistentVisibility = false
    private var watchingData = false
    var reopenMainWindow: (() -> Void)?
    enum Edge: String { case left, right }

    var isVisible: Bool { ball?.isVisible == true }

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

    private func showBall(session: DesktopSession, media: MediaWorkspaceStore) {
        guard !isVisible else { return }
        let assistant = FloatingAssistant.shared(session: session, media: media)
        self.assistant = assistant
        if ball == nil { makeBall(assistant) }
        restorePosition()
        ball?.orderFrontRegardless()
        watchData()
    }

    // MARK: Ball window

    private func makeBall(_ assistant: FloatingAssistant) {
        let size = Self.windowSize
        let window = FloatingBallPanel(contentRect: NSRect(x: 0, y: 0, width: size, height: size),
                                       styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        Self.configure(window)
        let host = BallHostingView(rootView: FloatingBallView(assistant: assistant))
        host.frame = NSRect(x: 0, y: 0, width: size, height: size)
        host.onClick = { [weak self] in self?.togglePanel() }
        host.onHoldBegan = { [weak self] in
            guard let self, let assistant = self.assistant, assistant.voiceEnabled, !assistant.session.isDemo else { return false }
            assistant.beginVoice(); return true
        }
        host.onHoldEnded = { [weak self] in self?.assistant?.endVoice() }
        host.onDrag = { [weak self] origin in self?.move(to: origin) }
        host.onDragEnded = { [weak self] in self?.dragEnded() }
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

    // MARK: Position and docking

    private func screen(for point: NSPoint) -> NSScreen? {
        NSScreen.screens.first { $0.frame.contains(point) } ?? NSScreen.main ?? NSScreen.screens.first
    }

    private func restorePosition() {
        guard let ball else { return }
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
        ball.setFrameOrigin(origin)
        if let screen = screen(for: NSPoint(x: ball.frame.midX, y: ball.frame.midY)) {
            settleBall(in: screen.visibleFrame)
        }
    }

    private func savePosition() {
        guard let ball else { return }
        let o = ball.frame.origin
        UserDefaults.standard.set("\(Int(o.x)),\(Int(o.y))" + (docked.map { "," + $0.rawValue } ?? ""), forKey: FloatingPreferences.positionKey)
    }

    private func move(to origin: NSPoint) {
        docked = nil
        ball?.setFrameOrigin(origin)
        if panel?.isVisible == true { placePanel() }
    }

    private func dragEnded() {
        guard let ball, let screen = screen(for: NSPoint(x: ball.frame.midX, y: ball.frame.midY)) else { return }
        let visible = screen.visibleFrame
        if ball.frame.midX - visible.minX < Self.windowSize { docked = .left }
        else if visible.maxX - ball.frame.midX < Self.windowSize { docked = .right }
        else { docked = nil }
        settleBall(in: visible)
        savePosition()
    }

    private func settleBall(in visible: NSRect) {
        guard let ball else { return }
        let origin = FloatingPanelPlacement.ballOrigin(ball.frame, docked: docked, in: visible)
        ball.setFrameOrigin(origin)
        if panel?.isVisible == true { placePanel() }
    }

    // MARK: Panel

    func togglePanel() { panel?.isVisible == true ? closePanel() : openPanel(focus: true) }

    func openPanel(focus: Bool = false) {
        guard let assistant, isVisible else { return }
        if panel == nil {
            let window = FloatingKeyPanel(contentRect: NSRect(x: 0, y: 0, width: Self.panelWidth, height: panelHeight),
                                          styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            Self.configure(window)
            window.hasShadow = true
            let hosting = NSHostingView(rootView: FloatingPanelView(assistant: assistant, resized: { [weak self] height in self?.resize(height) }).visualStyleFromSettings())
            window.contentView = hosting
            panel = window
        }
        assistant.expanded = true
        placePanel()
        if panel?.isVisible != true {
            panel?.orderFrontRegardless()
            Task { await assistant.refresh() }
        }
        if focus { panel?.makeKey(); assistant.requestFocus() }
        watchOutsideClicks()
    }

    func closePanel() {
        guard panel?.isVisible == true else { return }
        if assistant?.voice.phase == .listening { assistant?.voice.cancel() }
        assistant?.expanded = false
        assistant?.showingSettings = false
        panel?.orderOut(nil)
        if !persistentVisibility { ball?.orderOut(nil) }
        if let outsideClicks { NSEvent.removeMonitor(outsideClicks) }
        outsideClicks = nil
    }

    private func resize(_ height: CGFloat) {
        let height = ceil(height)
        guard abs(height - panelHeight) > 0.5 else { return }
        panelHeight = height
        if panel?.isVisible == true { placePanel() }
    }

    /// Beside the ball, on the side with more room, top edges aligned and kept on screen.
    private func placePanel() {
        guard let ball, let panel, let screen = screen(for: NSPoint(x: ball.frame.midX, y: ball.frame.midY)) else { return }
        panel.setFrame(FloatingPanelPlacement.panelFrame(around: ball.frame, in: screen.visibleFrame,
                                                        size: CGSize(width: Self.panelWidth, height: panelHeight)),
                       display: true)
    }

    /// A click anywhere outside the ball and the panel closes the panel (as a popover would), except while listening.
    private func watchOutsideClicks() {
        guard outsideClicks == nil else { return }
        outsideClicks = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.assistant?.voice.isActive != true else { return }
                let point = NSEvent.mouseLocation
                if self.panel?.frame.contains(point) == true || self.ball?.frame.contains(point) == true { return }
                self.closePanel()
            }
        }
    }

    // MARK: Badge refresh

    /// The pending count follows the core: re-read when its data changes.
    private func watchData() {
        guard !watchingData else { return }
        watchingData = true
        withObservationTracking { _ = TimelineService.shared.dataVersion } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.watchingData = false
                guard self.isVisible else { return }
                self.watchData()
                await self.assistant?.refresh()
            }
        }
    }
}

// MARK: Self-test (QASnapshot)

extension FloatingControl {
    /// Window commands work with the native control. Voice samples are limited to mock sessions.
    func qa(_ line: String) {
        guard line.hasPrefix("ball "), let assistant else { return }
        let command = String(line.dropFirst(5))
        switch command {
        case "open": openPanel(focus: true)
        case "close": closePanel()
        case "settings": openPanel(); assistant.showingSettings = true
        case "hold": assistant.beginVoice()
        case "release": assistant.endVoice()
        case "continue": assistant.continueInAI()
        default:
            if command.hasPrefix("draft ") { openPanel(); assistant.draft = String(command.dropFirst(6)); assistant.draftFromVoice = true }
            else if command.hasPrefix("ask ") { openPanel(); assistant.draft = String(command.dropFirst(4)); Task { await assistant.ask() } }
            else if assistant.session.isDemo { mockAction(command, assistant: assistant) }
        }
    }

    private func mockAction(_ command: String, assistant: FloatingAssistant) {
        switch command {
        case "dock left", "dock right":
            guard let ball, let screen = screen(for: NSPoint(x: ball.frame.midX, y: ball.frame.midY)) else { return }
            docked = command == "dock left" ? .left : .right
            settleBall(in: screen.visibleFrame)
        case "recording screen": assistant.previewRecording(.recording)
        case "recording audio": assistant.previewRecording(.recordingAudio)
        case "recording clear": assistant.previewRecording(nil)
        case "voice recognizing":
            assistant.previewVoice(.transcribing)
        case "voice failed":
            assistant.previewVoice(.failed(VoiceInputError.tooShort.localizedDescription))
        case "voice clear":
            assistant.previewVoice(.idle)
        case "escape":
            if let panel { QASnapshot.sendKey(characters: "\u{1B}", code: 53, to: panel) }
        default:
            if command.hasPrefix("voice listening ") {
                openPanel()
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
    static let holdDelay: Duration = .milliseconds(350)

    private var pressStart: NSPoint?
    private var originStart: NSPoint?
    private var dragging = false
    private var holding = false
    private var holdTask: Task<Void, Never>?

    required init(rootView: FloatingBallView) { super.init(rootView: rootView) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    override func mouseDown(with event: NSEvent) {
        pressStart = NSEvent.mouseLocation
        originStart = window?.frame.origin
        dragging = false; holding = false
        holdTask?.cancel()
        holdTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: Self.holdDelay)
            guard let self, !Task.isCancelled, self.pressStart != nil, !self.dragging else { return }
            self.holding = self.onHoldBegan()
        }
    }

    override func mouseDragged(with event: NSEvent) {
        guard let start = pressStart, let origin = originStart, !holding else { return }
        let now = NSEvent.mouseLocation
        if !dragging, hypot(now.x - start.x, now.y - start.y) > 4 { dragging = true; holdTask?.cancel() }
        if dragging { onDrag(NSPoint(x: origin.x + now.x - start.x, y: origin.y + now.y - start.y)) }
    }

    override func mouseUp(with event: NSEvent) {
        holdTask?.cancel()
        defer { pressStart = nil; dragging = false; holding = false }
        if holding { onHoldEnded() } else if dragging { onDragEnded() } else { onClick() }
    }

    override func rightMouseDown(with event: NSEvent) { onClick() }
}

import AppKit
import Foundation

/// QA only, enabled by `--qa-snapshot-dir DIR`. Views handle navigation such as `page today`, `page review`,
/// `page about-me`, `page review-media`, and `settings data`. The `shot NAME`, `ballshot NAME`, `menushot NAME` and
/// `iconshot NAME` (the menu bar icon) commands render app-owned views to DIR/NAME.png without screen recording
/// permission; `callshot NAME` shows the floating ball asking 「录这场会？」 and shoots it. `menu state …` and
/// `ball state …` (FloatingControl.qa) preview a capture state without changing real capture.
/// Mock launches can resize the main window and send it Tab or Return for focus checks.
@MainActor enum QASnapshot {
    static let command = Notification.Name("Candid.qaCommand")
    /// A QA instance renders while hidden; it must not pause timeline loading.
    static var isActive: Bool { timer != nil }
    private(set) static var settingsRoute: String?
    private static var timer: Timer?
    private static var directory: URL?
    private static var handlingRequest = false
    static weak var statusItem: StatusItemController?

    static func startIfRequested(arguments: [String] = ProcessInfo.processInfo.arguments) {
        // `--qa-floating-dir` drives the floating ball the same way, keeping the real model settings.
        guard let index = arguments.firstIndex(of: "--qa-snapshot-dir") ?? arguments.firstIndex(of: "--qa-floating-dir"), index + 1 < arguments.count else { return }
        let directory = URL(fileURLWithPath: arguments[index + 1], isDirectory: true)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        self.directory = directory
        timer = Timer.scheduledTimer(withTimeInterval: 0.4, repeats: true) { _ in
            MainActor.assumeIsolated { poll(directory) }
        }
    }

    private static func poll(_ directory: URL) {
        let request = directory.appendingPathComponent("request")
        guard !handlingRequest, let text = try? String(contentsOf: request, encoding: .utf8) else { return }
        try? FileManager.default.removeItem(at: request)
        handlingRequest = true
        Task {
            defer { handlingRequest = false }
            for line in text.split(separator: "\n").map({ $0.trimmingCharacters(in: .whitespaces) }) where !line.isEmpty {
                let parts = line.split(separator: " ", maxSplits: 1)
                if parts.count == 2, ["shot", "ballshot", "menushot", "callshot", "iconshot"].contains(parts[0]) {
                    let name = parts[1].replacingOccurrences(of: "/", with: "_")
                    let output = directory.appendingPathComponent(name + ".png")
                    switch parts[0] {
                    case "ballshot": FloatingControl.shared.snapshot(to: output)
                    case "menushot": await statusItem?.snapshot(to: output)
                    case "iconshot": statusItem?.iconSnapshot(to: output)
                    // The ball asking about a call, as CallRecordingReminder makes it, with a placeholder app name.
                    case "callshot":
                        NotificationCenter.default.post(name: command, object: "ball call")
                        try? await Task.sleep(for: .milliseconds(500))
                        FloatingControl.shared.snapshot(to: output)
                    default: write(output)
                    }
                } else {
                    if line.hasPrefix("settings ") { settingsRoute = String(line.dropFirst(9)) }
                    if line.hasPrefix("menu state ") {
                        SurfaceStatus.shared.applyPreview(String(line.dropFirst(11)))
                    }
                    if !handleMockWindow(line) { NotificationCenter.default.post(name: command, object: line) }
                    // Let SwiftUI commit the navigation before a following screenshot in the same request.
                    try? await Task.sleep(for: .milliseconds(400))
                }
            }
        }
    }

    private static var mainWindow: NSWindow? {
        NSApp.windows.first(where: { $0.isVisible && $0.contentView != nil &&
            $0.identifier?.rawValue.hasPrefix("desktop") == true })
            ?? NSApp.windows.first(where: { $0.isVisible && $0.contentView != nil && $0.frame.width > 600 })
    }

    private static func handleMockWindow(_ line: String) -> Bool {
        // Any QA instance may shrink its own window (the real-copy smoke run shoots Today at minimum size);
        // synthetic key presses stay mock-only.
        if line == "size minimum" || line == "window minimum", let window = mainWindow {
            window.setContentSize(window.contentMinSize)
            return true
        }
        // A tall window so a long settings page fits in one shot; the content is whatever the page shows.
        if line == "size tall", let window = mainWindow {
            window.setContentSize(NSSize(width: window.frame.width, height: 2400))
            return true
        }
        // A named size (「size 1440x900」) for comparing a page with its mockup at the same window size.
        if line.hasPrefix("size "), let window = mainWindow {
            let parts = line.dropFirst(5).split(separator: "x").compactMap { Double($0) }
            if parts.count == 2 {
                window.setContentSize(NSSize(width: max(parts[0], window.contentMinSize.width), height: max(parts[1], window.contentMinSize.height)))
                return true
            }
        }
        guard ProcessInfo.processInfo.arguments.contains("--mock"), let window = mainWindow else { return false }
        let key: (characters: String, code: UInt16)
        switch line {
        case "key tab": key = ("\t", 48)
        case "key return": key = ("\r", 36)
        default: return false
        }
        sendKey(characters: key.characters, code: key.code, to: window)
        return true
    }

    static func sendKey(characters: String, code: UInt16, to window: NSWindow) {
        if let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                        windowNumber: window.windowNumber, context: nil, characters: characters,
                                        charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code) {
            window.sendEvent(event)
        }
    }

    private static func write(_ url: URL) {
        guard let window = mainWindow,
              let view = window.contentView?.superview ?? window.contentView else { return }
        write(view: view, to: url)
    }

    static func writeContextStatus(_ fields: [String: Any]) {
        guard ContextPreview.shared.canDrive || ContextPreview.canDriveLive, let directory,
              let data = try? JSONSerialization.data(withJSONObject: fields, options: [.prettyPrinted, .sortedKeys]) else { return }
        try? data.write(to: directory.appendingPathComponent("context-status.json"), options: .atomic)
    }

    static func write(view: NSView, to url: URL) {
        view.layoutSubtreeIfNeeded()
        guard let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return }
        view.cacheDisplay(in: view.bounds, to: rep)
        try? rep.representation(using: .png, properties: [:])?.write(to: url)
    }
}

import AppKit
import Foundation

/// QA only, enabled by `--qa-snapshot-dir DIR`. Polls DIR/request for one line:
/// `ballshot NAME` renders the floating ball and its panel; `shot NAME` renders this app's own window into DIR/NAME.png (no screen
/// capture permission involved); other lines are posted as `qaCommand` for the
/// views to apply (`page timeline`, `mode rhythm`, `open`, `close`, `step 1`, `search 预算`, `settings data`).
@MainActor enum QASnapshot {
    static let command = Notification.Name("Candid.qaCommand")
    /// A QA instance renders while hidden; it must not pause timeline loading.
    static var isActive: Bool { timer != nil }
    private(set) static var settingsRoute: String?
    private static var timer: Timer?
    private static var pending: [String] = []

    static func startIfRequested(arguments: [String] = ProcessInfo.processInfo.arguments) {
        // `--qa-floating-dir` drives the floating ball the same way, keeping the real model settings.
        guard let index = arguments.firstIndex(of: "--qa-snapshot-dir") ?? arguments.firstIndex(of: "--qa-floating-dir"), index + 1 < arguments.count else { return }
        let directory = URL(fileURLWithPath: arguments[index + 1], isDirectory: true)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        timer = Timer.scheduledTimer(withTimeInterval: 0.4, repeats: true) { _ in
            MainActor.assumeIsolated { poll(directory) }
        }
    }

    private static func poll(_ directory: URL) {
        let request = directory.appendingPathComponent("request")
        if let text = try? String(contentsOf: request, encoding: .utf8) {
            try? FileManager.default.removeItem(at: request)
            pending.append(contentsOf: text.split(separator: "\n").map {
                $0.trimmingCharacters(in: .whitespaces)
            }.filter { !$0.isEmpty })
        }
        // Give SwiftUI a turn to install the destination before applying its disclosure or taking a screenshot.
        guard !pending.isEmpty else { return }
        let line = pending.removeFirst()
        if line.hasPrefix("shot ") {
            let name = String(line.dropFirst(5)).replacingOccurrences(of: "/", with: "_")
            write(directory.appendingPathComponent(name + ".png"))
        } else if line.hasPrefix("ballshot ") {
            let name = String(line.dropFirst(9)).replacingOccurrences(of: "/", with: "_")
            FloatingControl.shared.snapshot(to: directory.appendingPathComponent(name + ".png"))
        } else {
            if line.hasPrefix("settings ") { settingsRoute = String(line.dropFirst(9)) }
            NotificationCenter.default.post(name: command, object: line)
        }
    }

    private static func write(_ url: URL) {
        guard let window = NSApp.windows.first(where: { $0.isVisible && $0.contentView != nil && $0.frame.width > 600 }),
              let view = window.contentView?.superview ?? window.contentView,
              let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return }
        view.cacheDisplay(in: view.bounds, to: rep)
        try? rep.representation(using: .png, properties: [:])?.write(to: url)
    }
}

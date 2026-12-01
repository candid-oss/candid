import CandidClient
import Foundation
import Observation

/// Shares one synthetic collection between the main window and the floating panel.
@MainActor @Observable final class ContextPreview {
    static let shared = ContextPreview(arguments: ProcessInfo.processInfo.arguments)

    let day: Date
    private(set) var revision = 0
    private(set) var samples: ContextSamples?

    init(arguments: [String], day: Date = Date()) {
        self.day = day
        let scenario: ContextSamples.Scenario = arguments.contains("--onboarding") ? .cold : .normal
        if arguments.contains("--mock") { samples = ContextSamples(scenario, day: day) }
    }

    var enabled: Bool { samples != nil }
    var canDrive: Bool { enabled && QASnapshot.isActive }
    var todayKey: String { ContextDates.key(day) }

    static var canDriveLive: Bool {
        QASnapshot.isActive && ProcessInfo.processInfo.arguments.contains("--qa-snapshot-dir")
            && !ProcessInfo.processInfo.arguments.contains("--mock")
    }

    func select(_ scenario: ContextSamples.Scenario) {
        guard samples != nil else { return }
        samples = ContextSamples(scenario, day: day)
        revision += 1
    }

    func didStartRecording() {
        guard samples != nil else { return }
        samples = ContextSamples(.noModel, day: day, hasSavedResults: false)
        revision += 1
    }
}

extension Notification.Name {
    static let candidContextThread = Notification.Name("candid.context.thread")
    static let candidContextSettings = Notification.Name("candid.context.settings")
    static let candidContextEvidence = Notification.Name("candid.context.evidence")
}

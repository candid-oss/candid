import AppKit
import CandidLocalization
import Foundation
import SwiftUI
import Testing
@testable import Candid

/// Optional rendering pass over the same SwiftUI views, independently of the App shell.
@Suite(.serialized) @MainActor struct ContextViewSnapshots {
    @Test func renderSyntheticSurfaces() async throws {
        guard let output = ProcessInfo.processInfo.environment["CANDID_CONTEXT_QA_DIR"] else { return }
        let directory = URL(fileURLWithPath: output, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        _ = NSApplication.shared
        let dark = ProcessInfo.processInfo.environment["CANDID_CONTEXT_QA_DARK"] == "1"
        let date = ContextDates.timestamp(1796192460000)
        for scenario in ContextSamples.Scenario.allCases {
            let sample = ContextSamples(scenario)
            let base = directory.appendingPathComponent(scenario.rawValue)
            try await capture(
                ContextTodayView(channel: sample.channel, evidence: sample.evidence, day: .constant(date),
                                 todayKey: ContextSamples.day, modelConfigured: scenario.modelConfigured,
                                 recordingStarted: scenario.recordingStarted, openModel: {}, openSources: {},
                                 startRecording: {}, openReview: { _ in }),
                to: base.appendingPathExtension("today.png"), dark: dark, sample: sample, after: ["today", "coldstart", "loops"]
            )
            try await capture(
                ContextAboutView(channel: sample.channel, evidence: sample.evidence,
                                 modelConfigured: scenario.modelConfigured, openModel: {}, openSources: {},
                                 openReview: { _, _ in }, openProfile: {}),
                to: base.appendingPathExtension("about.png"), dark: dark, sample: sample, after: ["about_me"]
            )
            try await capture(
                ContextFloatingView(channel: sample.channel, evidence: sample.evidence,
                                    recordingStarted: scenario.recordingStarted, modelConfigured: scenario.modelConfigured,
                                    openModel: {}, openSources: {}, startRecording: {}, openThread: { _ in })
                    .padding(Space.m),
                to: base.appendingPathExtension("ball.png"), dark: dark, sample: sample, after: ["now"],
                size: CGSize(width: FloatingControl.panelWidth, height: 280)
            )
        }
        let sample = ContextSamples(.gap)
        let item = try #require(try await sample.channel.read(.loops(owner: .me)).items.first)
        let ref = try #require(item.refs.first)
        try await capture(
            ContextReviewEvidenceView(ref: ref, evidence: sample.evidence, returnToOrigin: {}).padding(Space.page),
            to: directory.appendingPathComponent("review-evidence.png"), dark: dark, sample: sample, after: ["evidence"]
        )
        try await capture(
            ContextAttentionView(channel: sample.channel, evidence: sample.evidence, openReview: nil, close: {})
                .padding(Space.xs),
            to: directory.appendingPathComponent("ball-question.png"), dark: dark, sample: sample, after: ["attention"],
            size: CGSize(width: FloatingControl.panelWidth, height: 280)
        )
    }

    private func capture<V: View>(
        _ content: V, to url: URL, dark: Bool, sample: ContextSamples, after requests: Set<String>,
        size: CGSize = CGSize(width: 1100, height: 700)
    ) async throws {
        let root = content
            .environment(\.colorScheme, dark ? .dark : .light)
            .environment(\.locale, Locale(identifier: Localization.language.rawValue))
            .frame(width: size.width, height: size.height, alignment: .topLeading)
            .background { WindowBackdrop(tint: .accentColor) }
        let hosting = NSHostingView(rootView: root)
        let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: [.borderless],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = hosting
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.setFrameOrigin(CGPoint(x: -1400, y: -900))
        window.orderBack(nil)
        defer { window.close() }
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !(await sample.finished(requests)) && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(40))
        }
        try #require(await sample.finished(requests), "Snapshot never issued its reads: \(url.lastPathComponent)")
        try await Task.sleep(for: .milliseconds(180))
        hosting.layoutSubtreeIfNeeded()
        let bitmap = try #require(hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds))
        hosting.cacheDisplay(in: hosting.bounds, to: bitmap)
        try #require(bitmap.representation(using: .png, properties: [:])).write(to: url)
    }
}

import CandidClient
import CandidLocalization
import SwiftUI

/// The right column of the detail (300 pt, docs/design/timeline.md#timeline-sizes). Organized: what the
/// segment was about (main line, three lines), what it left (outputs, what is still open),
/// the facts (length, where it went in between) and the first AI prompts sent meanwhile. Not organized: the windows
/// it spent time in, in place of the main line, so the column is never empty.
struct TimelineSegmentSidebar: View {
    let segment: TimelineSegment
    let prompts: [TimelinePromptMark]
    let recordings: [TimelineEpisode]
    let onOpen: (TimelineTarget) -> Void
    var screenshotEvidence: ScreenshotEvidenceView?

    private var alongside: [TimelinePromptMark] {
        prompts.filter { $0.kind != .work && segment.contains($0.start) }
    }

    var hasContent: Bool {
        screenshotEvidence != nil || segment.curated || !distinctWindows.isEmpty
            || !segment.away.isEmpty || !alongside.isEmpty || !recordings.isEmpty
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if let screenshotEvidence { screenshotEvidence.id(screenshotEvidence.screenshot.id) }
                if segment.curated, let block = segment.block {
                    section(L("这段在做什么")) {
                        Text(block.main ?? "").typography(.body).lineSpacing(2).lineLimit(3)
                            .textSelection(.enabled).help(block.main ?? "")
                    }
                    if !block.outputs.isEmpty || !block.pending.isEmpty || !block.steps.isEmpty {
                        section(L("留下了什么")) { left(block) }
                    }
                } else if !distinctWindows.isEmpty {
                    section(L("这段的窗口")) {
                        VStack(spacing: 0) {
                            ForEach(Array(distinctWindows.prefix(4).enumerated()), id: \.offset) { index, window in
                                row(window.title, window.seconds.spokenDuration, first: index == 0, titleProminent: true)
                            }
                        }
                    }
                }
                let side = segment.curated ? (segment.block?.side ?? []) : []
                if !segment.away.isEmpty || !side.isEmpty {
                    section(L("概况")) {
                        VStack(spacing: 0) {
                            if !segment.away.isEmpty {
                                row(L("中途切走"), segment.away.prefix(3).map { "\($0.name) \($0.seconds.spokenDuration)" }.joined(separator: L("、")), first: true)
                            }
                            if !side.isEmpty {
                                row(L("顺带"), side.prefix(2).map(\.topic).joined(separator: L("、")), first: segment.away.isEmpty)
                            }
                        }
                    }
                }
                if !alongside.isEmpty || !recordings.isEmpty {
                    section(L("同一时间问 AI")) {
                        VStack(alignment: .leading, spacing: 2) {
                            ForEach(alongside.prefix(3)) { mark in
                                FactRow(systemImage: "sparkle", tint: AIGradient.colors[1], title: mark.preview ?? L("AI 指令"),
                                        detail: nil) { onOpen(.prompt(mark.id)) }
                            }
                            if alongside.count > 3 {
                                Text(L("还有 %@ 条", alongside.count - 3)).typography(.secondary).foregroundStyle(.secondary)
                            }
                            ForEach(recordings) { audio in
                                FactRow(systemImage: "waveform", tint: MediaGlyph.tint(.audio), title: audio.title,
                                        detail: "\(audio.start.clockText)–\(audio.end.clockText)") { onOpen(.episode(audio.id)) }
                            }
                        }
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 14).padding(.vertical, 12)
        }
        .scrollIndicators(.never)
    }

    private var distinctWindows: [(title: String, seconds: TimeInterval)] {
        let windows = segment.windows
        if windows.count == 1, let only = windows.first, segment.title.hasSuffix(only.title) { return [] }
        return windows
    }

    /// Outputs and open ends in the block's own words; without either, its first steps. Counts of screenshots or
    /// prompts are not outputs and are not listed.
    @ViewBuilder private func left(_ block: ContextTimelineBlock) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Array(block.outputs.prefix(3).enumerated()), id: \.offset) { _, output in
                bullet(output.statement)
            }
            ForEach(Array(block.pending.prefix(2).enumerated()), id: \.offset) { _, pending in
                bullet(L("待续：%@", pending))
            }
            if block.outputs.isEmpty && block.pending.isEmpty {
                ForEach(Array(block.steps.prefix(2).enumerated()), id: \.offset) { _, step in bullet(step) }
            }
        }
    }

    private func bullet(_ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text("•").foregroundStyle(.tertiary)
            Text(text).lineLimit(2).help(text)
        }
        .typography(.secondary)
    }

    private func row(_ title: String, _ value: String, first: Bool, titleProminent: Bool = false) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(title).foregroundStyle(titleProminent ? .primary : .secondary).lineLimit(1)
                .layoutPriority(titleProminent ? 1 : 2)
            Spacer(minLength: 6)
            Text(value).foregroundStyle(titleProminent ? .secondary : .primary).lineLimit(1).truncationMode(.tail)
                .monospacedDigit().layoutPriority(titleProminent ? 2 : 1)
        }
        .typography(.secondary)
        .padding(.vertical, 5)
        .overlay(alignment: .top) { if !first { HairlineDivider() } }
        .help("\(title) · \(value)")
    }

    private func section<Content: View>(_ title: String, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).typography(.caption, .semibold).foregroundStyle(.secondary)
            content()
        }
    }
}

import CandidClient
import CandidLocalization
import Foundation

/// What the detail panel shows: the organized block under the playhead (docs/specs/curation.md#context-block-rules),
/// or, where organizing has not cut one yet (the last minutes, a day without blocks), the app window there.
/// The block's words come from the core (`day_timeline`); the screenshots and app time come from the timeline scene.
struct TimelineSegment: Equatable {
    let id: String
    let start: Date
    let end: Date
    /// The block from the core, read or not. Nil when the segment is one app window.
    let block: ContextTimelineBlock?
    /// The segment's screen time: its own spans, and short stretches in other apps (中途切走) as interruptions.
    let episode: TimelineEpisode

    /// Organizing has read this block: it has a name and a main line.
    var curated: Bool { block?.read == true && block?.main != nil }

    /// The organized name; without one, 「应用 · 窗口名」 (the core's label for a block, or the window itself).
    var title: String {
        if curated, let title = block?.title, !title.isEmpty { return title }
        if let label = block?.label, !label.isEmpty { return label }
        let window = episode.title
        return window.isEmpty || window == episode.appName ? episode.appName : "\(episode.appName) · \(window)"
    }

    var duration: TimeInterval { end.timeIntervalSince(start) }

    /// Apps by screen time inside the segment, longest first.
    var apps: [(bundleID: String, name: String, seconds: TimeInterval)] {
        var totals: [String: (String, TimeInterval)] = [:]
        for span in episode.spans {
            let current = totals[span.bundleID] ?? (span.appName, 0)
            totals[span.bundleID] = (current.0, current.1 + span.duration)
        }
        return totals.map { ($0.key, $0.value.0, $0.value.1) }.sorted { $0.seconds > $1.seconds }
    }

    /// Windows by screen time, for a segment organizing has not read (「这段的窗口」).
    var windows: [(title: String, seconds: TimeInterval)] {
        var totals: [String: TimeInterval] = [:]
        for span in episode.spans {
            let title = span.title.isEmpty ? span.appName : span.title
            totals[title, default: 0] += span.duration
        }
        return totals.map { ($0.key, $0.value) }.sorted { $0.1 == $1.1 ? $0.0 < $1.0 : $0.1 > $1.1 }
    }

    /// Time spent in other apps inside the segment, longest first: 「微信 2 分」.
    var away: [(name: String, seconds: TimeInterval)] {
        var totals: [String: TimeInterval] = [:]
        for stretch in episode.interruptions { totals[stretch.appName, default: 0] += stretch.duration }
        return totals.map { ($0.key, $0.value) }.sorted { $0.1 > $1.1 }
    }

    func contains(_ date: Date) -> Bool { date >= start && date < end }

    /// The block under `date`; else the app window there; else the nearest block; else the nearest window.
    static func at(_ date: Date, blocks: [ContextTimelineBlock], scene: TimelineScene) -> TimelineSegment? {
        let ranges = blocks.map { (block: $0, start: ContextDates.timestamp($0.start), end: ContextDates.timestamp($0.end)) }
        if let hit = ranges.first(where: { date >= $0.start && date < $0.end }),
           let segment = make(hit.block, start: hit.start, end: hit.end, scene: scene) {
            return segment
        }
        let apps = scene.episodes.filter { $0.kind == .app }
        // A text observation can have zero duration. At a shared boundary the newly started
        // window is the intended target, including an observation with no following sample.
        if let episode = apps.last(where: { $0.start == date || $0.contains(date) }) { return window(episode) }
        let nearestWindow = apps.min { left, right in
            let leftDistance = distance(left.start, left.end, date)
            let rightDistance = distance(right.start, right.end, date)
            return leftDistance == rightDistance ? left.start > right.start : leftDistance < rightDistance
        }
        let nearest = ranges.min { distance($0.start, $0.end, date) < distance($1.start, $1.end, date) }
        if let nearest, let segment = make(nearest.block, start: nearest.start, end: nearest.end, scene: scene) {
            let windowDistance = nearestWindow.map { distance($0.start, $0.end, date) } ?? .infinity
            if distance(nearest.start, nearest.end, date) <= windowDistance { return segment }
        }
        return nearestWindow.map(window)
    }

    private static func distance(_ start: Date, _ end: Date, _ date: Date) -> TimeInterval {
        date < start ? start.timeIntervalSince(date) : date >= end ? date.timeIntervalSince(end) : 0
    }

    private static func window(_ episode: TimelineEpisode) -> TimelineSegment {
        TimelineSegment(id: episode.id, start: episode.start, end: episode.end, block: nil, episode: episode)
    }

    private static func make(_ block: ContextTimelineBlock, start: Date, end: Date, scene: TimelineScene) -> TimelineSegment? {
        var spans: [TimelineSpan] = [], away: [TimelineSpan] = []
        for episode in scene.episodes where episode.kind == .app && episode.end > start && episode.start < end {
            spans += episode.spans.filter { $0.start >= start && $0.start < end }
            away += episode.interruptions.filter { $0.start >= start && $0.start < end }
        }
        guard !spans.isEmpty else { return nil }
        spans.sort { $0.start < $1.start }
        away.sort { $0.start < $1.start }
        return TimelineSegment(id: block.id, start: start, end: end, block: block,
                               episode: TimelineEpisode(spans: spans, interruptions: away))
    }
}

/// A block as the organizing lane draws it: its span, name and the first sentence of its main line.
struct TimelineBlockMark: Identifiable, Equatable {
    let id: String
    let start: Date
    let end: Date
    let title: String
    /// One line under the name: the main line's first sentence (at most 24 characters by the reading rules).
    let line: String?

    init(_ block: ContextTimelineBlock) {
        id = block.id
        start = ContextDates.timestamp(block.start)
        end = ContextDates.timestamp(block.end)
        title = block.title ?? block.label ?? ""
        line = block.main.map(Self.firstSentence)
    }

    init(id: String, start: Date, end: Date, title: String, line: String?) {
        self.id = id; self.start = start; self.end = end; self.title = title; self.line = line
    }

    static func firstSentence(_ text: String) -> String {
        // 。！？； and their ASCII forms end a sentence.
        let stops: Set<Character> = ["\u{3002}", "\u{FF01}", "\u{FF1F}", "\u{FF1B}", "!", "?", ";", "\n"]
        let cut = text.firstIndex { stops.contains($0) } ?? text.endIndex
        return String(text[..<cut]).trimmingCharacters(in: .whitespaces)
    }

    /// Level of detail at a width (docs/design/timeline.md#timeline-sizes): a plain colour under 56 pt, the
    /// name from 56 pt, the name and one line of the main line from 110 pt.
    enum Detail: Equatable { case block, title, titleAndLine }
    static func detail(width: CGFloat) -> Detail { width < 56 ? .block : width < 110 ? .title : .titleAndLine }
}

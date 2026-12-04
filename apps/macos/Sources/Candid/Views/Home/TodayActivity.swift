import CandidClient
import CandidLocalization
import DesktopCore
import SwiftUI

/// The same activity grouping and thumbnail cache as the horizontal timeline, built while the home is visible.
@MainActor @Observable final class TodayActivity {
    private(set) var day: Date?
    private(set) var scene: TimelineScene?
    private var publishedAt = Date.distantPast
    private let scheduler = TimelineSceneScheduler()

    func setVisible(_ visible: Bool) { scheduler.setVisible(visible) }

    func update(day: Date, session: DesktopSession, media: MediaWorkspaceStore) {
        scheduler.request {
            guard session.loadedDay == day, Calendar.current.isDate(day, inSameDayAs: session.selectedDate) else { return }
            let events = session.timelineEvents
            let audio = media.records.compactMap { record -> TimelineAudioSpan? in
                guard record.kind == .audio, Calendar.current.isDate(record.displayedDate, inSameDayAs: day) else { return nil }
                let start = record.displayedDate
                let duration = max(30, record.segments.last?.endSeconds ?? 60)
                return TimelineAudioSpan(id: record.id.uuidString, start: start, end: start.addingTimeInterval(duration),
                                         title: record.displayTitle, speech: [])
            }
            let now = Date()
            let live = session.isRecording && Calendar.current.isDateInToday(day) ? now : nil
            let built = await Task.detached(priority: .userInitiated) {
                TimelineScene(events: events, audio: audio, day: day, now: now, liveUntil: live)
            }.value
            guard !Task.isCancelled, Calendar.current.isDate(day, inSameDayAs: session.selectedDate) else { return }
            if self.day != day { self.day = day }
            if self.scene != built { self.scene = built }
            if !TimelineService.isolated(isDemo: session.isDemo), now.timeIntervalSince(self.publishedAt) > 15 {
                self.publishedAt = now
                WidgetPublisher.publish(scene: built, day: day, isDemo: session.isDemo, isRecording: session.isRecording,
                                        isMicRecording: media.isRecording)
            }
        }
    }
}

struct TodayActivityRow: Identifiable {
    let id: String
    let time: Date
    let end: Date
    let title: String
    let main: String?
    let apps: [(name: String, bundle: String?)]
    let thumbnails: [TimelineSpan]

    static func rows(blocks: [ContextTimelineBlock], scene: TimelineScene?) -> [Self] {
        let activities = scene?.episodes.filter { $0.kind == .app } ?? []
        var rows = blocks.compactMap { block -> Self? in
            guard let title = block.title ?? block.label ?? block.main, !title.isEmpty else { return nil }
            let start = ContextDates.timestamp(block.start), end = ContextDates.timestamp(block.end)
            let matching = activities.lazy.filter { $0.start < end && $0.end > start }
            let screenshots = matching.flatMap(\.screenshotSpans).filter { $0.start < end && $0.end > start }
            let apps = (block.apps ?? []).prefix(3).map { app in
                (name: app.name, bundle: matching.first { $0.appName == app.name }?.bundleID)
            }
            return Self(id: block.id, time: start, end: end, title: title, main: block.title == nil && block.label == nil ? nil : block.main,
                        apps: apps, thumbnails: Array(screenshots.suffix(3)))
        }
        let published = rows
        rows += activities.compactMap { episode in
            guard !published.contains(where: { $0.time < episode.end && $0.end > episode.start }) else { return nil }
            let title = episode.title.isEmpty || episode.title == episode.appName
                ? episode.appName : "\(episode.appName) · \(episode.title)"
            return Self(id: episode.id, time: episode.start, end: episode.end, title: title, main: episode.notes,
                        apps: [(episode.appName, episode.bundleID)], thumbnails: Array(episode.screenshotSpans.suffix(3)))
        }
        return rows.sorted { ($0.time, $0.id) > ($1.time, $1.id) }
    }
}

struct TodayActivityCell: View {
    let row: TodayActivityRow
    let cache: TimelineMediaCache?
    @ViewState private var hovering = false

    var body: some View {
        HStack(alignment: .center, spacing: Space.s) {
            Text(row.time.clockText).typography(.secondary, digits: true)
                .foregroundStyle(.secondary).fixedSize()
            VStack(alignment: .leading, spacing: Space.xxs) {
                Text(row.title).typography(.headline).lineLimit(2)
                if let main = row.main, main != row.title {
                    Text(main).typography(.body).foregroundStyle(.secondary).lineLimit(2)
                }
                HStack(spacing: Space.xxs) {
                    ForEach(Array(row.apps.enumerated()), id: \.offset) { _, app in
                        AppIconView(name: app.name, bundle: app.bundle, size: 14).help(app.name)
                    }
                    Text(row.end.timeIntervalSince(row.time).spokenDuration).typography(.caption, digits: true)
                        .foregroundStyle(.secondary)
                }
            }
            Spacer(minLength: 0)
            if let cache, !row.thumbnails.isEmpty {
                HStack(spacing: Space.xxs) {
                    ForEach(row.thumbnails) { span in TodayThumbnail(span: span, cache: cache) }
                }
                .accessibilityHidden(true)
            }
            Image(systemName: "chevron.right").typography(.caption, .semibold).foregroundStyle(.tertiary).accessibilityHidden(true)
        }
        .padding(.horizontal, Space.xs).padding(.vertical, Space.s)
        .background(hovering ? Surface.hover.color : .clear, in: RoundedRectangle(cornerRadius: Radius.medium))
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
        .accessibilityElement(children: .combine)
        .help(row.title)
    }
}

private struct TodayThumbnail: View {
    let span: TimelineSpan
    let cache: TimelineMediaCache

    var body: some View {
        Group {
            if let shot = cache.screenshots(for: span)?.last {
                TimelineShotImage(record: shot, cache: cache, maxPixel: 180) { image in
                    Image(nsImage: image).resizable().scaledToFill()
                } placeholder: { Surface.fill.color }
            } else {
                Surface.fill.color
            }
        }
        .frame(width: 64, height: 38)
        .clipShape(RoundedRectangle(cornerRadius: Radius.small))
        .task(id: TimelineMediaCache.key(span)) { cache.requestScreenshots(for: span) }
    }
}

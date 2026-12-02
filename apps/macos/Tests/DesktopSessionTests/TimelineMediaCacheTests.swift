import AppKit
import DesktopCore
import ImageIO
import Observation
import Testing
import UniformTypeIdentifiers
@testable import Candid

/// The review page's screenshot cache on synthetic images: one decode per screenshot, a decode redraws only the
/// views of that screenshot, and file paths are asked of the core in batches (docs/plans/release-recovery.md#review).
@MainActor struct TimelineMediaCacheTests {
    /// Synthetic 1920 × 1200 PNGs (the size of a real screenshot) in a throwaway directory, keyed by fake hash.
    final class Fixture {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("timeline-cache-synthetic-" + UUID().uuidString)
        var files: [String: URL] = [:]
        var lookups: [[String]] = []

        init(count: Int) throws {
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
            for index in 0..<count {
                let hash = String(format: "synthetic%02d", index)
                let url = root.appendingPathComponent(hash + ".png")
                try Self.writePNG(to: url, shade: CGFloat(index) / CGFloat(max(1, count)))
                files[hash] = url
            }
        }

        deinit { try? FileManager.default.removeItem(at: root) }

        var records: [DesktopRecord] {
            files.keys.sorted().map { DesktopRecord(id: "shot-" + $0, kind: .screenshot, appName: "Synthetic", windowTitle: "Window",
                                                    imageHash: $0, imageWidth: 1920, imageHeight: 1200) }
        }

        @MainActor func cache() -> TimelineMediaCache {
            TimelineMediaCache(resolve: { [self] hashes in
                lookups.append(hashes.sorted())
                return files.filter { hashes.contains($0.key) }
            })
        }

        static func writePNG(to url: URL, shade: CGFloat) throws {
            let context = CGContext(data: nil, width: 1920, height: 1200, bitsPerComponent: 8, bytesPerRow: 0,
                                    space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
            context.setFillColor(CGColor(red: shade, green: 0.4, blue: 1 - shade, alpha: 1))
            context.fill(CGRect(x: 0, y: 0, width: 1920, height: 1200))
            let destination = try #require(CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil))
            CGImageDestinationAddImage(destination, context.makeImage()!, nil)
            #expect(CGImageDestinationFinalize(destination))
        }
    }

    private func settle(_ cache: TimelineMediaCache, _ record: DesktopRecord, maxPixel: Int) async throws {
        for _ in 0..<500 where !cache.hasImage(for: record, maxPixel: maxPixel) { try await Task.sleep(for: .milliseconds(10)) }
        try #require(cache.hasImage(for: record, maxPixel: maxPixel))
    }

    @Test func everySizeOfOneScreenshotComesFromASingleDecode() async throws {
        let fixture = try Fixture(count: 1)
        let cache = fixture.cache(), record = fixture.records[0]
        // Thumbnail, card, stage, preview and zoom all at once, as an opening detail asks for them.
        for size in [600, 760, 1100, 1600, 2600] { cache.requestImage(for: record, maxPixel: size) }
        try await settle(cache, record, maxPixel: 1600)
        try await settle(cache, record, maxPixel: 600)
        for size in [600, 760, 1100, 1600, 2600] { cache.requestImage(for: record, maxPixel: size) }
        try await Task.sleep(for: .milliseconds(100))
        #expect(cache.decodeCount == 1)
        let thumb = try #require(cache.image(for: record, maxPixel: 600)), full = try #require(cache.image(for: record, maxPixel: 1600))
        #expect(max(thumb.size.width, thumb.size.height) <= CGFloat(TimelineMediaCache.thumbPixel))
        #expect(full.size == NSSize(width: 1920, height: 1200))
    }

    @Test func decodingOneScreenshotDoesNotRedrawViewsOfAnother() async throws {
        let fixture = try Fixture(count: 2)
        let cache = fixture.cache(), shown = fixture.records[0], other = fixture.records[1]
        cache.requestImage(for: shown, maxPixel: 600)
        try await settle(cache, shown, maxPixel: 600)

        // A view showing `shown` reads it the way a body does; observation tells whether it would redraw.
        final class Flag: @unchecked Sendable { var fired = false }
        let redraw = Flag()
        withObservationTracking { _ = cache.image(for: shown, maxPixel: 600) } onChange: { redraw.fired = true }
        cache.requestImage(for: other, maxPixel: 600)
        try await settle(cache, other, maxPixel: 600)
        cache.requestImage(for: other, maxPixel: 1600)
        _ = cache.image(for: other, maxPixel: 1600)
        #expect(!redraw.fired, "another screenshot's decode must not invalidate this view")

        // The screenshot's own view does redraw when its image arrives.
        let waiting = Flag(), fresh = DesktopRecord(id: "fresh", kind: .screenshot, imageHash: "synthetic01")
        withObservationTracking { _ = cache.image(for: fresh, maxPixel: 600) } onChange: { waiting.fired = true }
        cache.requestImage(for: fresh, maxPixel: 600)
        try await settle(cache, fresh, maxPixel: 600)
        #expect(waiting.fired)
    }

    @Test func pathsAreAskedForInOneBatch() async throws {
        let fixture = try Fixture(count: 12)
        let cache = fixture.cache(), records = fixture.records
        // A list of thumbnails appearing in one pass.
        for record in records { cache.requestImage(for: record, maxPixel: 600) }
        for record in records { try await settle(cache, record, maxPixel: 600) }
        #expect(fixture.lookups.count == 1)
        #expect(fixture.lookups.first?.count == 12)
        #expect(cache.decodeCount == 12)

        // An activity's list resolves its paths together when it arrives; its images then skip the lookup.
        let more = try Fixture(count: 6)
        let listed = more.cache()
        listed.prefetchPaths(more.records)
        for _ in 0..<200 where more.lookups.isEmpty { try await Task.sleep(for: .milliseconds(5)) }
        for record in more.records { listed.requestImage(for: record, maxPixel: 600) }
        for record in more.records { try await settle(listed, record, maxPixel: 600) }
        #expect(more.lookups.count == 1)
    }

    @Test func thumbnailsNeverPushOutTheScreenshotBeingLookedAt() async throws {
        let fixture = try Fixture(count: 10)
        let cache = fixture.cache(), records = fixture.records
        cache.fullPixelBudget = 1920 * 1200 * 3   // three full screenshots
        cache.requestImage(for: records[0], maxPixel: 1600)
        try await settle(cache, records[0], maxPixel: 1600)
        // The list fills in nine thumbnails; each decode also makes a full copy on the way.
        for record in records.dropFirst() { cache.requestImage(for: record, maxPixel: 600); try await settle(cache, record, maxPixel: 600) }
        #expect(cache.hasImage(for: records[0], maxPixel: 1600))
        #expect(cache.decodeCount == 10)
    }

    @Test func aStepAddsTheFirstNewLineThatMeansSomething() {
        let before = "Inbox\n12:41\nDraft reply to Lin\n已用时 00:03:12"
        let after = "Inbox\n12:42\nDraft reply to Lin\n已用时 00:03:27\n周三\n季度预算的修改意见\n第二行"
        // The clock, the timer and the weekday are left out; the first real new line is kept, cut to 12.
        #expect(EpisodeChange.added(previous: before, current: after) == "季度预算的修改意见")
        #expect(EpisodeChange.added(previous: "a", current: "a\nThe quarterly budget review notes") == "The quarterl…")
        // Only ticking numbers changed: nothing to say.
        #expect(EpisodeChange.added(previous: before, current: "Inbox\n12:43\nDraft reply to Lin\n已用时 00:04:01") == nil)
        // No earlier text, or no text now: nothing is written.
        #expect(EpisodeChange.added(previous: nil, current: after) == nil)
        #expect(EpisodeChange.added(previous: before, current: nil) == nil)
        // The window's own title is already on the row.
        #expect(EpisodeChange.added(previous: "x", current: "Budget.xlsx\nLine items for March", ignoring: ["Budget.xlsx"]) == "Line items f…")
    }

    @Test func consecutiveScreenshotsOfOneWindowFormOneGroup() {
        func moment(_ id: String, _ window: String, _ second: Double, _ bundle: String = "app.a") -> EpisodeMoment {
            let shot = DesktopRecord(id: id, timestamp: Date(timeIntervalSince1970: second), kind: .screenshot, appName: "A", bundleID: bundle,
                                     windowTitle: window, imageHash: "h" + id)
            return EpisodeMoment(id: id, date: shot.timestamp, eventID: "e", observation: nil, screenshot: shot)
        }
        let moments = [moment("1", "Doc", 1), moment("2", "Doc", 2), moment("3", "Mail", 3), moment("4", "Doc", 4), moment("5", "Doc", 5, "app.b")]
        let groups = EpisodeMoments.groups(moments)
        #expect(groups.map { $0.moments.count } == [2, 1, 1, 1])
        #expect(groups.map { $0.window } == ["Doc", "Mail", "Doc", "Doc"])
        // Text-only moments are not listed while the episode has screenshots.
        let textOnly = EpisodeMoment(id: "t", date: Date(timeIntervalSince1970: 6), eventID: "e",
                                     observation: DesktopRecord(id: "t", kind: .context, windowTitle: "Doc"), screenshot: nil)
        #expect(EpisodeMoments.visible(moments + [textOnly]).count == moments.count)
    }
}

import AppKit
import DesktopCore
import ImageIO
import Observation

/// One screenshot's decoded pixels. Views read the slot of the screenshot they
/// show, so a decode finishing redraws only those views, never the whole timeline.
@MainActor @Observable
final class TimelineImageSlot {
    /// Small copy for thumbnails and cards (longest side `TimelineMediaCache.thumbPixel`).
    fileprivate(set) var thumb: NSImage?
    /// The screenshot at full size (capped at `TimelineMediaCache.fullPixel`), for the preview and zoom.
    fileprivate(set) var full: NSImage?
}

/// One activity's screenshot list, observed per activity for the same reason.
@MainActor @Observable
final class TimelineShotList {
    fileprivate(set) var records: [DesktopRecord]?
}

/// Bounded, on-demand screenshots for the home timeline.
///
/// - Each screenshot file is decoded once, at full size, off the main actor; the thumbnail is scaled down from that
///   in memory. Every display size draws from one of these two copies (`docs/records/release-recovery.md#review`).
/// - File paths are asked of the core in batches: requests made in the same turn share one `app_media` call, and an
///   activity's whole list is resolved when the list arrives.
/// - Nothing observable lives on the cache itself; views observe the slot of the image or list they show.
@MainActor
final class TimelineMediaCache {
    private struct Decoded: @unchecked Sendable { let full: CGImage; let thumb: CGImage }
    private struct Pixels: @unchecked Sendable { let image: CGImage }
    private enum Tier { case thumb, full }

    /// Longest side of the thumbnail copy; requests up to this size are served from it.
    nonisolated static let thumbPixel = 760
    /// Longest side of the full copy. Screenshots are smaller than this, so it is their own size.
    nonisolated static let fullPixel = 2600
    /// Thumbnail pixels kept in memory (~56 MB RGBA, about 38 thumbnails at 16:10). Reads refresh recency, so what
    /// is on screen is evicted last and never re-requested in a loop.
    static let pixelBudget = 14_000_000
    /// Full-size pixels kept (~40 MB, four or five 1920-wide screenshots).
    static let fullPixelBudget = 10_000_000

    var pixelBudget = TimelineMediaCache.pixelBudget
    var fullPixelBudget = TimelineMediaCache.fullPixelBudget
    /// Files decoded; a steady screen must not keep raising it, and one screenshot raises it once.
    private(set) var decodeCount = 0
    /// Path lookups sent to the core (each covers every hash waiting at the time).
    private(set) var pathRequestCount = 0

    private var slots: [String: TimelineImageSlot] = [:]
    private var lists: [String: TimelineShotList] = [:]
    /// Oldest first; lists beyond 160 are dropped one at a time, never all at once (which made every frame blink).
    private var listOrder: [String] = []
    /// The last image shown per activity, kept while a growing live activity refetches its list.
    private var lastBySpan: [String: NSImage] = [:]
    private var thumbOrder: [String] = [], fullOrder: [String] = []
    private var thumbPixels: [String: Int] = [:], fullPixels: [String: Int] = [:]
    /// Full copies a view asked for (preview, zoom, stage). Full copies made on the way to a thumbnail are evicted
    /// before these, so filling a list of thumbnails never pushes out the screenshot being looked at.
    private var fullWanted: Set<String> = []
    private var inflight: Set<String> = []
    private var paths: [String: URL] = [:]
    /// Screenshots waiting for their path, by record ID; flushed together.
    private var waiting: [String: String] = [:]
    private var flushScheduled = false
    /// Media library images (region screenshots, imports), decoded once at one size.
    private var mediaImages: [String: TimelineImageSlot] = [:]

    private let resolve: @MainActor ([String]) async -> [String: URL]
    private let listShots: @MainActor (String) async -> [DesktopRecord]
    /// A whole day's screenshot lists in one read (activity ID → screenshots); nil when not available.
    private let dayShots: (@MainActor (Date) async -> [String: [DesktopRecord]]?)?
    /// Day start → that day's lists, for activities that no longer grow. At most a few days are kept.
    private var dayLists: [Date: [String: [DesktopRecord]]] = [:]
    /// Spans waiting for their day's read, by day start.
    private var dayWaiting: [Date: [(key: String, span: TimelineSpan)]] = [:]
    private let media: MediaWorkspaceStore?
    private let previewDirectory = FileManager.default.temporaryDirectory
        .appendingPathComponent("candid-timeline-preview-" + UUID().uuidString, isDirectory: true)

    convenience init(session: DesktopSession, media: MediaWorkspaceStore? = nil) {
        self.init(resolve: { [weak session] hashes in await session?.store?.imageURLs(hashes: hashes) ?? [:] },
                  screenshots: { [weak session] id in await session?.screenshotRecords(forEventID: id) ?? [] },
                  dayShots: { [weak session] day in await session?.dayScreenshots(day) },
                  media: media)
    }

    /// `resolve` maps screenshot hashes to files in one call; `screenshots` lists an activity's screenshots.
    init(resolve: @escaping @MainActor ([String]) async -> [String: URL],
         screenshots: @escaping @MainActor (String) async -> [DesktopRecord] = { _ in [] },
         dayShots: (@MainActor (Date) async -> [String: [DesktopRecord]]?)? = nil,
         media: MediaWorkspaceStore? = nil) {
        self.resolve = resolve; self.listShots = screenshots; self.dayShots = dayShots; self.media = media
    }

    // MARK: Media library

    /// Library images (region screenshots, imports) by record ID.
    func mediaImage(id: String) -> NSImage? {
        let slot = mediaImages[id] ?? { let s = TimelineImageSlot(); mediaImages[id] = s; return s }()
        if let image = slot.thumb { return image }
        guard let media, let record = media.records.first(where: { $0.id.uuidString == id }), record.kind == .image,
              inflight.insert("m:" + id).inserted else { return nil }
        let directory = previewDirectory
        Task {
            defer { inflight.remove("m:" + id) }
            guard let url = try? await media.preview(record, directory: directory),
                  let image = await Self.decode(url, thumbPixel: 1000) else { return }
            decodeCount += 1; TimelinePerf.tick(.decode)
            slot.thumb = NSImage(cgImage: image.thumb, size: NSSize(width: image.thumb.width, height: image.thumb.height))
        }
        return nil
    }

    // MARK: Screenshot lists

    /// Key includes the sample count so a live activity refetches when it grows.
    static func key(_ span: TimelineSpan) -> String { span.id + "#" + String(span.sampleCount) }

    private func list(_ key: String) -> TimelineShotList {
        if let list = lists[key] { return list }
        let list = TimelineShotList(); lists[key] = list; return list
    }

    func screenshots(for span: TimelineSpan) -> [DesktopRecord]? { list(Self.key(span)).records }

    func requestScreenshots(for span: TimelineSpan) {
        guard span.hasScreenshot else { return }
        let key = Self.key(span), slot = list(key)
        guard slot.records == nil, inflight.insert("s:" + key).inserted else { return }
        // An activity that stopped growing reads its list from the day's single read (one call fills every film cell
        // of the day); a live one, still taking screenshots, reads its own.
        if dayShots != nil, span.end < Date().addingTimeInterval(-Self.settledAfter) {
            let day = Calendar.current.startOfDay(for: span.start)
            if let lists = dayLists[day], let records = lists[span.id] { finish(key, records); return }
            if dayLists[day] == nil {
                let first = dayWaiting[day] == nil
                dayWaiting[day, default: []].append((key, span))
                if first { Task { await readDay(day) } }
                return
            }
        }
        Task { finish(key, await listShots(span.id)) }
    }

    /// After this long without new screenshots an activity counts as finished, so the day's read covers it.
    static let settledAfter: TimeInterval = 180

    private func readDay(_ day: Date) async {
        let read = await dayShots?(day)
        let waiting = dayWaiting.removeValue(forKey: day) ?? []
        guard let read else {
            for item in waiting { let span = item.span; Task { finish(item.key, await listShots(span.id)) } }
            return
        }
        dayLists[day] = read
        if dayLists.count > 3, let oldest = dayLists.keys.min() { dayLists[oldest] = nil }
        for item in waiting {
            if let records = read[item.span.id] { finish(item.key, records) }
            else { let span = item.span; Task { finish(item.key, await listShots(span.id)) } }
        }
    }

    private func finish(_ key: String, _ all: [DesktopRecord]) {
        let records = all.filter { $0.imageHash != nil }
        inflight.remove("s:" + key)
        prefetchPaths(records)
        list(key).records = records
        listOrder.removeAll { $0 == key }; listOrder.append(key)
        while listOrder.count > 160 {
            let dropped = listOrder.removeFirst()
            lists[dropped]?.records = nil; lists[dropped] = nil
        }
        // Empty lists nobody waits for (spans without screenshots, superseded live keys) are dropped in bulk.
        if lists.count > 2000 { lists = lists.filter { $0.value.records != nil || inflight.contains("s:" + $0.key) } }
    }

    /// Resolves the files of a whole list in one call, so the images that follow skip the lookup.
    func prefetchPaths(_ records: [DesktopRecord]) {
        let missing = records.compactMap(\.imageHash).filter { paths[$0] == nil }
        guard !missing.isEmpty else { return }
        Task { await lookUp(Array(Set(missing))) }
    }

    // MARK: Screenshots

    private func slot(_ id: String) -> TimelineImageSlot {
        if let slot = slots[id] { return slot }
        let slot = TimelineImageSlot(); slots[id] = slot; return slot
    }

    private static func tier(_ maxPixel: Int) -> Tier { maxPixel <= thumbPixel ? .thumb : .full }

    /// The screenshot at the copy that suits `maxPixel`, else the other copy while that one loads, so nothing blinks.
    func image(for record: DesktopRecord, maxPixel: Int = 1100) -> NSImage? {
        let slot = slot(record.id)
        if Self.tier(maxPixel) == .full { fullWanted.insert(record.id) }
        let (first, second): (NSImage?, NSImage?) = Self.tier(maxPixel) == .thumb ? (slot.thumb, slot.full) : (slot.full, slot.thumb)
        if let first { touch(record.id, Self.tier(maxPixel)); return first }
        if let second { touch(record.id, Self.tier(maxPixel) == .thumb ? .full : .thumb); return second }
        return nil
    }

    func hasImage(for record: DesktopRecord, maxPixel: Int) -> Bool {
        let slot = slot(record.id)
        return Self.tier(maxPixel) == .thumb ? slot.thumb != nil : slot.full != nil
    }

    func requestImage(for record: DesktopRecord, maxPixel: Int = 1100) {
        guard let hash = record.imageHash, !hasImage(for: record, maxPixel: maxPixel) else { return }
        let id = record.id, slot = slot(id)
        if Self.tier(maxPixel) == .full { fullWanted.insert(id) }
        // The thumbnail was evicted but the full copy is still here: scale it down, no file read.
        if Self.tier(maxPixel) == .thumb, let full = slot.full?.cgImage(forProposedRect: nil, context: nil, hints: nil) {
            guard inflight.insert("t:" + id).inserted else { return }
            Task {
                defer { inflight.remove("t:" + id) }
                let source = Pixels(image: full)
                let thumb = await Task.detached(priority: .userInitiated) { Self.scaled(source.image, to: Self.thumbPixel).map(Pixels.init) }.value
                if let thumb { store(thumb.image, id: id, tier: .thumb) }
            }
            return
        }
        guard inflight.insert("i:" + id).inserted else { return }
        if let url = paths[hash] { Task { await load(id: id, url: url) }; return }
        waiting[id] = hash
        guard !flushScheduled else { return }
        flushScheduled = true
        // Everything requested before the next turn goes in one lookup.
        Task { await Task.yield(); await flush() }
    }

    private func flush() async {
        flushScheduled = false
        let batch = waiting; waiting.removeAll()
        guard !batch.isEmpty else { return }
        let missing = Array(Set(batch.values.filter { paths[$0] == nil }))
        if !missing.isEmpty { await lookUp(missing) }
        for (id, hash) in batch {
            guard let url = paths[hash] else { inflight.remove("i:" + id); continue }
            Task { await load(id: id, url: url) }
        }
    }

    private func lookUp(_ hashes: [String]) async {
        pathRequestCount += 1
        let found = await resolve(hashes)
        for (hash, url) in found { paths[hash] = url }
        if paths.count > 8192 { paths = found }
    }

    private func load(id: String, url: URL) async {
        defer { inflight.remove("i:" + id) }
        guard let decoded = await Self.decode(url, thumbPixel: Self.thumbPixel) else { return }
        decodeCount += 1; TimelinePerf.tick(.decode)
        store(decoded.full, id: id, tier: .full)
        store(decoded.thumb, id: id, tier: .thumb)
    }

    private func store(_ image: CGImage, id: String, tier: Tier) {
        let ns = NSImage(cgImage: image, size: NSSize(width: image.width, height: image.height))
        let slot = slot(id), count = image.width * image.height
        switch tier {
        case .thumb:
            slot.thumb = ns; thumbPixels[id] = count
            thumbOrder.removeAll { $0 == id }; thumbOrder.append(id)
            evict(order: &thumbOrder, pixels: &thumbPixels, budget: pixelBudget, keep: []) { self.slots[$0]?.thumb = nil }
        case .full:
            slot.full = ns; fullPixels[id] = count
            fullOrder.removeAll { $0 == id }; fullOrder.append(id)
            evict(order: &fullOrder, pixels: &fullPixels, budget: fullPixelBudget, keep: fullWanted) { self.slots[$0]?.full = nil; self.fullWanted.remove($0) }
        }
        trim()
    }

    /// Drops the least recently read until under `budget`, taking those outside `keep` first; the newest stays.
    private func evict(order: inout [String], pixels: inout [String: Int], budget: Int, keep: Set<String>, drop: (String) -> Void) {
        var total = pixels.values.reduce(0, +)
        while total > budget, order.count > 1 {
            let index = order.dropLast().firstIndex { !keep.contains($0) } ?? 0
            let evicted = order.remove(at: index)
            total -= pixels.removeValue(forKey: evicted) ?? 0
            drop(evicted)
        }
    }

    /// Bookkeeping for screenshots nobody shows any more; empty slots nobody waits for are dropped in bulk.
    private func trim() {
        if fullWanted.count > 1000 { fullWanted = fullWanted.filter { fullPixels[$0] != nil || inflight.contains("i:" + $0) } }
        if slots.count > 6000 { slots = slots.filter { $0.value.thumb != nil || $0.value.full != nil || inflight.contains("i:" + $0.key) } }
    }

    private func touch(_ id: String, _ tier: Tier) {
        switch tier {
        case .thumb: Self.bump(id, in: &thumbOrder)
        case .full: Self.bump(id, in: &fullOrder)
        }
    }

    private static func bump(_ id: String, in order: inout [String]) {
        guard order.last != id, let index = order.firstIndex(of: id) else { return }
        order.remove(at: index); order.append(id)
    }

    /// One file read: the full copy, and a thumbnail scaled from it in memory.
    private nonisolated static func decode(_ url: URL, thumbPixel: Int) async -> Decoded? {
        await Task.detached(priority: .userInitiated) { () -> Decoded? in
            guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
            let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                                            kCGImageSourceCreateThumbnailWithTransform: true,
                                            kCGImageSourceShouldCacheImmediately: true,
                                            kCGImageSourceThumbnailMaxPixelSize: fullPixel]
            guard let full = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
            return Decoded(full: full, thumb: scaled(full, to: thumbPixel) ?? full)
        }.value
    }

    /// `image` with its longest side at most `maxPixel`; the image itself when already that small.
    nonisolated static func scaled(_ image: CGImage, to maxPixel: Int) -> CGImage? {
        let longest = max(image.width, image.height)
        guard longest > maxPixel else { return image }
        let factor = Double(maxPixel) / Double(longest)
        let width = max(1, Int((Double(image.width) * factor).rounded())), height = max(1, Int((Double(image.height) * factor).rounded()))
        guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                      space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        else { return nil }
        context.interpolationQuality = .high
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        return context.makeImage()
    }

    // MARK: Cards

    /// Latest screenshot of a span, requesting what is missing along the way.
    func latestImage(for span: TimelineSpan) -> NSImage? {
        guard span.hasScreenshot else { return nil }
        guard let list = screenshots(for: span) else { requestScreenshots(for: span); return lastBySpan[span.id] }
        guard let record = list.last else { return lastBySpan[span.id] }
        if let image = image(for: record, maxPixel: Self.thumbPixel) {
            if !hasImage(for: record, maxPixel: Self.thumbPixel) { requestImage(for: record, maxPixel: Self.thumbPixel) }
            if lastBySpan[span.id] !== image {
                lastBySpan[span.id] = image
                if lastBySpan.count > 400, let other = lastBySpan.keys.first(where: { $0 != span.id }) { lastBySpan[other] = nil }
            }
            return image
        }
        requestImage(for: record, maxPixel: Self.thumbPixel)
        return lastBySpan[span.id]
    }

    func reset() {
        // Slots stay (views observe them); emptying them redraws whoever showed an image.
        for slot in slots.values { slot.thumb = nil; slot.full = nil }
        for list in lists.values { list.records = nil }
        listOrder.removeAll(); lastBySpan.removeAll(); thumbOrder.removeAll(); fullOrder.removeAll()
        thumbPixels.removeAll(); fullPixels.removeAll(); fullWanted.removeAll(); paths.removeAll(); dayLists.removeAll()
    }
}

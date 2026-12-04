import SwiftUI
import AppKit

struct DesktopApplicationIcon: View {
    let bundleID: String
    let fallback: String
    var size: CGFloat = 28
    var body: some View {
        Group {
            if let icon = DesktopIconCache.image(for: bundleID) {
                Image(nsImage: icon).resizable().interpolation(.high).scaledToFit()
            } else {
                Image(systemName: fallback).font(.system(size: size * 0.6)).foregroundStyle(.secondary)  // style-exempt: glyph scales with its container
            }
        }.frame(width: size, height: size).accessibilityHidden(true)
    }
}

@MainActor enum DesktopIconCache {
    private static let images: NSCache<NSString, NSImage> = {
        let cache = NSCache<NSString, NSImage>(); cache.countLimit = 128; return cache
    }()
    private static var missing: Set<String> = []
    static func image(for bundle: String) -> NSImage? {
        guard !bundle.isEmpty, !missing.contains(bundle) else { return nil }
        if let cached = images.object(forKey: bundle as NSString) { return cached }
        guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundle) else {
            if missing.count < 256 { missing.insert(bundle) }; return nil
        }
        let icon = NSWorkspace.shared.icon(forFile: url.path)
        images.setObject(icon, forKey: bundle as NSString); return icon
    }
}

import AppKit
import CandidLocalization
import SwiftUI

/// The window's overall look. Every style shares the same type, spacing, radii and components;
/// only the backdrop and how surfaces separate from it change.
enum VisualStyle: String, CaseIterable, Identifiable {
    /// Soft light pools that follow the content, under adjustable frosted glass.
    case ambient
    /// The desktop blurred behind the window, under one even tint.
    case frosted
    /// The default: a quiet canvas with subtle separation between regions.
    case flat

    var id: String { rawValue }

    var title: String {
        switch self { case .ambient: L("氛围"); case .frosted: L("毛玻璃"); case .flat: L("纯色") }
    }

    static let key = "home.style"

    static let defaultStyle: VisualStyle = .flat

    /// Honor an explicit style, then migrate earlier background choices without writing preferences.
    static func stored(_ raw: String, legacyMode: String?, legacyAmbientTuned: Bool = false) -> VisualStyle {
        if let explicit = VisualStyle(rawValue: raw) { return explicit }
        switch legacyMode {
        case "plain": return .flat
        case "app", "aurora", "solid": return .ambient
        default: return legacyAmbientTuned ? .ambient : defaultStyle
        }
    }

    static func stored(_ raw: String, mode: String) -> VisualStyle {
        stored(raw, legacyMode: mode)
    }
}

private struct VisualStyleKey: EnvironmentKey {
    static let defaultValue = VisualStyle.defaultStyle
}

extension EnvironmentValues {
    var visualStyle: VisualStyle {
        get { self[VisualStyleKey.self] }
        set { self[VisualStyleKey.self] = newValue }
    }
}

extension Palette {
    /// Background of the flat style: a quiet neutral, or the user's color mixed in lightly.
    static func flatBackground(_ tint: Color?) -> Color {
        guard let tint else { return canvas }
        let mixed = NSColor(tint)
        let base = NSColor(canvas)
        return Color(nsColor: NSColor(name: nil) { appearance in
            var result = base
            appearance.performAsCurrentDrawingAppearance {
                result = base.blended(withFraction: appearance.isDark ? 0.14 : 0.1, of: mixed) ?? base
            }
            return result
        })
    }

    // Used by the existing floating hosts.
    static let raised = floating
}

extension NSAppearance {
    var isDark: Bool { bestMatch(from: [.darkAqua, .aqua]) == .darkAqua }
}

/// The surface behind every page, drawn in the chosen style.
struct WindowBackdrop: View {
    /// What the ambient style drifts toward (the current app on the timeline).
    let tint: Color
    @Environment(\.visualStyle) private var style
    @AppStorage(BackgroundStyleKey.styleTint) private var styleTint = ""
    @AppStorage(BackgroundStyleKey.frostTint) private var frostTint = 0.35

    private var chosen: Color? { styleTint.isEmpty ? nil : Color(hex: styleTint) }

    var body: some View {
        Group {
            switch style {
            case .ambient:
                AmbientBackground(tint: tint)
            case .frosted:
                ZStack {
                    BehindWindowBlur()
                    (chosen ?? Color(nsColor: .windowBackgroundColor)).opacity(chosen == nil ? frostTint * 0.6 : frostTint * 0.28)
                }
            case .flat:
                Palette.flatBackground(chosen)
            }
        }
        .ignoresSafeArea()
        .accessibilityHidden(true)
        .animation(Motion.ambient, value: style)
    }
}

/// The desktop behind the window, blurred by the window server. Stays frosted when the window is inactive.
struct BehindWindowBlur: NSViewRepresentable {
    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = .underWindowBackground
        view.blendingMode = .behindWindow
        view.state = .active
        return view
    }

    func updateNSView(_ view: NSVisualEffectView, context: Context) {}
}

extension View {
    /// Applies the stored style to everything inside (panels, peeks and notices read it).
    func visualStyleFromSettings() -> some View { modifier(StoredVisualStyle()) }
}

private struct StoredVisualStyle: ViewModifier {
    private var preference = VisualStylePreference()

    func body(content: Content) -> some View {
        content.environment(\.visualStyle, preference.style)
            .tint(Palette.accent)
    }
}

/// Shared style selection for the window roots, appearance settings and specimen.
struct VisualStylePreference: DynamicProperty {
    @AppStorage(VisualStyle.key) private var raw = ""
    @AppStorage(BackgroundStyleKey.mode) private var legacyMode: String?
    @AppStorage(BackgroundStyleKey.intensity) private var intensity = 1.0
    @AppStorage(BackgroundStyleKey.glass) private var glass = 0.55
    @AppStorage(BackgroundStyleKey.flow) private var flow = false

    var style: VisualStyle {
        get {
            VisualStyle.stored(raw, legacyMode: legacyMode,
                               legacyAmbientTuned: intensity != 1 || glass != 0.55 || flow)
        }
        nonmutating set { raw = newValue.rawValue }
    }
}

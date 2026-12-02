import AppKit
import SwiftUI

// The single source for Candid's visual values. Pages compose components and use these names; they do not
// pick their own sizes, radii or tints. Rules and rationale live in docs/specs/design-system.md; values live here only.

/// Seven text levels. Chinese renders in PingFang through the system font, so sizes are whole points.
enum TypeScale: CaseIterable {
    /// Clock and large numbers.
    case display
    /// The one title of a page.
    case title
    /// A section inside a page.
    case section
    /// Row titles, navigation items, card titles.
    case headline
    /// Reading text, fields, buttons.
    case body
    /// Row details, help next to a decision, metadata.
    case secondary
    /// Tags, counts, axis labels.
    case caption

    var size: CGFloat {
        switch self {
        case .display: 34
        case .title: 20
        case .section: 16
        case .headline: 13
        case .body: 13
        case .secondary: 12
        case .caption: 11
        }
    }

    var weight: Font.Weight {
        switch self {
        case .display, .title, .section, .headline: .semibold
        case .body, .secondary: .regular
        case .caption: .medium
        }
    }

    func font(_ weight: Font.Weight? = nil, design: Font.Design = .default) -> Font {
        .system(size: size, weight: weight ?? self.weight, design: design)
    }
}

extension View {
    /// `Text("…").typography(.secondary)`; numbers that change in place pass `digits: true`.
    func typography(_ scale: TypeScale, _ weight: Font.Weight? = nil, digits: Bool = false) -> some View {
        font(digits ? scale.font(weight).monospacedDigit() : scale.font(weight))
    }
}

extension Text {
    /// Same as the view modifier, but stays a `Text` so it can be concatenated or drawn in a `Canvas`.
    func typography(_ scale: TypeScale, _ weight: Font.Weight? = nil, digits: Bool = false) -> Text {
        font(digits ? scale.font(weight).monospacedDigit() : scale.font(weight))
    }
}

/// Spacing on a 4-point grid.
enum Space {
    static let xxs: CGFloat = 4
    static let xs: CGFloat = 8
    static let s: CGFloat = 12
    static let m: CGFloat = 16
    static let l: CGFloat = 24
    static let xl: CGFloat = 32
    static let xxl: CGFloat = 48
    /// Left and right inset of page content.
    static let page: CGFloat = 24
    /// Vertical padding of a list row.
    static let row: CGFloat = 8
    static let all: [(String, CGFloat)] = [("xxs", xxs), ("xs", xs), ("s", s), ("m", m), ("l", l), ("xl", xl), ("xxl", xxl)]
}

/// Four corner radii, always continuous; anything round-ended is a `Capsule`.
enum Radius {
    /// Fields, thumbnails inside rows.
    static let small: CGFloat = 6
    /// Tiles, editors, selectable choices.
    static let medium: CGFloat = 9
    /// Inline panels and floating peeks.
    static let large: CGFloat = 12
    /// Media cards and large previews.
    static let card: CGFloat = 22
    static let all: [(String, CGFloat)] = [("small", small), ("medium", medium), ("large", large), ("card", card)]
}

/// Heights of interactive things, so rows line up.
enum ControlHeight {
    /// Tags and small chips.
    static let chip: CGFloat = 22
    /// Choices, text buttons, primary buttons.
    static let button: CGFloat = 26
    /// Fields and round chrome buttons.
    static let field: CGFloat = 30
    /// A settings row inside a card, so a row with only a title and a switch still reads as a row.
    static let row: CGFloat = 40
}

/// Relative fills that stay neutral in either appearance.
enum Surface: CaseIterable {
    /// Resting panels that unfold in place.
    case wash
    /// Fields and idle choices.
    case fill
    /// Hover.
    case hover
    /// Selected or pressed.
    case selected

    var opacity: Double {
        switch self {
        case .wash: 0.025
        case .fill: 0.045
        case .hover: 0.07
        case .selected: 0.125
        }
    }

    var color: Color { Color.primary.opacity(opacity) }

    static let hairline = Color.primary.opacity(0.08)
    static let hairlineWidth: CGFloat = 0.5
    /// The outline of a settings card: the frame that holds a group of rows.
    static let cardEdge = Color.primary.opacity(0.1)
    static let cardFill = Color.primary.opacity(0.018)
    static let cardEdgeWidth: CGFloat = 1
    static let fieldEdge = Palette.neutral(light: 0.78, dark: 0.42)
    static let focusWidth: CGFloat = 2
}

/// Colors with a meaning. Decoration comes from the ambient background and app tints, not from here.
enum Palette {
    static let canvas = neutral(light: 1, dark: 0.122)
    static let floating = neutral(light: 0.99, dark: 0.177)
    /// Neutral controls in either appearance. Filled buttons use the inverse text color.
    static let accent = neutral(light: 0.18, dark: 0.86)
    static let onAccent = neutral(light: 1, dark: 0.122)
    static let focus = neutral(light: 0.36, dark: 0.73)
    static let inputPrompt = neutral(light: 0.38, dark: 0.65)

    static func neutral(light: CGFloat, dark: CGFloat) -> Color {
        adaptive(NSColor(srgbRed: light, green: light, blue: light, alpha: 1),
                 NSColor(srgbRed: dark, green: dark, blue: dark, alpha: 1))
    }

    private static func adaptive(_ light: NSColor, _ dark: NSColor) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? dark : light
        })
    }

    static let success = adaptive(NSColor(srgbRed: 0.13, green: 0.42, blue: 0.26, alpha: 1),
                                  NSColor(srgbRed: 0.35, green: 0.79, blue: 0.52, alpha: 1))
    static let warning = adaptive(NSColor(srgbRed: 0.57, green: 0.28, blue: 0.00, alpha: 1),
                                  NSColor(srgbRed: 1, green: 0.70, blue: 0.36, alpha: 1))
    static let danger = adaptive(NSColor(srgbRed: 0.73, green: 0.16, blue: 0.16, alpha: 1),
                                 NSColor(srgbRed: 1, green: 0.47, blue: 0.47, alpha: 1))
    /// Live microphone or screen capture.
    static let recording = Color.red
    /// Speakers of a recording, in order of how long they talked: three neutral shades (mockup library.html),
    /// then repeating. `speakerInk` is the text drawn on them.
    static func speaker(_ index: Int) -> Color { speakers[index % speakers.count].0 }
    static func speakerInk(_ index: Int) -> Color { speakers[index % speakers.count].1 }
    private static let speakers: [(Color, Color)] = [
        (neutral(light: 0.114, dark: 0.95), neutral(light: 1, dark: 0.114)),
        (neutral(light: 0.486, dark: 0.604), neutral(light: 1, dark: 0.114)),
        (neutral(light: 0.741, dark: 0.353), neutral(light: 0.114, dark: 0.95)),
    ]
    /// Marks AI-made content.
    static let ai = LinearGradient(colors: [Color(red: 0.42, green: 0.4, blue: 1), Color(red: 0.86, green: 0.36, blue: 0.86),
                                            Color(red: 1, green: 0.55, blue: 0.4)], startPoint: .leading, endPoint: .trailing)
}

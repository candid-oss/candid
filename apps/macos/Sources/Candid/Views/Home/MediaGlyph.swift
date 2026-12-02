import SwiftUI
import CandidLocalization

/// Glyph for library items on cards, the timeline and details.
struct MediaGlyph: View {
    let kind: TimelineEpisode.Kind
    var size: CGFloat = 26

    static func tint(_ kind: TimelineEpisode.Kind) -> Color {
        kind == .image ? Color(red: 0.12, green: 0.68, blue: 0.72) : Color(red: 0.45, green: 0.36, blue: 0.98)
    }

    var body: some View {
        let tint = Self.tint(kind)
        Image(systemName: kind == .image ? "photo" : "waveform")
            .font(.system(size: size * 0.46, weight: .semibold))  // style-exempt: glyph scales with its container
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(RoundedRectangle(cornerRadius: size * 0.23, style: .continuous)
                .fill(LinearGradient(colors: [tint.shiftedHue(0.04), tint], startPoint: .top, endPoint: .bottom)))
            .accessibilityHidden(true)
    }
}


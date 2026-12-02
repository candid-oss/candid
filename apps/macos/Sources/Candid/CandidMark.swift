import AppKit
import SwiftUI

/// Candid's mark: an open "c" with a dot in its opening. The dot is the state wherever the mark appears (menu bar,
/// floating ball), told apart by shape and one color: a grey dot while recording the screen, a coral dot while
/// recording audio, two bars while paused, an amber ring when something needs the user. Red is only for audio.
enum CandidMark {
    enum State: Equatable {
        /// The screen is being recorded: muted dot, the everyday look.
        case recording
        /// The microphone or system audio is being recorded: coral dot (the menu bar adds the time).
        case recordingAudio
        /// Nothing is being recorded: two short bars where the dot sits.
        case paused
        /// Something needs the user (a permission, a failure): amber ring where the dot sits.
        case attention
    }

    static let coral = NSColor(srgbRed: 1.0, green: 0.42, blue: 0.29, alpha: 1)
    static let amber = NSColor(srgbRed: 0.88, green: 0.54, blue: 0.0, alpha: 1)

    /// The mark at 18 pt (the menu bar size; scales cleanly). Drawn at display time so the arc follows the light or
    /// dark appearance it lands in.
    static func image(_ state: State) -> NSImage {
        let size = NSSize(width: 18, height: 18)
        let image = NSImage(size: size, flipped: false) { _ in
            let center = NSPoint(x: 8.2, y: 9), radius = 5.6, gap = 36.0
            let arc = NSBezierPath()
            arc.appendArc(withCenter: center, radius: radius, startAngle: gap, endAngle: 360 - gap, clockwise: false)
            arc.lineWidth = 2.1
            arc.lineCapStyle = .round
            NSColor.labelColor.setStroke()
            arc.stroke()
            let dot = NSPoint(x: 15, y: 9)
            switch state {
            case .recording:
                NSColor.tertiaryLabelColor.setFill()
                NSBezierPath(ovalIn: NSRect(x: dot.x - 2.2, y: dot.y - 2.2, width: 4.4, height: 4.4)).fill()
            case .recordingAudio:
                coral.setFill()
                NSBezierPath(ovalIn: NSRect(x: dot.x - 2.4, y: dot.y - 2.4, width: 4.8, height: 4.8)).fill()
            case .paused:
                let bars = NSBezierPath()
                for x in [14.0, 16.2] { bars.move(to: NSPoint(x: x, y: 7.2)); bars.line(to: NSPoint(x: x, y: 10.8)) }
                bars.lineWidth = 1.3
                bars.lineCapStyle = .round
                NSColor.secondaryLabelColor.setStroke()
                bars.stroke()
            case .attention:
                let ring = NSBezierPath(ovalIn: NSRect(x: dot.x - 2.3, y: dot.y - 2.3, width: 4.6, height: 4.6))
                ring.lineWidth = 1.4
                amber.setStroke()
                ring.stroke()
            }
            return true
        }
        image.isTemplate = false
        return image
    }
}

/// The mark in SwiftUI at any size.
struct CandidMarkView: View {
    let state: CandidMark.State
    var size: CGFloat = 20

    var body: some View {
        Image(nsImage: CandidMark.image(state)).resizable().interpolation(.high)
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

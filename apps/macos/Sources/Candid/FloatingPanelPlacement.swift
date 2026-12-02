import AppKit

enum FloatingPanelPlacement {
    static func ballOrigin(_ frame: NSRect, docked: FloatingControl.Edge?, in visible: NSRect) -> NSPoint {
        let left = visible.minX + Space.xs
        let right = max(left, visible.maxX - Space.xs - frame.width)
        let x: CGFloat
        switch docked {
        case .left: x = left
        case .right: x = right
        case nil: x = min(max(frame.minX, left), right)
        }
        let y = min(max(frame.minY, visible.minY + Space.xs), max(visible.minY + Space.xs, visible.maxY - Space.xs - frame.height))
        return NSPoint(x: x, y: y)
    }

    /// The panel takes the ball's place: its outer top corner on the ball's (the ball sits in that corner of the
    /// panel), growing toward the screen's middle, clamped to the current screen.
    static func panelFrame(over ball: NSRect, in visible: NSRect, size: CGSize, anchoredRight: Bool) -> NSRect {
        let bounds = visible.insetBy(dx: Space.xs, dy: Space.xs)
        let width = min(size.width, bounds.width)
        let height = min(size.height, bounds.height)
        let x = anchoredRight ? ball.maxX - width : ball.minX
        let y = ball.maxY - height
        return NSRect(x: min(max(x, bounds.minX), bounds.maxX - width),
                      y: min(max(y, bounds.minY), bounds.maxY - height), width: width, height: height)
    }
}

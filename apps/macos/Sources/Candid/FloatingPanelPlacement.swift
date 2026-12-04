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

    /// Free positions open to the right when there is room. Resolve this only when the position settles.
    static func anchoredRight(over ball: NSRect, docked: FloatingControl.Edge?, in visible: NSRect, width: CGFloat) -> Bool {
        if let docked { return docked == .right }
        let leftRoom = ball.maxX - visible.minX
        let rightRoom = visible.maxX - ball.minX
        return rightRoom < width && leftRoom > rightRoom
    }

    static func expandsUp(over ball: NSRect, in visible: NSRect, desiredHeight: CGFloat) -> Bool {
        let below = ball.maxY - visible.minY
        let above = visible.maxY - ball.minY
        return below < desiredHeight && above > below
    }

    /// Keep the ball's corner fixed while the panel grows. Limit the panel at the opposite edges.
    static func panelFrame(over ball: NSRect, in visible: NSRect, size: CGSize, anchoredRight: Bool,
                           expandsUp: Bool = false) -> NSRect {
        let width = min(size.width, anchoredRight ? ball.maxX - visible.minX : visible.maxX - ball.minX)
        let height = min(size.height, expandsUp ? visible.maxY - ball.minY : ball.maxY - visible.minY)
        let x = anchoredRight ? ball.maxX - width : ball.minX
        let y = expandsUp ? ball.minY : ball.maxY - height
        return NSRect(x: x, y: y, width: width, height: height)
    }
}

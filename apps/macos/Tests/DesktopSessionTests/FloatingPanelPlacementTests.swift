import AppKit
import Testing
@testable import Candid

struct FloatingPanelPlacementTests {
    private let visible = CGRect(x: -1440, y: 24, width: 1440, height: 820)
    private let panelSize = CGSize(width: 300, height: 200)

    @Test func panelTakesTheBallsCornerFromEitherEdge() {
        let ball = CGRect(x: -730, y: 300, width: 48, height: 48)
        let left = CGRect(origin: FloatingPanelPlacement.ballOrigin(ball, docked: .left, in: visible), size: ball.size)
        let right = CGRect(origin: FloatingPanelPlacement.ballOrigin(ball, docked: .right, in: visible), size: ball.size)
        let overLeft = FloatingPanelPlacement.panelFrame(over: left, in: visible, size: panelSize, anchoredRight: false)
        let overRight = FloatingPanelPlacement.panelFrame(over: right, in: visible, size: panelSize, anchoredRight: true)

        #expect(visible.contains(left) && visible.contains(right))
        #expect(visible.contains(overLeft) && visible.contains(overRight))
        #expect(overLeft.minX == left.minX && overRight.maxX == right.maxX)
        #expect(overLeft.maxY == left.maxY && overRight.maxY == right.maxY)
    }

    @Test func tallPanelsAndOffscreenRestoredPositionsStayInsideVisibleFrame() {
        let ball = CGRect(x: 20, y: -100, width: 48, height: 48)
        let restored = CGRect(origin: FloatingPanelPlacement.ballOrigin(ball, docked: nil, in: visible), size: ball.size)
        let oversized = CGSize(width: 800, height: 1000)
        let panel = FloatingPanelPlacement.panelFrame(over: restored, in: visible, size: oversized, anchoredRight: true)

        #expect(visible.contains(restored))
        #expect(visible.contains(panel))
        #expect(panel.height < visible.height)
        #expect(panel.width == oversized.width)
    }
}

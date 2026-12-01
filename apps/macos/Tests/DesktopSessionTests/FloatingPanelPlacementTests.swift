import AppKit
import Testing
@testable import Candid

struct FloatingPanelPlacementTests {
    private let visible = CGRect(x: -1440, y: 24, width: 1440, height: 820)
    private let panelSize = CGSize(width: 340, height: 200)

    @Test func panelOpensInwardFromEitherEdgeWithTheFullBallVisible() {
        let ball = CGRect(x: -730, y: 300, width: 48, height: 48)
        let left = CGRect(origin: FloatingPanelPlacement.ballOrigin(ball, docked: .left, in: visible), size: ball.size)
        let right = CGRect(origin: FloatingPanelPlacement.ballOrigin(ball, docked: .right, in: visible), size: ball.size)
        let besideLeft = FloatingPanelPlacement.panelFrame(around: left, in: visible, size: panelSize)
        let besideRight = FloatingPanelPlacement.panelFrame(around: right, in: visible, size: panelSize)

        #expect(visible.contains(left) && visible.contains(right))
        #expect(visible.contains(besideLeft) && visible.contains(besideRight))
        #expect(besideLeft.minX > left.maxX && besideRight.maxX < right.minX)
        #expect(besideLeft.maxY == left.maxY && besideRight.maxY == right.maxY)
    }

    @Test func tallPanelsAndOffscreenRestoredPositionsStayInsideVisibleFrame() {
        let ball = CGRect(x: 20, y: -100, width: 48, height: 48)
        let restored = CGRect(origin: FloatingPanelPlacement.ballOrigin(ball, docked: nil, in: visible), size: ball.size)
        let oversized = CGSize(width: 800, height: 1000)
        let panel = FloatingPanelPlacement.panelFrame(around: restored, in: visible, size: oversized)

        #expect(visible.contains(restored))
        #expect(visible.contains(panel))
        #expect(panel.height < visible.height)
        #expect(panel.width == oversized.width)
    }
}

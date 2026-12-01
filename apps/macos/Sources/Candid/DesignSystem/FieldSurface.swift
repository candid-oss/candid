import SwiftUI

extension View {
    /// Fields and editors have a resting edge. Keyboard focus thickens and darkens or lightens the edge.
    func fieldSurface(focused: Bool, radius: CGFloat = Radius.small) -> some View {
        let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
        return background(.background, in: shape)
            .overlay {
                shape.strokeBorder(focused ? Palette.focus : Surface.fieldEdge,
                                   lineWidth: focused ? Surface.focusWidth : Surface.hairlineWidth)
                    .allowsHitTesting(false)
            }
    }
}

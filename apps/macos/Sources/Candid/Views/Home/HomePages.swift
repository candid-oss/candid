import CandidLocalization
import SwiftUI

/// The main window’s four destinations.
struct HomeNav: View {
    @Binding var page: HomePage
    @Namespace private var space

    var body: some View {
        HStack(spacing: 2) {
            tab(.today) { Text(L("今天")) }
            tab(.review) { Text(L("回看")) }
            tab(.aboutMe) { Text(L("关于我")) }
            tab(.settings) { Text(L("设置")) }
        }
    }

    private func tab<Label: View>(_ target: HomePage, @ViewBuilder label: () -> Label) -> some View {
        let on = page == target
        return Button { withAnimation(Motion.bouncy) { page = target } } label: {
            label()
                .typography(.body, on ? .semibold : .medium)
                .foregroundStyle(on ? Color.primary : Color.secondary)
                .padding(.horizontal, 12).frame(height: 28)
                .background {
                    if on { Capsule().fill(Surface.hover.color).matchedGeometryEffect(id: "tab", in: space) }
                }
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// A destination for the understanding layer once it is available.
struct AboutMePlaceholder: View {
    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Text(L("关于我")).typography(.display).accessibilityAddTraits(.isHeader)
            Text(L("还没有可查看的认识条目。")).typography(.body).foregroundStyle(.secondary)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, Space.page).padding(.top, 62)
        .frame(maxWidth: 820, maxHeight: .infinity, alignment: .topLeading)
        .frame(maxWidth: .infinity, alignment: .center)
        .accessibilityIdentifier("candid.about-me")
    }
}

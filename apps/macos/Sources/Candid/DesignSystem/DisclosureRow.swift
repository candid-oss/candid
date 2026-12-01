import SwiftUI
import CandidLocalization

/// An inline disclosure for reading pages. The caller can coordinate expansion across
/// rows, or leave it local. The body is mounted only while open, including on-demand reads.
struct DisclosureRow<LabelContent: View, Content: View>: View {
    private let controlledOpen: Binding<Bool>?
    private let label: () -> LabelContent
    private let content: () -> Content
    @ViewState private var localOpen = false

    init(isExpanded: Binding<Bool>? = nil, @ViewBuilder content: @escaping () -> Content,
         @ViewBuilder label: @escaping () -> LabelContent) {
        controlledOpen = isExpanded
        self.label = label
        self.content = content
    }

    var body: some View {
        let open = controlledOpen ?? $localOpen
        return VStack(alignment: .leading, spacing: Space.xs) {
            Button {
                open.wrappedValue.toggle()
            } label: {
                HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                    Image(systemName: open.wrappedValue ? "chevron.down" : "chevron.right")
                        .typography(.caption).foregroundStyle(.secondary).accessibilityHidden(true)
                    label()
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(open.wrappedValue ? L("已展开") : L("已收起"))
            if open.wrappedValue {
                content().padding(.leading, Space.s)
            }
        }
    }
}

extension DisclosureRow where LabelContent == Text {
    init(_ title: String, isExpanded: Binding<Bool>? = nil, @ViewBuilder content: @escaping () -> Content) {
        self.init(isExpanded: isExpanded, content: content) { Text(title).typography(.secondary, .medium) }
    }
}

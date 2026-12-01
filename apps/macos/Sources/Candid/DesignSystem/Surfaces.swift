import SwiftUI

// Shared panel, navigation and settings surfaces.

/// A faint, borderless panel that unfolds under a row: the in-place alternative to a sheet.
struct InlinePanel<Content: View>: View {
    @ViewBuilder let content: Content
    var body: some View {
        content
            .padding(Space.m)
            .panelSurface(radius: Radius.large)
            .transition(Motion.unfold)
    }
}

extension View {
    /// Hover cards, popovers and their own windows share a distinct surface.
    func floatingSurface(radius: CGFloat = Radius.large, castsShadow: Bool = true) -> some View {
        modifier(FloatingSurface(shape: RoundedRectangle(cornerRadius: radius, style: .continuous),
                                 castsShadow: castsShadow))
    }

    /// A quiet fill for content that expands in place.
    func panelSurface(radius: CGFloat = Radius.large, level: Surface = .wash) -> some View {
        background(level.color, in: RoundedRectangle(cornerRadius: radius, style: .continuous))
    }

    /// A custom focus outline for controls that draw their own keyboard navigation.
    func focusOutline(_ focused: Bool, radius: CGFloat = Radius.small) -> some View {
        overlay {
            if focused {
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .strokeBorder(Palette.focus, lineWidth: Surface.focusWidth)
                    .padding(-2)
                    .allowsHitTesting(false)
            }
        }
    }

    /// Separates navigation from detail in the solid style while both share the window backdrop.
    func sidebarDivider() -> some View { modifier(SidebarDivider()) }
}

extension View {
    /// Scrolling content fades out before it reaches the floating chrome instead of sliding under it.
    func fadesUnderChrome(top: CGFloat = 52, fade: CGFloat = 28) -> some View {
        mask {
            VStack(spacing: 0) {
                Color.clear.frame(height: top)
                LinearGradient(colors: [.clear, .black], startPoint: .top, endPoint: .bottom).frame(height: fade)
                Color.black
            }
            .ignoresSafeArea()
        }
    }
}

private struct SidebarDivider: ViewModifier {
    @Environment(\.visualStyle) private var style

    func body(content: Content) -> some View {
        content.overlay(alignment: .trailing) {
            if style == .flat {
                Rectangle()
                    .fill(Surface.hairline)
                    .frame(width: Surface.hairlineWidth)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
        }
    }
}

struct FloatingSurface<S: InsettableShape>: ViewModifier {
    let shape: S
    var castsShadow = true
    @Environment(\.visualStyle) private var style

    func body(content: Content) -> some View {
        content
            .background {
                if style == .flat { shape.fill(Palette.floating) } else { shape.fill(.regularMaterial) }
            }
            .overlay(shape.strokeBorder(Surface.fieldEdge, lineWidth: Surface.hairlineWidth).allowsHitTesting(false))
            .shadow(color: .black.opacity(castsShadow ? 0.14 : 0), radius: 10, y: 4)
    }
}

/// Section heading inside a page: one level only, no subtitle unless it carries a decision.
struct SectionHeader: View {
    let title: String
    var note: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xxs) {
            Text(title).typography(.section)
            if let note { Text(note).typography(.secondary).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
        }
    }
}

/// A settings section page: one heading, then groups. Scrolls under the chrome without touching it.
struct SettingsPage<Content: View>: View {
    let title: String
    var accessory: AnyView? = nil
    @ViewBuilder let content: Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Space.l) {
                HStack {
                    Text(title).typography(.title).accessibilityAddTraits(.isHeader)
                    Spacer()
                    accessory
                }
                content
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, Space.page).padding(.bottom, Space.xl)
        }
        .scrollIndicators(.hidden)
    }
}

/// A named group of settings rows. Rows inside are separated by `HairlineDivider`; groups by space.
struct SettingsGroup<Content: View, Accessory: View>: View {
    let title: String
    @ViewBuilder let content: Content
    @ViewBuilder var accessory: Accessory

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline) {
                Text(title).typography(.secondary, .semibold).foregroundStyle(.secondary)
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                accessory
            }
            .padding(.bottom, Space.xxs)
            content
        }
    }
}

extension SettingsGroup where Accessory == EmptyView {
    init(title: String, @ViewBuilder content: () -> Content) {
        self.init(title: title, content: content, accessory: { EmptyView() })
    }
}

/// Advanced settings folded under one row; unfolds in place.
struct FoldRow<Content: View>: View {
    let title: String
    /// What is inside while folded (「已选 2 / 4」); optional.
    var detail: String? = nil
    @ViewBuilder let content: Content
    @ViewState private var open: Bool

    init(title: String, detail: String? = nil, initiallyOpen: Bool = false, @ViewBuilder content: () -> Content) {
        self.title = title; self.detail = detail; self.content = content()
        _open = ViewState(initialValue: initiallyOpen)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { withAnimation(Motion.spring) { open.toggle() } } label: {
                HStack {
                    Text(title).typography(.body, .medium)
                    Spacer()
                    if let detail { Text(detail).typography(.secondary).foregroundStyle(.secondary).lineLimit(1) }
                    Image(systemName: "chevron.down").typography(.caption, .bold).foregroundStyle(.secondary)
                        .rotationEffect(.degrees(open ? 180 : 0))
                }
                .padding(.vertical, Space.row)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(open ? .isSelected : [])
            if open {
                InlinePanel { VStack(alignment: .leading, spacing: 0) { content } }
                    .padding(.bottom, Space.s)
            }
        }
    }
}

/// A setting: title (and a consequence, when there is one) on the left, its control on the right.
struct SettingRow<Control: View>: View {
    let title: String
    var detail: String?
    @ViewBuilder let control: Control

    var body: some View {
        HStack(alignment: .center, spacing: Space.m) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).typography(.body, .medium)
                if let detail {
                    Text(detail).typography(.secondary).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 0)
            control.layoutPriority(1)
        }
        .padding(.vertical, Space.row)
    }
}

import CandidLocalization
import SwiftUI

/// The main window’s four destinations.
struct HomeNav: View {
    @Binding var page: HomePage

    var body: some View {
        PillSwitcher(items: [(.today, L("今天")), (.review, L("资料")), (.aboutMe, L("关于我")), (.settings, L("设置"))],
                     selection: $page)
    }
}

/// A destination for the understanding layer once it is available.
struct AboutMePlaceholder: View {
    var loading = false
    var problem: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Text(L("关于我")).typography(.title).accessibilityAddTraits(.isHeader)
            if let problem {
                InlineMessage(kind: .error, text: problem)
            } else if loading {
                ProgressView().controlSize(.small).accessibilityLabel(L("正在加载认识"))
            } else {
                Text(L("还没有可查看的认识条目。")).typography(.body).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, Space.page).padding(.top, 62)
        .frame(maxWidth: 820, maxHeight: .infinity, alignment: .topLeading)
        .frame(maxWidth: .infinity, alignment: .center)
        .accessibilityIdentifier("candid.about-me")
    }
}

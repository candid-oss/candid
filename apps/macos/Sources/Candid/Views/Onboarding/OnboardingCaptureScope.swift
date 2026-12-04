import CandidLocalization
import DesktopCore
import SwiftUI

enum OnboardingAppScope: CaseIterable {
    case activity, content, excluded

    var title: String {
        switch self {
        case .activity: L("只记应用活动")
        case .content: L("可读文字和截图")
        case .excluded: L("排除")
        }
    }
}

/// Unchanged rows keep their independent text and screenshot permissions.
struct OnboardingCaptureScope {
    let excluded: Set<String>
    let text: Set<String>
    let screenshots: Set<String>

    func selection(for bundle: String, includesContent: Bool) -> OnboardingAppScope {
        if excluded.contains(bundle) { return .excluded }
        if includesContent, text.contains(bundle) || screenshots.contains(bundle) { return .content }
        return .activity
    }

    func applying(_ edits: [String: OnboardingAppScope]) -> Self {
        let content = Set(edits.filter { $0.value == .content }.keys)
        let exclusions = Set(edits.filter { $0.value == .excluded }.keys)
        let editedContent = Set(edits.keys).subtracting(exclusions)
        return Self(excluded: excluded.subtracting(editedContent).union(exclusions),
                    text: text.subtracting(editedContent).union(content),
                    screenshots: screenshots.subtracting(editedContent).union(content))
    }

    var textCandidates: Set<String> { text.subtracting(excluded) }
    var screenshotCandidates: Set<String> { screenshots.subtracting(excluded) }
}

struct OnboardingCapturePage: View {
    @Bindable var model: OnboardingModel
    let session: DesktopSession

    private var visibleApps: [DesktopApplication] {
        if session.isDemo { return OnboardingApps.samples }
        let configured = session.allowedBundleIDs.union(session.textAllowedBundleIDs).union(session.excludedBundleIDs)
        let apps = session.applications.filter { $0.bundleID != Bundle.main.bundleIdentifier }
        let relevant = apps.filter { $0.pid > 0 || configured.contains($0.bundleID) }
        return relevant + apps.filter { $0.pid == 0 && !configured.contains($0.bundleID) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            SettingsGroup(title: L("记录档位")) {
                SettingRow(title: model.preset.title, detail: model.preset.detail) {
                    CapsuleChoice(options: CapturePreset.allCases.map { ($0, $0.title) }, selection: $model.preset)
                }
            }
            SettingsGroup(title: L("需要的权限")) {
                ForEach(model.preset.permissions) { permission in
                    PermissionSettingsRow(permission: permission, state: model.state(permission), isDemo: session.isDemo) {
                        Task { await permission.request(session: session); model.refreshPermissions() }
                    }
                    if permission != model.preset.permissions.last { HairlineDivider() }
                }
            }
            SettingsGroup(title: L("应用记录范围")) {
                if visibleApps.isEmpty {
                    Text(L("没有可选应用")).typography(.secondary).foregroundStyle(.secondary)
                }
                let scope = model.captureScope(session: session)
                let apps = visibleApps
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(apps) { app in
                        if app.id != apps.first?.id { HairlineDivider() }
                        appRow(app, scope: scope)
                    }
                }
            }
        }
    }

    private func appRow(_ app: DesktopApplication, scope: OnboardingCaptureScope) -> some View {
        let bundle = app.bundleID
        let selection = scope.selection(for: bundle, includesContent: model.preset.needsApps)
        let options = OnboardingAppScope.allCases.filter { model.preset.needsApps || $0 != .content }
        let text = scope.text.contains(bundle), screenshots = scope.screenshots.contains(bundle)
        let title = if selection == .content, text != screenshots {
            text ? L("已允许读取文字") : L("已允许截图")
        } else {
            selection.title
        }
        return SettingRow(title: app.name) {
            MenuButton(title: title) {
                ForEach(options, id: \.self) { option in
                    Button {
                        model.select(option, for: bundle, session: session)
                    } label: {
                        if selection == option, selection != .content || text == screenshots {
                            Label(option.title, systemImage: "checkmark")
                        } else {
                            Text(option.title)
                        }
                    }
                }
            }
            .accessibilityLabel(app.name)
            .accessibilityValue(title)
        }
    }
}

/// Also used by capture settings for its synthetic app catalog.
enum OnboardingApps {
    static let samples = [
        DesktopApplication(bundleID: "test.synthetic.editor", name: L("合成编辑器"), pid: 1),
        DesktopApplication(bundleID: "test.synthetic.browser", name: L("合成浏览器"), pid: 2)
    ]
}

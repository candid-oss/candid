import CandidClient
import CandidLocalization
import SwiftUI

/// One explanation and one next step, shared by screens that need the core.
struct CoreInterruptionView: View {
    private let timeline = TimelineService.shared
    var openApp: () -> Void = {}

    static var title: String { L("回看和整理暂不可用") }
    static var available: String { L("已有资料保留在本机。仍可录音，录音会先留在本机。") }
    static let diagnosticsRoute = "core-failure"

    static func showDiagnostics() {
        UserDefaults.standard.set(diagnosticsRoute, forKey: "desktop.settings.tab")
        NotificationCenter.default.post(name: .candidContextSettings, object: diagnosticsRoute)
    }

    static func retryText(_ failure: CoreSupervisor.Failure) -> String {
        if let retryAt = failure.retryAt {
            return L("%@ 自动重试", retryAt.formatted(.dateTime.hour().minute().second()))
        }
        return L("自动重试已停止。")
    }

    static func nextStep(_ failure: CoreSupervisor.Failure) -> String {
        TimelineService.shared.coreRetryRequested ? L("正在重试") : retryText(failure)
    }

    var body: some View {
        if let failure = timeline.coreFailure {
            FunctionProblemView(title: Self.title, available: Self.available,
                                next: Self.nextStep(failure),
                                actionTitle: failure.attempts > 1 || failure.retryAt == nil ? L("查看原因") : nil) {
                openApp()
                Self.showDiagnostics()
            }
                .accessibilityIdentifier("candid.core-interruption")
                .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
                    if QASnapshot.isActive, note.object as? String == "core reason" { Self.showDiagnostics() }
                }
        }
    }
}

/// Copy describes the effect and what can still be done before offering a single action.
struct FunctionProblemView: View {
    let title: String
    let available: String
    var next: String? = nil
    var actionTitle: String? = nil
    var action: () -> Void = {}

    var body: some View {
        HStack(alignment: .top, spacing: Space.xs) {
            Image(systemName: "exclamationmark.triangle").typography(.secondary)
                .foregroundStyle(Palette.warning).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: Space.xxs) {
                Text(title).typography(.body, .semibold)
                Text(available).typography(.secondary).foregroundStyle(.secondary)
                if let next {
                    Text(next).typography(.secondary, digits: true).foregroundStyle(.secondary)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            if let actionTitle {
                QuietButton(title: actionTitle, emphasized: true, action: action)
                    .fixedSize()
            }
        }
    }
}

extension View {
    /// Apply to a page whose contents require the core. Navigation and capture controls live outside it.
    func requiresCandidCore() -> some View {
        modifier(CoreAvailabilityModifier())
    }
}

private struct CoreAvailabilityModifier: ViewModifier {
    func body(content: Content) -> some View {
        if TimelineService.shared.coreFailure == nil {
            content
        } else {
            CoreInterruptionView()
                .padding(Space.m)
                .background(Surface.fill.color, in: RoundedRectangle(cornerRadius: Radius.medium))
                .frame(maxWidth: 720)
                .padding(.horizontal, Space.page)
                .padding(.top, 92)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        }
    }
}

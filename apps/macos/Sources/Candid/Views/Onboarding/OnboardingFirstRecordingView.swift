import CandidClient
import CandidLocalization
import DesktopCore
import SwiftUI

struct OnboardingReceipt: Equatable {
    let record: DesktopRecord
    let eventID: String
    let hasScreenshot: Bool

    static func first(since: Double, channel: LocalChannel) async throws -> Self? {
        let start = Int64(since * 1000)
        let end = max(start + 1, DesktopEventMapping.milliseconds(Date()) + 1)
        let response: AppActivities = try await channel.app("app_activities", [
            "start_ms": .int(start), "end_ms": .int(end), "limit": .int(20)
        ])
        return first(in: response.activities, from: start)
    }

    static func first(in activities: [AppActivity], from start: Int64) -> Self? {
        activities.compactMap { activity -> Self? in
            let first = activity.anchor
            let latest = activity.latest
            let anchorIsNew = first.ts_ms >= start
            let record = anchorIsNew ? first : latest
            guard record.ts_ms >= start, !record.app_name.isEmpty,
                  ["application", "window", "context", "screenshot", "marker"].contains(record.kind) else { return nil }
            return Self(record: DesktopEventMapping.record(record), eventID: record.event_id,
                        hasScreenshot: record.image_hash != nil || (anchorIsNew && activity.has_screenshot))
        }
        .min { $0.record.timestamp < $1.record.timestamp }
    }

    var contentTypes: String {
        var types = [L("应用活动")]
        if !record.windowTitle.isEmpty { types.append(L("窗口标题")) }
        if let context = record.context,
           [context.readableText, context.selectedText, context.recordEvidence?.input_value].contains(where: { !($0 ?? "").isEmpty }) {
            types.append(L("窗口文字"))
        }
        if hasScreenshot { types.append(L("截图")) }
        return types.joined(separator: L("、"))
    }
}

struct OnboardingFirstRecordingView: View {
    let receipt: OnboardingReceipt?
    let recording: Bool
    var waitingForFirst = true
    var qaWaiting = false
    let resume: () -> Void
    let openHistory: () -> Void
    let close: () -> Void
    @ViewState private var showingExample = false

    var body: some View {
        Group {
            if showingExample {
                OnboardingExampleView { showingExample = false }
            } else {
                VStack(alignment: .leading, spacing: Space.m) {
                    if let receipt {
                        Text(L("已保存第一条记录")).typography(.title)
                        SettingsGroup(title: L("最近保存")) {
                            SettingRow(title: receipt.record.appName, detail: receipt.contentTypes) {
                                Text(receipt.record.timestamp.clockText).typography(.body, digits: true)
                            }
                            if !receipt.record.windowTitle.isEmpty {
                                Text(receipt.record.windowTitle)
                                    .typography(.secondary).foregroundStyle(.secondary).lineLimit(2)
                            }
                        }
                    } else if recording || qaWaiting {
                        if waitingForFirst {
                            Text(L("等待第一条记录")).typography(.title)
                            Text(L("切换到一个未排除的应用并使用它。记录保存后，应用、时间和内容类型会出现在这里。"))
                                .typography(.body).foregroundStyle(.secondary)
                        } else {
                            Text(L("正在记录")).typography(.title)
                            Text(L("你可以在时间线回看保存的活动。")).typography(.body).foregroundStyle(.secondary)
                        }
                    } else {
                        Text(L("记录已暂停")).typography(.title)
                        Text(L("继续记录后，切换到一个未排除的应用，等第一条记录保存。"))
                            .typography(.body).foregroundStyle(.secondary)
                    }
                    HStack(spacing: Space.xs) {
                        if receipt == nil, waitingForFirst {
                            OnboardingExampleButton { showingExample = true }
                        }
                        Spacer()
                        QuietButton(title: L("带上已有资料"), action: openHistory)
                        if let receipt {
                            QuietButton(title: L("关闭"), action: close)
                            PrimaryButton(title: L("查看这条记录"), isDefault: true) {
                                close()
                                NotificationCenter.default.post(name: .candidOpenRecord, object: receipt.eventID)
                            }
                        } else if !recording && !qaWaiting {
                            QuietButton(title: L("稍后查看"), action: close)
                            PrimaryButton(title: L("继续记录"), isDefault: true, action: resume)
                        } else {
                            PrimaryButton(title: waitingForFirst ? L("稍后查看") : L("完成"), isDefault: true, action: close)
                        }
                    }
                }
            }
        }
        .padding(Space.page)
        .frame(width: 620)
        .floatingSurface()
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard OnboardingExampleView.isAvailable, waitingForFirst, receipt == nil, note.object as? String == "onboarding example" else { return }
            showingExample = true
        }
    }
}

/// The sample is opt-in and creates its own in-memory source. This switch only governs the sample.
struct OnboardingExampleView: View {
    static let isAvailable = true

    let close: () -> Void
    @ViewState private var samples = ContextSamples(.normal)
    @ViewState private var entry: ContextEntry?
    @ViewState private var showingEvidence = false

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            HStack {
                Text(L("合成样例")).typography(.secondary).foregroundStyle(.secondary)
                Spacer()
                QuietButton(title: L("退出示例"), action: close)
                    .keyboardShortcut(.cancelAction)
            }
            if let entry {
                Text(entry.question).typography(.secondary).foregroundStyle(.secondary)
                Text(entry.line).typography(.title)
                if let paragraph = entry.paragraph {
                    Text(paragraph).typography(.body)
                }
                DisclosureRow(L("查看依据"), isExpanded: $showingEvidence) {
                    ContextEvidenceList(refs: entry.refs ?? [], access: ContextEvidenceAccess { ref in
                        await samples.evidenceRecord(ref)
                    })
                }
            } else {
                ProgressView().controlSize(.small).accessibilityLabel(L("正在读取示例"))
            }
        }
        .task {
            entry = try? await samples.channel.read(.aboutMe(level: .evidence)).items.first
        }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            switch note.object as? String {
            case "onboarding example evidence": showingEvidence = true
            case "onboarding example close": close()
            default: break
            }
        }
    }
}

/// The same entry can also be hosted by an empty home or About Me page.
struct OnboardingExampleButton: View {
    var show: (() -> Void)?
    @ViewState private var presenting = false

    var body: some View {
        if OnboardingExampleView.isAvailable {
            QuietButton(title: L("看一个示例"), emphasized: true) {
                if let show { show() } else { presenting = true }
            }
            .popover(isPresented: $presenting) {
                OnboardingExampleView { presenting = false }
            }
        }
    }
}

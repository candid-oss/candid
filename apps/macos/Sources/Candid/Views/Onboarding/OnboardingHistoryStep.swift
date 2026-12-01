import CandidLocalization
import DesktopCore
import SwiftUI

struct OnboardingHistoryStep: View {
    @Bindable var model: OnboardingModel
    let session: DesktopSession
    let visibleApps: [DesktopApplication]
    let onProjectPreview: () -> Void
    @ViewState private var connectors: ConnectorsModel?
    @ViewState private var previewingCalendar = false
    @ViewState private var calendarCount: Int?
    @ViewState private var previewError: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            Text(L("让 Candid 认识你")).typography(.title)
            SettingsGroup(title: L("历史来源")) {
                SwitchRow(title: L("AI 会话"), detail: L("纳入这台 Mac 上已检测到的 AI 会话活动。"), isOn: $model.useAIHistory)
                HairlineDivider()
                FoldRow(title: L("邮件")) {
                    if let connectors { MailConnectorPane(model: connectors, showsRules: false) }
                }
                HairlineDivider()
                SettingRow(title: L("日历"), detail: calendarCount.map { L("过去两周有 %@ 条日程", $0) }) {
                    QuietButton(title: previewingCalendar ? L("试算中…") : L("试算最近两周")) {
                        Task { await previewCalendar() }
                    }
                    .disabled(session.isDemo || previewingCalendar)
                }
                if let previewError { InlineMessage(kind: .error, text: previewError) }
                if calendarCount != nil {
                    SettingRow(title: L("日历入库"), detail: L("同步过去和未来各 90 天的已授权日历与提醒事项。")) {
                        CalendarTimelineSyncToggle().labelsHidden()
                    }
                }
                HairlineDivider()
                FoldRow(title: L("项目文件夹"), initiallyOpen: model.opensProjectFoldersInQA) {
                    if let connectors {
                        ProjectFoldersPane(model: connectors, demoPreview: model.opensProjectFoldersInQA, onPreview: onProjectPreview)
                            .id("onboarding-project-folders")
                    }
                }
            }
            SettingsGroup(title: L("不想被记录的应用")) {
                if visibleApps.isEmpty {
                    Text(L("没有可选应用")).typography(.secondary).foregroundStyle(.secondary)
                } else {
                    OnboardingApps(apps: visibleApps, selected: $model.excludedApps)
                }
            }
        }
        .task(id: TimelineService.shared.channel?.socketPath) {
            if connectors == nil { connectors = ConnectorsModel(demo: session.isDemo) }
            await connectors?.refresh()
        }
    }

    private func previewCalendar() async {
        previewingCalendar = true
        defer { previewingCalendar = false }
        let agenda = EventKitAgenda()
        if agenda.access(.calendar) != .granted { await SystemPermission.calendar.request(session: session) }
        guard agenda.access(.calendar) == .granted else {
            previewError = L("日历没有授权")
            return
        }
        let now = Date()
        let start = Calendar.current.date(byAdding: .day, value: -14, to: now) ?? now
        do {
            let excluded = Set(UserDefaults.standard.stringArray(forKey: "ai.agenda.excludedCalendars") ?? [])
            calendarCount = try await agenda.events(from: start, to: now, excluding: excluded).count
            previewError = nil
        } catch {
            previewError = L("未能试算日历")
        }
    }
}

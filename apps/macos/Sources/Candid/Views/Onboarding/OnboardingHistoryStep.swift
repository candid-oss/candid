import CandidLocalization
import DesktopCore
import SwiftUI

struct OnboardingHistoryStep: View {
    @Bindable var model: OnboardingModel
    let session: DesktopSession
    let visibleApps: [DesktopApplication]
    @ViewState private var mail: ConnectorsModel?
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
                    if let mail {
                        MailConnectorPane(model: mail, showsRules: false)
                    }
                }
                HairlineDivider()
                SettingRow(title: L("日历"), detail: calendarCount.map { L("过去两周有 %@ 条日程", $0) }) {
                    QuietButton(title: previewingCalendar ? L("试算中…") : L("试算最近两周")) {
                        Task { await previewCalendar() }
                    }
                    .disabled(session.isDemo || previewingCalendar)
                }
                if let previewError { InlineMessage(kind: .error, text: previewError) }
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
            if mail == nil { mail = ConnectorsModel(demo: session.isDemo) }
            await mail?.refresh()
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
            calendarCount = try await agenda.events(from: start, to: now, excluding: []).count
            previewError = nil
        } catch {
            previewError = L("未能试算日历")
        }
    }
}

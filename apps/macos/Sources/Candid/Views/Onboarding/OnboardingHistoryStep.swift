import CandidLocalization
import SwiftUI
import TimelineConnectors

struct OnboardingHistoryStep: View {
    @Bindable var model: OnboardingModel
    let session: DesktopSession
    let opensProjectsInQA: Bool
    let back: () -> Void
    let close: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ViewState private var connectors: ConnectorsModel?
    @ViewState private var agents = AgentConnectionsModel()
    @ViewState private var loadedAgents = false
    @ViewState private var savingAgents = false
    @ViewState private var agentError: String?
    @ViewState private var previewingCalendar = false
    @ViewState private var calendarCount: Int?
    @ViewState private var previewError: String?

    private var selectedAgents: Set<String> {
        get { model.historySelection ?? [] }
        nonmutating set { model.historySelection = newValue }
    }

    private var detectedAgents: [AgentConnectionsModel.Row] {
        agents.rows.filter { $0.detection?.state == .found || $0.consent.activity }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: Space.m) {
                        Text(L("带上已有资料")).typography(.title)
                        Text(L("可以逐项预览和确认。记录会继续运行。"))
                            .typography(.body).foregroundStyle(.secondary)
                        agentSources
                        otherSources {
                            withAnimation(reduceMotion ? nil : Motion.snappy) {
                                proxy.scrollTo("onboarding-project-folders", anchor: .bottom)
                            }
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            HairlineDivider().padding(.vertical, Space.m)
            HStack {
                QuietButton(title: L("返回记录状态"), action: back)
                Spacer()
                PrimaryButton(title: L("完成"), isDefault: true, action: close)
            }
            .disabled(savingAgents || previewingCalendar)
        }
        .padding(Space.page)
        .frame(width: 620, height: 565)
        .floatingSurface()
        .task(id: TimelineService.shared.channel?.socketPath) {
            if connectors == nil { connectors = ConnectorsModel(demo: session.isDemo) }
            await connectors?.refresh()
            if !loadedAgents { await loadAgents() }
        }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard session.isDemo, note.object as? String == "onboarding calendar" else { return }
            Task { await previewCalendar() }
        }
    }

    private var agentSources: some View {
        SettingsGroup(title: L("AI 会话")) {
            Text(L("将你在所选工具中发出的指令和工作摘要带到时间线。已有授权继续生效。"))
                .typography(.secondary).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if session.isDemo {
                SettingRow(title: L("合成 AI 会话"), detail: L("合成样例")) {
                    Toggle(L("合成 AI 会话"), isOn: .constant(true)).toggleStyle(.switch).labelsHidden().disabled(true)
                }
            } else if let agentError {
                InlineMessage(kind: .error, text: agentError)
                if !loadedAgents {
                    QuietButton(title: L("重试")) { Task { await loadAgents() } }
                }
            }
            if !loadedAgents, !session.isDemo, agentError == nil {
                ProgressView().controlSize(.small).accessibilityLabel(L("正在检查本机 AI 会话"))
            }
            if loadedAgents, detectedAgents.isEmpty, !session.isDemo {
                Text(L("没有检测到可导入的 AI 会话")).typography(.secondary).foregroundStyle(.secondary)
            }
            ForEach(detectedAgents) { row in
                SettingRow(title: row.description.displayName) {
                    if row.consent.activity {
                        StatusDot(state: .on, text: L("已授权"))
                    } else {
                        Toggle(row.description.displayName, isOn: Binding(get: { selectedAgents.contains(row.id) }, set: { selected in
                            if selected { selectedAgents.insert(row.id) } else { selectedAgents.remove(row.id) }
                        }))
                        .toggleStyle(.switch).labelsHidden().disabled(savingAgents)
                    }
                }
            }
            if !selectedAgents.isEmpty || session.isDemo {
                HStack {
                    Spacer()
                    SecondaryButton(title: L("导入所选会话")) { Task { await importSelectedAgents() } }
                        .disabled(session.isDemo || savingAgents)
                }
            }
        }
    }

    private func otherSources(onProjectPreview: @escaping () -> Void) -> some View {
        SettingsGroup(title: L("其他来源")) {
            FoldRow(title: L("邮件")) {
                if let connectors { MailConnectorPane(model: connectors, showsRules: false) }
            }
            HairlineDivider()
            SettingRow(title: L("日历"), detail: calendarCount.map { L("预览：过去 14 天有 %@ 条日程", $0) }) {
                QuietButton(title: previewingCalendar ? L("试算中…") : L("试算最近两周")) {
                    Task { await previewCalendar() }
                }
                .disabled(previewingCalendar)
            }
            if let previewError { InlineMessage(kind: .error, text: previewError) }
            if calendarCount != nil {
                SettingRow(title: L("日历入库"), detail: L("开启后同步过去 90 天和未来 90 天的已授权日历与提醒事项。")) {
                    CalendarTimelineSyncToggle().labelsHidden().disabled(session.isDemo)
                }
            }
            HairlineDivider()
            FoldRow(title: L("项目文件夹"), initiallyOpen: opensProjectsInQA) {
                if let connectors {
                    ProjectFoldersPane(model: connectors, demoPreview: opensProjectsInQA, onPreview: onProjectPreview)
                        .id("onboarding-project-folders")
                }
            }
        }
    }

    private func loadAgents() async {
        guard !session.isDemo, TimelineService.shared.channel != nil else { return }
        agentError = nil
        await agents.refresh()
        guard !Task.isCancelled else { return }
        agentError = agents.saveError
        loadedAgents = agentError == nil
        if loadedAgents, model.historySelection == nil, model.firstRun {
            selectedAgents = Set(detectedAgents.filter { !$0.consent.activity }.map(\.id))
        }
    }

    private func importSelectedAgents() async {
        guard !session.isDemo, !savingAgents, let channel = TimelineService.shared.channel else { return }
        savingAgents = true
        defer { savingAgents = false }
        agentError = nil
        let client = AgentCoreClient(channel: channel)
        do {
            let current = try await client.consents()
            // Save only the reviewed selection, keeping the latest paths and other access settings.
            for id in selectedAgents.sorted() {
                var consent = current.first { $0.agent == id } ?? AgentConsent(agent: id)
                if !consent.activity {
                    consent.read = true
                    consent.activity = true
                    try await client.save(consent)
                }
                selectedAgents.remove(id)
            }
        } catch {
            agentError = L("部分会话未能导入，请重试。")
        }
        await agents.refresh(detect: false)
        NotificationCenter.default.post(name: .candidAgentConsentChanged, object: agents)
    }

    private func previewCalendar() async {
        if session.isDemo {
            calendarCount = 3
            return
        }
        previewingCalendar = true
        defer { previewingCalendar = false }
        let agenda = EventKitAgenda()
        if agenda.access(.calendar) != .granted { await SystemPermission.calendar.request(session: session) }
        guard agenda.access(.calendar) == .granted else {
            calendarCount = nil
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
            calendarCount = nil
            previewError = L("未能试算日历")
        }
    }
}

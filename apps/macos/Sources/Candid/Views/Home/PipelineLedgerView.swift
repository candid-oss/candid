import CandidClient
import CandidLocalization
import SwiftUI

struct PipelineLedger: Decodable {
    struct Step: Decodable, Identifiable {
        let step: Int
        let sources: [String: Int]?
        let jobs: [String: Job]?
        let gaps: [Gap]
        let gaps_truncated: Bool
        var id: Int { step }
        var hasActivity: Bool { !(sources ?? [:]).isEmpty || !(jobs ?? [:]).isEmpty || !gaps.isEmpty || gaps_truncated }
    }

    struct Job: Decodable {
        let incoming: Int
        let completed: Int
        let failed: Int
        let discarded: Int
        let running: Int
        let waiting: [String: Int]
        let unlocated_gaps: Int
    }

    struct Gap: Decodable, Identifiable {
        let id: String
        let start: Int64
        let end: Int64?
        let reason_code: String
        let filled: Bool
    }

    let date: String
    let steps: [Step]
    let cleaned: Int?

    static func load(_ date: String, on channel: LocalChannel) async throws -> Self {
        try await channel.post("/v1/ledger", body: ["date": date])
    }
}

struct PipelineLedgerView: View {
    @ViewState private var date = "today"
    @ViewState private var ledger: PipelineLedger?
    @ViewState private var error: String?
    @ViewState private var loading = false

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            HStack {
                CapsuleChoice(options: [("today", L("今天")), ("yesterday", L("昨天"))], selection: $date)
                Spacer()
                QuietButton(title: L("刷新")) { Task { await load() } }.disabled(loading || TimelineService.shared.channel == nil)
            }
            if let error { InlineMessage(kind: .error, text: error) }
            if let ledger {
                SettingRow(title: ledger.date) {
                    if let cleaned = ledger.cleaned {
                        Text(L("已清理 %@ 条", cleaned)).typography(.secondary).foregroundStyle(.secondary)
                    }
                }
                let steps = ledger.steps.filter(\.hasActivity)
                if steps.isEmpty {
                    Text(L("这一天没有链路记录")).typography(.secondary).foregroundStyle(.secondary)
                }
                ForEach(steps) { step in
                    SettingsGroup(title: stepName(step.step)) {
                        if let sources = step.sources {
                            ForEach(sources.keys.sorted(), id: \.self) { source in
                                SettingRow(title: sourceName(source)) {
                                    Text(L("入库 %@ 条", sources[source, default: 0])).typography(.secondary, digits: true)
                                }
                            }
                        }
                        if let jobs = step.jobs {
                            ForEach(jobs.keys.sorted(), id: \.self) { kind in
                                if let job = jobs[kind] { jobRow(kind, job) }
                            }
                        }
                        if !step.gaps.isEmpty || step.gaps_truncated {
                            FoldRow(title: L("缺口"), detail: L("%@ 处", step.gaps.count)) {
                                ForEach(step.gaps) { gap in
                                    SettingRow(title: reason(gap.reason_code), detail: gapTime(gap)) {
                                        if gap.filled { StatusDot(state: .on, text: L("已补上")) }
                                    }
                                }
                                if step.gaps_truncated { Text(L("只显示这一步的前 100 处缺口")).typography(.secondary) }
                            }
                        }
                    }
                }
            } else if loading { ProgressView().controlSize(.small) }
        }
        .task(id: TimelineService.shared.channel?.socketPath) { await load() }
        .onChange(of: date) { _, _ in Task { await load() } }
        .refresh(on: TimelineService.shared.jobsVersion, debounce: .seconds(2)) {
            if date == "today" { await load() }
        }
    }

    private func load() async {
        guard !loading, let channel = TimelineService.shared.channel else { return }
        loading = true; error = nil
        defer { loading = false }
        // A day switch during a request is picked up before the indicator is cleared.
        var requested: String
        repeat {
            requested = date
            do {
                let result = try await PipelineLedger.load(requested, on: channel)
                if !Task.isCancelled && requested == date { ledger = result }
            } catch where !Task.isCancelled && requested == date {
                self.error = L("链路账暂不可用，可重试。")
            } catch {}
        } while !Task.isCancelled && requested != date
    }

    private func jobRow(_ kind: String, _ job: PipelineLedger.Job) -> some View {
        VStack(alignment: .leading, spacing: Space.xxs) {
            SettingRow(title: jobName(kind), detail: L("入队 %@ · 完成 %@ · 失败 %@ · 作废 %@ · 运行中 %@",
                                                         job.incoming, job.completed, job.failed, job.discarded, job.running)) {
                if !job.waiting.isEmpty {
                    Text(L("等待 %@ 项", job.waiting.values.reduce(0, +))).typography(.secondary, digits: true)
                }
            }
            ForEach(job.waiting.keys.sorted(), id: \.self) { code in
                Text(L("%@：%@", reason(code), job.waiting[code, default: 0]))
                    .typography(.secondary).foregroundStyle(.secondary)
            }
            if job.unlocated_gaps > 0 {
                Text(L("%@ 处缺口缺少时间", job.unlocated_gaps)).typography(.secondary).foregroundStyle(.secondary)
            }
        }
    }

    private func gapTime(_ gap: PipelineLedger.Gap) -> String {
        let start = Date(timeIntervalSince1970: Double(gap.start) / 1000).formatted(date: .omitted, time: .shortened)
        guard let end = gap.end else { return start }
        return start + " – " + Date(timeIntervalSince1970: Double(end) / 1000).formatted(date: .omitted, time: .shortened)
    }

    private func stepName(_ step: Int) -> String {
        switch step {
        case 1: L("证据入库与处理")
        case 4: L("理解活动块")
        case 6: L("人物与关系")
        case 7: L("承诺与等待")
        default: L("链路第 %@ 步", step)
        }
    }

    private func sourceName(_ source: String) -> String {
        switch source {
        case "project.folder": L("项目文件夹")
        case "mac.desktop": L("这台 Mac 的屏幕")
        case "mac.microphone", "mac.system_audio": L("录音")
        case "agent.transcript": L("AI 会话")
        case "calendar.system": L("日历")
        case "reminders.system": L("提醒事项")
        case "mail.apple", "mail.imap", "mail.gmail": L("邮件")
        default: source
        }
    }

    private func jobName(_ kind: String) -> String {
        switch kind {
        case "screen.excerpt": L("截图摘录")
        case "screen.summarize": L("屏幕片段摘要")
        case "speech.recording", "speech.recognize", "workflow.transcribe": L("语音转写")
        case "people.judge", "workflow.speakers": L("人物判断")
        case "items.extract": L("条目抽取")
        default: kind
        }
    }

    private func reason(_ code: String) -> String {
        switch code {
        case "queued": L("排队中")
        case "waiting_global_budget": L("等待每日金额额度")
        case "waiting_global_budget_cost_unknown", "waiting_budget_cost_unknown": L("等待费用核算")
        case "waiting_model": L("等待选择模型")
        case "waiting_authorization": L("等待授权")
        case "waiting_feature_budget": L("已到每日调用上限")
        case "waiting_model_offline", "offline": L("模型离线")
        case "waiting_model_timeout", "timeout": L("模型请求超时")
        case "waiting_model_rate_limit": L("模型服务繁忙")
        default: BackgroundPower.label(code)
        }
    }
}

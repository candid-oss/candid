import CandidClient
import CandidLocalization
import SwiftUI

struct ContextAboutView: View {
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    let modelConfigured: Bool?
    var revision = 0
    var showsLiveProgress = false
    var requestedEntry: String?
    var openModel: (() -> Void)?
    var openSources: (() -> Void)?
    var openReview: ((ContextEvidenceRecord, String) -> Void)?
    var openProfile: (() -> Void)?

    @ViewState private var entries = ContextLoad<ContextPage<ContextEntry>>()
    @ViewState private var progress = ContextLoad<ContextColdStart>()
    @ViewState private var expanded: String?
    @ViewState private var cursor: String?
    @ViewState private var retry = 0
    @ViewState private var progressRetry = 0
    @ViewState private var noting = false
    private let firstRun = FreshStartModel.shared

    /// The first processing run's state, once the core answered (never in the preview or demo).
    private var run: FreshStartStatus? { showsLiveProgress ? firstRun.status : nil }
    private var running: Bool { run.map { $0.state == .running || $0.state == .paused } ?? false }

    var body: some View {
        ScrollViewReader { scroll in
            ScrollView {
                VStack(alignment: .leading, spacing: Space.l) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(L("关于我")).typography(.title).accessibilityAddTraits(.isHeader)
                        Spacer()
                        if let openProfile { QuietButton(title: L("和我协作"), action: openProfile) }
                        QuietButton(title: L("记一笔")) { noting.toggle() }
                    }
                    if let run, run.state == .running || run.state == .paused {
                        FirstRunProgress(status: run)
                    } else if let run, run.state == .notStarted, entries.value?.items.isEmpty ?? true, requestedEntry == nil {
                        FirstRunStart(status: run, openModel: openModel)
                    } else if modelConfigured == false, let openModel {
                        ContextFeedback(text: L("尚未配置模型"), actionTitle: L("设置模型"), action: openModel)
                    } else if showsLiveProgress {
                        OrganizationStatusRow { retry += 1; progressRetry += 1 }
                    }
                    if !running {
                        switch progress.phase {
                        case .loading: EmptyView()
                        case .loaded(let value): ContextHistoryProgress(progress: value, openSources: openSources)
                        case .failed: ContextFeedback(text: L("加载整理进度失败"), actionTitle: L("重试")) { progressRetry += 1 }
                        }
                    }
                    if let run, run.state == .done, run.freshStart != nil, requestedEntry == nil, !(entries.value?.items.isEmpty ?? true) {
                        FirstRunSources(status: run)
                    }
                    if noting { InlinePanel { ContextNoteEditor(channel: channel) { noting = false } } }
                    content
                }
                .padding(.horizontal, Space.page).padding(.bottom, Space.xl)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .onChange(of: expanded) { _, id in
                if let id { scroll.scrollTo(id, anchor: .top) }
            }
        }
        .environment(\.locale, Locale(identifier: Localization.language.rawValue))
        .task(id: retry) { await reload(preservingCurrent: entries.value != nil) }
        .task(id: progressRetry) { await loadProgress() }
        .task(id: TimelineService.shared.channel?.socketPath) { await refreshFirstRun() }
        .onChange(of: revision) {
            // Change events arrive about once a second while recording; a refresh must not cancel the load.
            let query = requestedEntry.map { [$0] }
            let cursor = cursor
            let channel = channel
            Task {
                async let list: Void = entries.refresh { try await channel.read(.aboutMe(entries: query, cursor: cursor)) }
                async let state: Void = progress.refresh { try await channel.read(.coldStart) }
                async let first: Void = refreshFirstRun()
                _ = await (list, state, first)
            }
        }
        .onChange(of: requestedEntry, initial: true) { _, id in
            entries.clear()
            expanded = id
            cursor = nil
            retry += 1
        }
    }

    @ViewBuilder private var content: some View {
        switch entries.phase {
        case .loading:
            // While the first run goes, the progress above is the page; no spinner under it.
            if !running { ProgressView().controlSize(.small).accessibilityLabel(L("正在加载认识")) }
        case .failed: ContextFeedback(text: L("加载认识失败"), actionTitle: L("重试")) { retry += 1 }
        case .loaded(let page):
            if page.items.isEmpty {
                if requestedEntry != nil {
                    ContextFeedback(text: L("这条认识已不可用"))
                } else if running || run?.state == .notStarted {
                    EmptyView()
                } else if run?.state == .done {
                    ContextFeedback(text: L("整理完了，但这几天的记录还不够写下认识。之后会随新记录补上。"))
                } else if progress.value?.state == .complete || modelConfigured == false {
                    ContextFeedback(text: L("还没有认识条目"))
                } else if progress.value?.state == .notStarted {
                    ContextFeedback(text: L("等待整理结果"))
                }
            }
            let groups = Dictionary(grouping: page.items) { $0.id.prefix(1) }
            ForEach(groups.keys.sorted(), id: \.self) { group in
                if let rows = groups[group] {
                    if group == "A" || requestedEntry != nil {
                        entryGroup(rows)
                    } else {
                        DisclosureRow(contextEntryGroup(group)) { entryGroup(rows) }
                    }
                }
            }
            HStack {
                if cursor != nil { QuietButton(title: L("回到第一页")) { cursor = nil; retry += 1 } }
                if let next = page.nextCursor { QuietButton(title: L("下一页")) { cursor = next; retry += 1 } }
            }
        }
    }

    private func entryGroup(_ rows: [ContextEntry]) -> some View {
        VStack(alignment: .leading, spacing: Space.row) {
            ForEach(rows) { entry in
                ContextEntryRow(entry: entry, expanded: $expanded, channel: channel,
                                evidence: evidence, openReview: openReview.map { route in { route($0, entry.id) } }) {
                    await reload(preservingCurrent: true)
                }
                .id(entry.id)
            }
        }
    }

    private func refreshFirstRun() async {
        if showsLiveProgress { await firstRun.refresh() }
    }

    private func loadProgress() async {
        await progress.load(preservingCurrent: progress.value != nil) { try await channel.read(.coldStart) }
    }

    private func reload(preservingCurrent: Bool = false) async {
        let query = requestedEntry.map { [$0] }
        await entries.load(preservingCurrent: preservingCurrent) {
            try await channel.read(.aboutMe(entries: query, cursor: cursor))
        }
    }

    private func contextEntryGroup(_ code: Substring) -> String {
        switch code {
        case "B": L("怎么运转")
        case "C": L("关切")
        case "D": L("关系")
        case "E": L("变化与叙事")
        case "F": L("边界")
        case "G": L("和 AI 协作")
        default: L("其他认识")
        }
    }
}

private struct ContextEntryRow: View {
    let entry: ContextEntry
    @Binding var expanded: String?
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    let openReview: ((ContextEvidenceRecord) -> Void)?
    let refresh: () async -> Void

    private var open: Binding<Bool> {
        Binding(get: { expanded == entry.id }, set: { value in
            if value { expanded = entry.id } else if expanded == entry.id { expanded = nil }
        })
    }

    var body: some View {
        DisclosureRow(isExpanded: open) {
            if expanded == entry.id {
                InlinePanel {
                    ContextEntryDetail(entry: entry, channel: channel, evidence: evidence, openReview: openReview, refresh: refresh)
                }
            }
        } label: {
            HStack(alignment: .firstTextBaseline, spacing: Space.s) {
                VStack(alignment: .leading, spacing: Space.xxs) {
                    Text(entry.question).typography(.headline)
                    Text(entry.line).typography(.body).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 0)
                if let label = statusLabel { Text(label).typography(.caption).foregroundStyle(.secondary) }
            }
        }
    }

    private var statusLabel: String? {
        switch entry.status {
        case .preliminary: L("初步")
        case .stable: nil
        case .stale: L("很久没被证实")
        case .corrected: L("你改过")
        }
    }
}

private struct ContextEntryDetail: View {
    enum Edit { case rewrite, deny, scope }

    let entry: ContextEntry
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    let openReview: ((ContextEvidenceRecord) -> Void)?
    let refresh: () async -> Void

    @ViewState private var detail = ContextLoad<ContextPage<ContextEntry>>()
    @ViewState private var mutation = ContextMutation()
    @ViewState private var edit: Edit?
    @ViewState private var draft = ""
    @ViewState private var showingEvidence = false
    @ViewState private var retry = 0

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            switch detail.phase {
            case .loading: ProgressView().controlSize(.small)
            case .failed: ContextFeedback(text: L("加载认识失败"), actionTitle: L("重试")) { retry += 1 }
            case .loaded(let page):
                if let current = page.items.first(where: { $0.id == entry.id }) { content(current) }
                else { ContextFeedback(text: L("这条认识已不可用")) }
            }
            if mutation.failed { ContextFeedback(text: L("保存失败，请重试。")) }
        }
        .task(id: retry) { await read() }
        .onChange(of: entry.version) { retry += 1 }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard ContextPreview.shared.canDrive, let line = note.object as? String,
                  let current = detail.value?.items.first(where: { $0.id == entry.id }) else { return }
            switch line {
            case "context about evidence":
                showingEvidence = true
            case _ where line.hasPrefix("context about rewrite "):
                choose(.rewrite)
                draft = String(line.dropFirst("context about rewrite ".count))
                saveRewrite(current)
            case "context about scope self":
                choose(.scope)
                submit(.audience(target: current.id, level: .onlyMe))
            default:
                break
            }
        }
    }

    private func content(_ current: ContextEntry) -> some View {
        VStack(alignment: .leading, spacing: Space.s) {
            if let method = current.method { Text(method).typography(.secondary).foregroundStyle(.secondary) }
            if let paragraph = current.paragraph, paragraph != current.line {
                Text(paragraph).typography(.body).textSelection(.enabled)
            }
            if let validFrom = current.validFrom {
                HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                    Text(L("适用时段"))
                    Text(ContextDates.timestamp(validFrom), format: .dateTime.year().month().day())
                    if let end = current.validTo {
                        Text("–").accessibilityHidden(true)
                        Text(ContextDates.timestamp(end), format: .dateTime.year().month().day())
                    }
                }
                .typography(.secondary, digits: true).foregroundStyle(.secondary)
            }
            if let confirmed = current.confirmedAt {
                HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                    Text(L("最近证实"))
                    Text(ContextDates.timestamp(confirmed), format: .dateTime.year().month().day())
                }
                .typography(.secondary, digits: true).foregroundStyle(.secondary)
            }
            DisclosureRow(L("查看依据"), isExpanded: $showingEvidence) {
                if showingEvidence {
                    ContextEntryEvidence(id: current.id, version: current.version, channel: channel,
                                         access: evidence, openReview: openReview)
                }
            }
            HStack(spacing: Space.xxs) {
                QuietButton(title: L("改写")) { choose(.rewrite); draft = current.paragraph ?? current.line }
                QuietButton(title: L("这不是我")) { choose(.deny) }
                QuietButton(title: L("谁能读")) { choose(.scope) }
                if mutation.saving { ProgressView().controlSize(.small).accessibilityLabel(L("正在保存")) }
            }
            .disabled(mutation.saving)
            if let edit { editor(edit, current: current).disabled(mutation.saving) }
        }
    }

    private func choose(_ edit: Edit) {
        mutation.dismissError()
        self.edit = edit
    }

    private func editor(_ edit: Edit, current: ContextEntry) -> some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            switch edit {
            case .rewrite:
                TextField(L("改写认识"), text: $draft, axis: .vertical).lineLimit(2...6).typography(.body)
                PrimaryButton(title: L("保存")) { saveRewrite(current) }
                    .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            case .deny:
                Text(L("同样的依据将不会再提出这条认识。")).typography(.secondary)
                QuietButton(title: L("否认这条认识"), role: .destructive) { submit(.deny(target: current.id)) }
            case .scope:
                ForEach(ContextAudience.allCases, id: \.self) { level in
                    Button { submit(.audience(target: current.id, level: level)) } label: {
                        Label(contextAudienceTitle(level), systemImage: current.audience == level ? "checkmark.circle.fill" : "circle")
                    }
                    .disabled(current.audience == level)
                }
            }
            QuietButton(title: L("取消")) { self.edit = nil; mutation.dismissError() }
        }
    }

    private func saveRewrite(_ current: ContextEntry) {
        guard !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        submit(.correct(target: current.id, text: draft))
    }

    private func submit(_ request: ContextWrite) {
        Task {
            let accepted = await mutation.submit(request, via: channel) {
                await refresh()
                await read(preservingCurrent: true)
            }
            if accepted { edit = nil; draft = "" }
        }
    }

    private func read(preservingCurrent: Bool = false) async {
        await detail.load(preservingCurrent: preservingCurrent) {
            try await channel.read(.aboutMe(entries: [entry.id], level: .paragraph))
        }
    }
}

private struct ContextEntryEvidence: View {
    let id: String
    let version: Int
    let channel: ContextChannel
    let access: ContextEvidenceAccess
    let openReview: ((ContextEvidenceRecord) -> Void)?
    @ViewState private var result = ContextLoad<ContextPage<ContextEntry>>()
    @ViewState private var retry = 0

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            switch result.phase {
            case .loading: ProgressView().controlSize(.small)
            case .failed: ContextFeedback(text: L("读取依据失败"), actionTitle: L("重试")) { retry += 1 }
            case .loaded(let page):
                if let entry = page.items.first(where: { $0.id == id && $0.version == version }) {
                    ContextEvidenceList(refs: entry.refs ?? [], access: access, openReview: openReview)
                    if let counterexamples = entry.counterexamples, !counterexamples.isEmpty {
                        SectionHeader(title: L("反例"))
                        ContextEvidenceList(refs: counterexamples, access: access, openReview: openReview)
                    }
                } else {
                    ContextFeedback(text: L("这条认识已不可用"))
                }
            }
        }
        .task(id: retry) { await result.load { try await channel.read(.aboutMe(entries: [id], level: .evidence)) } }
        .onChange(of: version) { retry += 1 }
    }
}

struct ContextNoteEditor: View {
    let channel: ContextChannel
    var target: String?
    let dismiss: () -> Void
    @ViewState private var draft = ""
    @ViewState private var mutation = ContextMutation()

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            TextField(L("记一笔"), text: $draft, axis: .vertical).lineLimit(2...6).typography(.body)
            HStack(spacing: Space.xs) {
                PrimaryButton(title: L("保存")) {
                    Task {
                        if await mutation.submit(.note(content: draft, target: target), via: channel, refresh: {}) { dismiss() }
                    }
                }
                .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                QuietButton(title: L("取消"), action: dismiss)
            }
            .disabled(mutation.saving)
            if mutation.failed { ContextFeedback(text: L("保存失败，请重试。")) }
        }
    }
}

import CandidClient
import CandidLocalization
import SwiftUI

@MainActor @Observable final class ContextAboutNavigation {
    var expanded: String?
    var cursor: String?
    var openGroups: Set<String> = []
}

struct ContextAboutView: View {
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    let modelConfigured: Bool?
    var revision = 0
    var showsLiveProgress = false
    @Bindable var navigation = ContextAboutNavigation()
    var modelName: ((String) -> String)?
    var openModel: (() -> Void)?
    var openSources: (() -> Void)?
    var openReview: ((ContextEvidenceRecord, String) -> Void)?
    var openProfile: (() -> Void)?
    var openConversation: (() -> Void)?

    @ViewState private var entries = ContextLoad<ContextPage<ContextEntry>>()
    @ViewState private var progress = ContextLoad<ContextColdStart>()
    @ViewState private var retry = 0
    @ViewState private var progressRetry = 0
    @ViewState private var noting = false
    private let firstRun = FreshStartModel.shared

    /// The first processing run's state, once the core answered (never in the preview or demo).
    private var run: FreshStartStatus? { showsLiveProgress ? firstRun.status : nil }
    private var running: Bool { run.map { $0.state == .running || $0.state == .paused } ?? false }

    private struct PageRequest: Equatable {
        let cursor: String?
        let retry: Int
    }

    private var request: PageRequest { PageRequest(cursor: navigation.cursor, retry: retry) }

    var body: some View {
        ScrollViewReader { scroll in
            ScrollView {
                VStack(alignment: .leading, spacing: Space.l) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(L("关于我")).typography(.title).accessibilityAddTraits(.isHeader)
                        Spacer()
                        if let openConversation { QuietButton(title: L("问 Candid"), action: openConversation) }
                        if let openProfile { QuietButton(title: L("和我协作"), action: openProfile) }
                        QuietButton(title: L("记一笔")) { noting.toggle() }
                    }
                    if let run, run.state == .running || run.state == .paused {
                        ContextFirstRunProgress(status: run, hasFirstEntry: entries.value?.items.isEmpty == false,
                                                modelName: modelName, openModel: openModel, openSources: openSources)
                    } else if let run, run.state == .notStarted, entries.value?.items.isEmpty ?? true {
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
                    if let run, run.state == .done, run.freshStart != nil, !(entries.value?.items.isEmpty ?? true) {
                        FirstRunSources(status: run)
                    }
                    if noting { InlinePanel { ContextNoteEditor(channel: channel) { noting = false } } }
                    content
                }
                .padding(.horizontal, Space.page).padding(.bottom, Space.xl)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .onChange(of: navigation.expanded) { _, id in
                if let id { scroll.scrollTo(id, anchor: .top) }
            }
            .onChange(of: entries.value?.items.map(\.id)) { _, ids in
                if let id = navigation.expanded, ids?.contains(id) == true { scroll.scrollTo(id, anchor: .top) }
            }
        }
        .environment(\.locale, Locale(identifier: Localization.language.rawValue))
        .task(id: request) { await reload() }
        .task(id: progressRetry) { await loadProgress() }
        .task(id: TimelineService.shared.channel?.socketPath) { await refreshFirstRun() }
        .onChange(of: revision) {
            // Change events arrive about once a second while recording; a refresh must not cancel the load.
            let cursor = navigation.cursor
            let channel = channel
            Task {
                async let list: Void = entries.refresh { try await channel.read(.aboutMe(level: .evidence, cursor: cursor)) }
                async let state: Void = progress.refresh { try await channel.read(.coldStart) }
                async let first: Void = refreshFirstRun()
                _ = await (list, state, first)
            }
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
                if running || run?.state == .notStarted {
                    EmptyView()
                } else if run?.state == .done {
                    ContextFeedback(text: L("整理完了，但这几天的记录还不够写下认识。之后会随新记录补上。"))
                } else if progress.value?.state == .complete || modelConfigured == false {
                    ContextFeedback(text: L("还没有认识条目"))
                } else if progress.value?.state == .notStarted {
                    ContextFeedback(text: L("等待整理结果"))
                }
                if !running { OnboardingExampleButton() }
            }
            let groups = Dictionary(grouping: page.items) { String($0.id.prefix(1)) }
            ForEach(groups.keys.sorted(), id: \.self) { group in
                if let rows = groups[group] {
                    if group == "A" {
                        entryGroup(rows)
                    } else {
                        DisclosureRow(contextEntryGroup(group), isExpanded: groupExpansion(group, rows: rows)) { entryGroup(rows) }
                    }
                }
            }
            HStack {
                if navigation.cursor != nil { QuietButton(title: L("回到第一页")) { openPage(nil) } }
                if let next = page.nextCursor { QuietButton(title: L("下一页")) { openPage(next) } }
            }
        }
    }

    private func entryGroup(_ rows: [ContextEntry]) -> some View {
        VStack(alignment: .leading, spacing: Space.row) {
            ForEach(rows) { entry in
                ContextEntryRow(entry: entry, expanded: $navigation.expanded, channel: channel,
                                evidence: evidence, openReview: openReview.map { route in { route($0, entry.id) } }) {
                    await reload(preservingCurrent: true)
                }
                .id(entry.id)
            }
        }
    }

    private func groupExpansion(_ group: String, rows: [ContextEntry]) -> Binding<Bool> {
        let containsExpanded = rows.contains { $0.id == navigation.expanded }
        return Binding(get: { navigation.openGroups.contains(group) || containsExpanded }, set: { open in
            if open {
                navigation.openGroups.insert(group)
            } else {
                navigation.openGroups.remove(group)
                if containsExpanded { navigation.expanded = nil }
            }
        })
    }

    private func openPage(_ cursor: String?) {
        entries.clear()
        navigation.expanded = nil
        navigation.cursor = cursor
    }

    private func refreshFirstRun() async {
        if showsLiveProgress { await firstRun.refresh() }
    }

    private func loadProgress() async {
        await progress.load(preservingCurrent: progress.value != nil) { try await channel.read(.coldStart) }
    }

    private func reload(preservingCurrent: Bool = false) async {
        let cursor = navigation.cursor
        await entries.load(preservingCurrent: preservingCurrent) {
            try await channel.read(.aboutMe(level: .evidence, cursor: cursor))
        }
    }

    private func contextEntryGroup(_ code: String) -> String {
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

    @ViewState private var sourceNames: [String] = []

    private var references: [ContextRef] { entry.refs ?? [] }

    private var evidenceLabel: String {
        let count = L("%@ 条依据", references.count)
        guard !sourceNames.isEmpty else { return count }
        return count + " · " + sourceNames.joined(separator: L("、"))
    }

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
                    HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                        Text(entry.question).typography(.headline)
                        Text(evidenceLabel).typography(.secondary, digits: true).foregroundStyle(.secondary)
                    }
                    Text(entry.line).typography(.body).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 0)
                if let label = statusLabel { Text(label).typography(.caption).foregroundStyle(.secondary) }
            }
        }
        .task(id: references) {
            sourceNames = []
            var sources = Set<String>()
            for ref in references {
                if let record = try? await evidence.resolve(ref) { sources.insert(contextSourceTitle(record.source)) }
                if Task.isCancelled { return }
            }
            sourceNames = sources.sorted()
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

    @ViewState private var mutation = ContextMutation()
    @ViewState private var edit: Edit?
    @ViewState private var draft = ""
    @ViewState private var scopeProblem: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            content(entry)
            if mutation.failed { ContextFeedback(text: L("保存失败，请重试。")) }
        }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard ContextPreview.shared.canDrive, let line = note.object as? String else { return }
            if line.hasPrefix("context about rewrite ") {
                choose(.rewrite)
                draft = String(line.dropFirst("context about rewrite ".count))
                saveRewrite(entry)
            } else if line == "context about scope self" {
                choose(.scope)
                submit(.audience(target: entry.id, level: .onlyMe))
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
            SectionHeader(title: L("查看依据"))
            ContextEvidenceList(refs: current.refs ?? [], access: evidence, openReview: openReview)
            if let counterexamples = current.counterexamples, !counterexamples.isEmpty {
                SectionHeader(title: L("反例"))
                ContextEvidenceList(refs: counterexamples, access: evidence, openReview: openReview)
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
        scopeProblem = nil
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
                Text(L("当前读者范围：%@", contextAudienceTitle(current.audience))).typography(.secondary)
                ForEach(ContextAudience.allCases, id: \.self) { level in
                    Button { submit(.audience(target: current.id, level: level)) } label: {
                        Label(contextAudienceTitle(level), systemImage: current.audience == level ? "checkmark.circle.fill" : "circle")
                    }
                    .disabled(current.audience == level)
                }
                if let scopeProblem { InlineMessage(kind: .warning, text: scopeProblem) }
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
            scopeProblem = nil
            let accepted = await mutation.submit(request, via: channel) {
                await refresh()
                if case let .audience(target, requested) = request {
                    await confirmAudience(requested, entryID: target)
                }
            }
            if accepted, scopeProblem == nil { edit = nil; draft = "" }
        }
    }

    private func confirmAudience(_ requested: ContextAudience, entryID: String) async {
        let page = try? await channel.read(.aboutMe(entries: [entryID]))
        guard let effective = page?.items.first(where: { $0.id == entryID })?.audience else {
            scopeProblem = L("读者范围暂时无法核对，请重试。")
            return
        }
        if effective != requested {
            scopeProblem = L("这条认识仍是「%@」可读。协作说明会按这个范围处理。", contextAudienceTitle(effective))
        }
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

import AppKit
import CandidClient
import CandidLocalization
import SwiftUI

/// The existing panel owns recording and the conversation. This section reads context
/// while the panel is visible and loads a single prompt when the user opens it.
struct ContextFloatingView: View {
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    let recordingStarted: Bool
    var modelConfigured: Bool? = true
    var revision = 0
    var openModel: (() -> Void)?
    var openSources: (() -> Void)?
    var startRecording: (() -> Void)?
    var openThread: ((String) -> Void)?
    var openReview: ((ContextEvidenceRecord) -> Void)?
    var showsNote = true

    @ViewState private var current = ContextLoad<ContextNow?>()
    @ViewState private var retry = 0
    @ViewState private var showingAttention = false
    @ViewState private var noting = false

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            switch current.phase {
            case .loading: ProgressView().controlSize(.small)
            case .failed: ContextFeedback(text: L("加载此刻失败"), actionTitle: L("重试")) { retry += 1 }
            case .loaded(let now?): summary(now)
            case .loaded(nil):
                if !recordingStarted, let startRecording {
                    ContextFeedback(text: L("未开始记录"), actionTitle: L("开始记录"), action: startRecording)
                }
            }
            if modelConfigured == false, let openModel {
                ContextFeedback(text: L("尚未配置模型"), actionTitle: L("设置模型"), action: openModel)
            }
            DisclosureRow(L("提示"), isExpanded: $showingAttention) {
                if showingAttention {
                    ContextAttentionView(channel: channel, evidence: evidence, openReview: openReview, revision: revision) {
                        showingAttention = false
                    }
                }
            }
            if showsNote {
                if noting {
                    InlinePanel { ContextNoteEditor(channel: channel) { noting = false } }
                } else {
                    QuietButton(title: L("记一笔")) { noting = true }
                }
            }
        }
        .environment(\.locale, Locale(identifier: Localization.language.rawValue))
        .task(id: retry) { await reload(preservingCurrent: current.value != nil) }
        .onChange(of: revision) {
            let channel = channel
            Task { await current.refresh { try await channel.readIfPublished(.now) } }
        }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            if ContextPreview.shared.canDrive || ContextPreview.canDriveLive, note.object as? String == "ball question" { showingAttention = true }
        }
    }

    @ViewBuilder private func summary(_ now: ContextNow) -> some View {
        if let thread = now.thread {
            HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                Text(thread.title).typography(.headline)
                Spacer()
                if let openThread {
                    QuietButton(title: L("查看这件事")) { openThread(thread.id) }
                }
            }
        } else if !recordingStarted, let startRecording {
            ContextFeedback(text: L("未开始记录"), actionTitle: L("开始记录"), action: startRecording)
        }
        if let loop = now.loops.first {
            ContextLoopRow(loop: loop, channel: channel, evidence: evidence, openReview: openReview) {
                await reload(preservingCurrent: true)
            }
        }
        let gaps = (now.gaps ?? []).filter { !$0.filled }
        if !gaps.isEmpty {
            DisclosureRow(L("缺口详情")) {
                ForEach(gaps) { ContextGapRow(gap: $0, openSources: openSources) }
            }
        }
    }

    private func reload(preservingCurrent: Bool = false) async {
        await current.load(preservingCurrent: preservingCurrent) { try await channel.readIfPublished(.now) }
    }
}

/// The floating panel owns its chrome and conversation. Mount the context section
/// here only while the panel is expanded.
struct FloatingContextContent: View {
    let assistant: FloatingAssistant
    private let preview = ContextPreview.shared

    var isAvailable: Bool {
        assistant.expanded && (assistant.session.isDemo ? preview.enabled : TimelineService.shared.channel != nil)
    }

    var body: some View {
        if isAvailable, let source = ContextSurfaceSource(assistant: assistant, preview: preview) {
            ContextFloatingView(channel: source.channel, evidence: source.evidence,
                                recordingStarted: source.recordingStarted, modelConfigured: source.modelConfigured,
                                revision: source.revision, openModel: { route(.candidContextSettings, "ai") },
                                openSources: { route(.candidContextSettings, "capture") },
                                startRecording: {
                                    FloatingControl.shared.closePanel()
                                    OnboardingLinks.showGuide()
                                },
                                openThread: { route(.candidContextThread, $0) },
                                openReview: { route(.candidContextEvidence, $0) }, showsNote: false)
                .id(source.previewIdentity)
        }
    }

    private func route(_ name: Notification.Name, _ object: Any) {
        FloatingControl.shared.closePanel()
        NotificationCenter.default.post(name: name, object: object)
    }
}

/// Inline answer with the same live citation lookup as Today.
struct FloatingConversationReply: View {
    let message: AIChatMessage
    let model: AIPageModel

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            Text(AIMarkdown.inline(AIMarkdown.citations(message.replyMarkdown, label: model.recordLabel)))
                .typography(.body).foregroundStyle(message.role == .note ? Palette.danger : .primary)
                .lineLimit(12).textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .environment(\.openURL, OpenURLAction { url in
                    ConversationEvidence.openLink(url, using: model) ? .handled : .systemAction
                })
            if let problem = model.citationProblem {
                InlineMessage(kind: .warning, text: problem)
            }
        }
    }
}

struct ContextAttentionView: View {
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    let openReview: ((ContextEvidenceRecord) -> Void)?
    var revision = 0
    let close: () -> Void

    @ViewState private var result = ContextLoad<ContextPage<ContextAttention>?>()
    @ViewState private var mutation = ContextMutation()
    @ViewState private var retry = 0

    var body: some View {
        InlinePanel {
            VStack(alignment: .leading, spacing: Space.xs) {
                switch result.phase {
                case .loading: ProgressView().controlSize(.small)
                case .failed: ContextFeedback(text: L("加载提示失败"), actionTitle: L("重试")) { retry += 1 }
                case .loaded(let page?):
                    if let item = page.items.first { prompt(item) }
                    else { ContextFeedback(text: L("暂无提示")) }
                case .loaded(nil): ContextFeedback(text: L("提示尚未可用"))
                }
                if mutation.failed { ContextFeedback(text: L("保存失败，请重试。")) }
            }
        }
        .task(id: retry) { await reload() }
        .onChange(of: revision) {
            let channel = channel
            Task { await result.refresh { try await channel.readIfPublished(.attention) } }
        }
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard ContextPreview.shared.canDrive, let line = note.object as? String, line.hasPrefix("ball answer "),
                  let item = (result.value ?? nil)?.items.first, let version = item.questionVersion else { return }
            let id = String(line.dropFirst("ball answer ".count))
            if item.options?.contains(where: { $0.id == id }) == true {
                submit(.answer(question: item.id, version: version, choice: id))
            }
        }
    }

    private func prompt(_ item: ContextAttention) -> some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            Text(item.text).typography(.body).fixedSize(horizontal: false, vertical: true)
            if let version = item.questionVersion, let options = item.options {
                ForEach(options) { option in
                    QuietButton(title: option.label, emphasized: true) {
                        submit(.answer(question: item.id, version: version, choice: option.id))
                    }
                }
            }
            if !item.refs.isEmpty {
                DisclosureRow(L("查看依据")) {
                    ContextEvidenceList(refs: item.refs, access: evidence, openReview: openReview)
                }
            }
            HStack(spacing: Space.xxs) {
                QuietButton(title: L("稍后"), action: close)
                QuietButton(title: L("别再提这类")) { submit(.mute(kind: item.kind)) }
            }
        }
        .disabled(mutation.saving)
    }

    private func reload() async {
        await result.load(preservingCurrent: mutation.saving || result.value != nil) { try await channel.readIfPublished(.attention) }
    }

    private func submit(_ request: ContextWrite) {
        Task {
            if await mutation.submit(request, via: channel, refresh: reload) { close() }
        }
    }
}

/// Evidence routing can show a precise authorized excerpt while the surrounding
/// Review page continues to own the raw timeline and its import controls.
struct ContextReviewEvidenceView: View {
    let ref: ContextRef
    let evidence: ContextEvidenceAccess
    var returnToOrigin: (() -> Void)?

    var body: some View {
        InlinePanel {
            VStack(alignment: .leading, spacing: Space.xs) {
                if let returnToOrigin {
                    QuietButton(title: L("返回"), action: returnToOrigin)
                }
                ContextEvidenceList(refs: [ref], access: evidence)
            }
        }
    }
}

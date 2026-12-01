import CandidClient
import CandidLocalization
import SwiftUI

struct ContextLoopRow: View {
    let loop: ContextLoop
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    var openReview: ((ContextEvidenceRecord) -> Void)?
    var drivesTodayQA = false
    let refresh: () async -> Void
    @ViewState private var showingEvidence = false
    @ViewState private var mutation = ContextMutation()

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xxs) {
            Text(loop.what).typography(.headline).fixedSize(horizontal: false, vertical: true)
            if let due = loop.due {
                Text(ContextDates.timestamp(due), format: .dateTime.month().day().hour().minute())
                    .typography(.secondary, digits: true).foregroundStyle(.secondary)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Space.xxs) {
                    evidenceToggle
                    resolutionActions
                }
                .fixedSize(horizontal: true, vertical: false)

                VStack(alignment: .leading, spacing: Space.xxs) {
                    evidenceToggle
                    HStack(spacing: Space.xxs) { resolutionActions }
                }
            }
            .disabled(mutation.saving)
            if mutation.saving { ProgressView().controlSize(.small).accessibilityLabel(L("正在保存")) }
            if mutation.failed { ContextFeedback(text: L("保存失败，请重试。")) }
            if showingEvidence {
                InlinePanel {
                    ContextEvidenceList(refs: loop.refs, access: evidence, openReview: openReview)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard drivesTodayQA, ContextPreview.shared.canDrive, loop.id == ContextSamples.commitment,
                  let line = note.object as? String else { return }
            switch line {
            case "context waiting evidence": showingEvidence = true
            case "context waiting review":
                guard showingEvidence, let ref = loop.refs.first, let openReview else { return }
                Task { if let record = try? await evidence.resolve(ref) { openReview(record) } }
            case "context waiting complete" where loop.state == .open: submit(.completeLoop(id: loop.id))
            default: break
            }
        }
    }

    @ViewBuilder private var evidenceToggle: some View {
        if !loop.refs.isEmpty {
            QuietButton(title: showingEvidence ? L("收起依据") : L("查看依据")) { showingEvidence.toggle() }
                .fixedSize()
        }
    }

    @ViewBuilder private var resolutionActions: some View {
        if loop.state == .open {
            QuietButton(title: L("标为完成"), emphasized: true) { submit(.completeLoop(id: loop.id)) }
                .fixedSize()
            QuietButton(title: L("放弃")) { submit(.abandonLoop(id: loop.id)) }
                .fixedSize()
        }
    }

    private func submit(_ request: ContextWrite) {
        Task { await mutation.submit(request, via: channel, refresh: refresh) }
    }
}

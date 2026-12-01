import CandidClient
import CandidLocalization
import SwiftUI

struct ContextLoopRow: View {
    let loop: ContextLoop
    let channel: ContextChannel
    let evidence: ContextEvidenceAccess
    var openReview: ((ContextEvidenceRecord) -> Void)?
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
            HStack(spacing: Space.xxs) {
                if !loop.refs.isEmpty {
                    QuietButton(title: showingEvidence ? L("收起依据") : L("查看依据")) { showingEvidence.toggle() }
                }
                if loop.state == .open {
                    QuietButton(title: L("标为完成"), emphasized: true) { submit(.completeLoop(id: loop.id)) }
                    QuietButton(title: L("放弃")) { submit(.abandonLoop(id: loop.id)) }
                }
                if mutation.saving { ProgressView().controlSize(.small).accessibilityLabel(L("正在保存")) }
            }
            .disabled(mutation.saving)
            if mutation.failed { ContextFeedback(text: L("保存失败，请重试。")) }
            if showingEvidence {
                InlinePanel {
                    ContextEvidenceList(refs: loop.refs, access: evidence, openReview: openReview)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func submit(_ request: ContextWrite) {
        Task { await mutation.submit(request, via: channel, refresh: refresh) }
    }
}

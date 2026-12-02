import CandidClient
import CandidLocalization
import SwiftUI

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

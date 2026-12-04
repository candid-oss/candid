import CandidClient
import CandidLocalization
import DesktopCore
import SwiftUI

/// Outputs belong to a screenshot, so the view is replaced when the selection changes.
struct ScreenshotEvidenceView: View {
    let screenshot: DesktopRecord
    let session: DesktopSession
    let visible: Bool

    private struct Request: Encodable {
        let screenshot_id: String
        let include_organized = true
    }

    private struct Reading: Decodable, Identifiable {
        let id: String
        let kind: String
        let speaker: String?
        let title: String?
        let text: String
    }

    private struct Recognition: Decodable {
        let method: String
        let text: String
    }

    private struct Response: Decodable {
        let results: [Recognition]
        /// Older cores supply the saved recognition text only.
        let organized: [Reading]?
    }

    @ViewState private var response: Response?
    @ViewState private var failure = false
    @ViewState private var retry = 0

    private struct LoadKey: Equatable {
        let visible: Bool
        let revision: Int
        let retry: Int
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            HStack(spacing: Space.xs) {
                let title = response?.organized?.isEmpty == false ? L("截图摘录") : L("文字识别")
                Text(title).typography(.caption, .semibold).foregroundStyle(.secondary)
                Spacer(minLength: 0)
                if !session.isDemo {
                    QuietButton(title: L("重新识别")) { session.recognition.runManually(.ocr, screenshot: screenshot) }
                        .disabled(session.recognition.activeScreenshotID == screenshot.id)
                }
            }
            if let organized = response?.organized, !organized.isEmpty {
                ForEach(organized) { reading in
                    VStack(alignment: .leading, spacing: Space.xxs) {
                        if let label = reading.kind == "message" ? reading.speaker : reading.title {
                            Text(label).typography(.secondary, .semibold)
                        }
                        Text(reading.text).typography(.body).textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if reading.id != organized.last?.id { HairlineDivider() }
                }
            } else if let text = response?.results.first(where: { $0.method == "ocr" && !$0.text.isEmpty })?.text {
                Text(text).typography(.body).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            } else if failure {
                ContextFeedback(text: L("文字读取失败，可重试。"), actionTitle: L("重试")) { retry &+= 1 }
            } else if response != nil {
                Text(L("这条资料还没有识别文字。")).typography(.secondary).foregroundStyle(.secondary)
            } else {
                ProgressView().controlSize(.small).accessibilityLabel(L("正在读取依据"))
            }
        }
        .task(id: LoadKey(visible: visible, revision: session.recognition.resultRevision, retry: retry)) {
            guard visible else { return }
            do {
                // Scrubbing past a frame does not issue a request for it.
                try await Task.sleep(for: .milliseconds(150))
                guard let channel = TimelineService.shared.channel else { throw CoreError.badResponse }
                let result: Response = try await channel.post("/v1/app_recognition", body: Request(screenshot_id: screenshot.id))
                if !Task.isCancelled { response = result; failure = false }
            } catch {
                if !Task.isCancelled { response = nil; failure = true }
            }
        }
    }
}

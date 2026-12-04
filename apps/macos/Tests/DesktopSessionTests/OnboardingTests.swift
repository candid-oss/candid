import CandidClient
import DesktopCore
import Foundation
import Testing
@testable import Candid

/// The guide's one-click Codex hookup: an earlier Candid table is replaced, everything else is kept.
@Suite struct OnboardingTests {
    @Test func codexMergeReplacesOnlyCandidTable() {
        let existing = "model = \"o3\"\n\n[mcp_servers.candid]\ncommand = \"/old\"\n\n[mcp_servers.candid.env]\nX = \"1\"\n\n[mcp_servers.other]\ncommand = \"o\"\n"
        let merged = ExternalAgentSetup.mergeCodexConfig(existing, "[mcp_servers.candid]\ncommand = \"/new\"")
        #expect(merged.contains("model = \"o3\""))
        #expect(merged.contains("[mcp_servers.other]\ncommand = \"o\""))
        #expect(!merged.contains("/old") && !merged.contains("X = \"1\""))
        #expect(merged.hasSuffix("[mcp_servers.candid]\ncommand = \"/new\"\n"))
        #expect(ExternalAgentSetup.mergeCodexConfig("", "[a]") == "[a]\n")
    }

    @Test func presetsAskOnlyForWhatTheyNeed() {
        #expect(CapturePreset.light.permissions == [.accessibility])
        #expect(!CapturePreset.standard.permissions.contains(.microphone))
        #expect(CapturePreset.full.permissions == [.screen, .accessibility, .microphone])
    }

    @Test func changingOneAppKeepsOtherPermissionsAndExclusionWins() {
        let original = OnboardingCaptureScope(excluded: ["private"], text: ["editor", "private"],
                                              screenshots: ["browser", "private"])
        #expect(original.selection(for: "private", includesContent: true) == .excluded)
        #expect(original.selection(for: "editor", includesContent: false) == .activity)
        let updated = original.applying(["private": .activity, "notes": .content, "browser": .excluded])
        #expect(updated.excluded == ["browser"])
        #expect(updated.textCandidates == ["editor", "notes"])
        #expect(updated.screenshotCandidates == ["notes"])
        #expect(updated.screenshots.contains("browser")) // Exclusion masks the existing permission.
    }

    @Test func receiptIgnoresEarlierAndSystemRecordsAndShowsSavedText() throws {
        struct Activity: Encodable {
            var anchor: AppRecord
            var latest: AppRecord
            var start_ms: Int64
            var end_ms: Int64
            let sample_count = 1
            let has_screenshot = false
            let has_issue = false
            let observations: [AppRecord] = []
            let screenshots: [AppRecord] = []
            let issues: [AppRecord] = []
            let observation_offset = 0
        }
        func activity(_ id: String, time: Int64, kind: DesktopRecordKind, text: String? = nil) -> Activity {
            let record = AppRecord(id: id, event_id: "event-" + id, ts_ms: time, kind: kind.rawValue,
                                   app_name: "Synthetic Editor", bundle_id: "test.synthetic.editor",
                                   window_title: text == nil ? "" : "Synthetic document", detail: "",
                                   run_id: "synthetic", context: AppContext(readable_text: text))
            return Activity(anchor: record, latest: record, start_ms: time, end_ms: time)
        }
        let created = [activity("second", time: 30, kind: .application),
                       activity("first", time: 25, kind: .context, text: "Synthetic quote"),
                       activity("started", time: 20, kind: .system), activity("past", time: 10, kind: .application)]
        let activities = try JSONDecoder().decode([AppActivity].self, from: JSONEncoder().encode(created))
        #expect(OnboardingReceipt.first(in: Array(activities.suffix(2)), from: 20) == nil)
        let receipt = try #require(OnboardingReceipt.first(in: activities, from: 20))
        #expect(receipt.eventID == "event-first")
        #expect(receipt.record.timestamp == Date(timeIntervalSince1970: 0.025))
        #expect(receipt.record.context?.readableText == "Synthetic quote")
        #expect(!receipt.hasScreenshot)
    }
}

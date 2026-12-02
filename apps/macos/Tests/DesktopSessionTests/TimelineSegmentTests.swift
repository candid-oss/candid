import CandidClient
import DesktopCore
import Foundation
import Testing
@testable import Candid

/// The detail under the day row follows the playhead: an organized block where there is one, the app window elsewhere.
/// SYNTHETIC data only.
@Suite struct TimelineSegmentTests {
    private let day = Date(timeIntervalSince1970: 1_800_000_000)
    private var base: Date { Calendar.current.startOfDay(for: day).addingTimeInterval(9 * 3600) }

    private func event(_ id: String, app: String = "test.synthetic.editor", at minutes: Double, until end: Double? = nil) -> DesktopTimelineEvent {
        let start = base.addingTimeInterval(minutes * 60)
        let record = DesktopRecord(id: id, timestamp: start, kind: .context, appName: app, bundleID: app,
                                   windowTitle: "Synthetic " + id, runID: "synthetic-run", activityID: id)
        return DesktopTimelineEvent(record: record, startDate: start, endDate: base.addingTimeInterval((end ?? minutes) * 60), hasScreenshot: true)
    }

    private func ms(_ minutes: Double) -> Int64 { Int64(base.addingTimeInterval(minutes * 60).timeIntervalSince1970 * 1000) }

    private var scene: TimelineScene {
        // Editor 0–20 with a one-minute glance at chat at 8, then chat 30–40 (not yet cut into a block).
        TimelineScene(events: [event("e1", at: 0, until: 8), event("c1", app: "test.synthetic.chat", at: 8, until: 9),
                               event("e2", at: 9, until: 20), event("c2", app: "test.synthetic.chat", at: 30, until: 40)],
                      day: day, now: day.addingTimeInterval(86_400 * 3))
    }

    @Test func aReadBlockIsShownByItsOrganizedName() throws {
        let block = ContextTimelineBlock(id: "b1", start: ms(0), end: ms(21), read: true, title: "SYNTHETIC 修缺口",
                                         main: "SYNTHETIC 把缺口改成按时段合并。之后补了测试。", label: "Editor · Synthetic e1")
        let segment = try #require(TimelineSegment.at(base.addingTimeInterval(5 * 60), blocks: [block], scene: scene))
        #expect(segment.id == "b1" && segment.curated)
        #expect(segment.title == "SYNTHETIC 修缺口")
        #expect(segment.episode.spans.allSatisfy { $0.start >= base && $0.start < base.addingTimeInterval(21 * 60) })
        #expect(segment.apps.first?.bundleID == "test.synthetic.editor")
    }

    @Test func anUnreadBlockIsNamedAfterItsWindowAndListsWindows() throws {
        let block = ContextTimelineBlock(id: "b1", start: ms(0), end: ms(21), read: false, title: nil, main: nil,
                                         label: "Editor · Synthetic e1")
        let segment = try #require(TimelineSegment.at(base.addingTimeInterval(5 * 60), blocks: [block], scene: scene))
        #expect(!segment.curated)
        #expect(segment.title == "Editor · Synthetic e1")
        #expect(!segment.windows.isEmpty)
    }

    @Test func minutesWithoutABlockShowTheirAppWindow() throws {
        let block = ContextTimelineBlock(id: "b1", start: ms(0), end: ms(21), read: true, title: "SYNTHETIC 修缺口", main: "SYNTHETIC 修缺口。")
        let segment = try #require(TimelineSegment.at(base.addingTimeInterval(35 * 60), blocks: [block], scene: scene))
        #expect(segment.block == nil)
        #expect(segment.title.contains("Synthetic c2"))
    }

    @Test func laneCardsGainTextAsTheyWiden() {
        #expect(TimelineBlockMark.detail(width: 40) == .block)
        #expect(TimelineBlockMark.detail(width: 80) == .title)
        #expect(TimelineBlockMark.detail(width: 140) == .titleAndLine)
        #expect(TimelineBlockMark.firstSentence("SYNTHETIC 找到原因。结果超过上限") == "SYNTHETIC 找到原因")
    }

    @Test func promptPreviewsDropHarnessMarkup() {
        #expect(TimelinePromptMark.readablePreview("<pasted_content id=\"SYNTHETIC\">长文</pasted_content> 帮我看看") == "长文 帮我看看")
        #expect(TimelinePromptMark.readablePreview("<pasted_content id=\"SYNTHETIC\">") == nil)
        #expect(TimelinePromptMark.readablePreview("a < b 且 c > d") == "a < b 且 c > d")
        #expect(TimelinePromptMark.readablePreview("看这段 <pasted_content id=\"SYN") == "看这段")
    }
}

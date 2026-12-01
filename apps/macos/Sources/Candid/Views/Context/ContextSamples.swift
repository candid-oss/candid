import CandidClient
import CandidLocalization
import Foundation

/// Synthetic input for previews and isolated QA. No disk or network access.
actor ContextSamples {
    enum Scenario: String, CaseIterable, Sendable {
        case cold, preliminary, normal, gap, error
        case noModel = "no-model"

        var modelConfigured: Bool { self != .noModel }
        var recordingStarted: Bool { self != .cold }
    }

    static let day = "2026-12-02"
    static let commitment = "synthetic-commitment"
    static let question = "synthetic-question"
    static let refID = "msg:synthetic"
    static let refFingerprint = "candid-synthetic-fingerprint"
    static let rawRecordID = "synthetic-context-evidence"
    static let entryID = "A2"
    static let threadID = "thread:synthetic"
    static var demoTitle: String { L("灯塔项目评审") }
    static var demoExcerpt: String { L("我会在下午四点前发出修订稿。") }

    nonisolated let scenario: Scenario
    private let day: Date?
    private let hasSavedResults: Bool?
    private var loopOpen = true
    private var entryDenied = false
    private var entryText: String?
    private var audience = "local_ai"
    private var questionVisible = true
    private var rejectNextWrite = false
    private var completedReads: Set<String> = []

    init(_ scenario: Scenario, day: Date? = nil, hasSavedResults: Bool? = nil) {
        self.scenario = scenario
        self.day = day
        self.hasSavedResults = hasSavedResults
    }

    /// A position shared by the fixture and the raw demo timeline.
    static func evidenceTime(on day: Date) -> Date {
        let start = Calendar.current.startOfDay(for: day)
        let elapsed = day.timeIntervalSince(start)
        return start.addingTimeInterval(max(60, floor((elapsed - 120) / 60) * 60))
    }

    private var dayKey: String { day.map { ContextDates.key($0) } ?? Self.day }
    private var evidenceTime: Date { day.map(Self.evidenceTime) ?? ContextDates.timestamp(1796192460000) }
    private var evidenceMS: Int64 { Int64(evidenceTime.timeIntervalSince1970 * 1_000) }

    private func milliseconds(at hour: Int) -> Int64 {
        guard let day, let date = Calendar.current.date(bySettingHour: hour, minute: 0, second: 0, of: day) else {
            return hour == 15 ? 1796194800000 : 1796198400000
        }
        return Int64(date.timeIntervalSince1970 * 1_000)
    }

    nonisolated var channel: ContextChannel { ContextChannel { data in try await self.respond(data) } }

    func failNextWrite() { rejectNextWrite = true }

    func finished(_ actions: Set<String>) -> Bool { actions.isSubset(of: completedReads) }

    func evidenceRecord(_ ref: ContextRef) -> ContextEvidenceRecord? {
        defer { completedReads.insert("evidence") }
        guard ref.id == Self.refID, ref.kind == "message", ref.revision == 1,
              ref.revisionFingerprint == Self.refFingerprint, ref.span?.start == 0, ref.span?.end == 14 else { return nil }
        return ContextEvidenceRecord(ref: ref, source: "mail", title: Self.demoTitle,
                                     excerpt: Self.demoExcerpt,
                                     time: evidenceTime,
                                     availability: scenario == .gap ? .retainedExcerpt : .original)
    }

    private func respond(_ data: Data) throws -> Data {
        guard let request = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let action = request["action"] as? String else { throw CoreError.badResponse }
        defer { completedReads.insert(action) }
        let response: [String: Any]
        switch action {
        case "coldstart": response = progress
        case "today": response = try today(request["date"] as? String ?? dayKey)
        case "now":
            guard scenario != .error else { throw unavailable }
            response = now
        case "loops":
            response = ["items": request["owner"] as? String == "self" ? loops : []]
        case "work_threads": response = ["items": hasResults ? [thread] : []]
        case "work_thread":
            guard hasResults, request["id"] as? String == Self.threadID else { throw notFound }
            response = thread.merging(
                ["blocks": [["id": "block:synthetic", "main": L("归并第二轮评审意见。"),
                             "start": evidenceMS - 660_000, "end": evidenceMS, "refs": [ref]]]]
            ) { _, detail in detail }
        case "about_me": response = try aboutMe(request)
        case "attention": response = ["items": attention]
        case "collaboration_profile":
            response = ["text": L("先列出评审中的分歧，再写结论。"), "version": 1]
        case "correct", "audience", "deny", "loop_state", "answer", "mute", "note", "undo":
            try write(action, request)
            response = ["ok": true]
        default: throw CoreError.badResponse
        }
        return try JSONSerialization.data(withJSONObject: response)
    }

    private var hasResults: Bool { hasSavedResults ?? (scenario != .cold) }
    private var notFound: CoreError { .service(status: 404, code: "not_found", message: L("这条来源已不可用")) }
    private var unavailable: CoreError { .unreachable(L("合成测试中的读取错误")) }

    private var progress: [String: Any] {
        let state: String
        var sources: [[String: Any]] = []
        switch scenario {
        case .cold: state = "not_started"
        case .preliminary:
            state = "preliminary"
            sources = [["source": "mail", "processed": 12, "phase": "complete", "needs_user_action": false]]
        case .gap:
            state = "backfilling"
            sources = [["source": "mail", "processed": 12, "total": 18, "phase": "waiting",
                        "reason": "permission_denied", "needs_user_action": true]]
        default: state = "complete"
        }
        return ["state": state, "sources": sources]
    }

    private var ref: [String: Any] {
        ["id": Self.refID, "kind": "message", "revision": 1,
         "revision_fingerprint": Self.refFingerprint, "span": ["start": 0, "end": 14]]
    }

    private var thread: [String: Any] {
        ["id": Self.threadID, "title": L("灯塔项目评审"), "summary": L("归并第二轮评审意见。"),
         "last_active": evidenceMS, "refs": [ref]]
    }

    private var loops: [[String: Any]] {
        guard hasResults, loopOpen else { return [] }
        return [["id": Self.commitment, "owner": "self", "what": L("发出修订稿"),
                 "since": evidenceMS, "due": milliseconds(at: 16), "state": "open", "refs": [ref]]]
    }

    private var now: [String: Any] {
        var value: [String: Any] = ["loops": loops]
        if hasResults { value["thread"] = thread }
        if scenario == .gap { value["gaps"] = gaps }
        return value
    }

    private func today(_ date: String) throws -> [String: Any] {
        guard scenario != .error else { throw unavailable }
        let isToday = date == dayKey
        let hasDayResults = isToday && hasResults
        let schedule: [[String: Any]] = hasDayResults
            ? [["id": "synthetic-calendar", "title": L("方案评审"),
                "start": milliseconds(at: 15), "end": milliseconds(at: 15) + 1_800_000, "refs": []]] : []
        var response: [String: Any] = ["date": date, "schedule": schedule, "threads": hasDayResults ? [thread] : [],
                                       "changes": [], "gaps": []]
        if isToday {
            response["now"] = now
            response["waiting_on_you"] = loops
            response["waiting_on_you_total"] = loops.count
            response["near_meetings"] = schedule
        }
        if isToday, scenario == .gap { response["gaps"] = gaps }
        return response
    }

    private var gaps: [[String: Any]] {
        [["id": "gap:synthetic", "source": "mail", "start": evidenceMS,
          "end": NSNull(), "step": 1, "reason_code": "permission_denied", "filled": false,
          "needs_user_action": true]]
    }

    private func aboutMe(_ request: [String: Any]) throws -> [String: Any] {
        guard scenario != .error else { throw unavailable }
        let ids = request["entries"] as? [String]
        guard hasResults, !entryDenied, ids?.contains(Self.entryID) ?? true else { return ["items": []] }
        var entry: [String: Any] = ["id": Self.entryID, "question": L("在做什么"),
                                    "line": entryText ?? L("正在整理灯塔项目第二轮评审。"),
                                    "status": entryText != nil ? "corrected" : scenario == .preliminary ? "preliminary" : "stable",
                                    "audience": audience, "version": entryText == nil ? 1 : 2, "updated_at": evidenceMS]
        if request["level"] as? String != "line" {
            entry["paragraph"] = entryText ?? L("你在归并意见，答应下午发出修订稿。")
        }
        if request["level"] as? String == "evidence" {
            entry["refs"] = [ref]
        }
        return ["items": [entry]]
    }

    private var attention: [[String: Any]] {
        guard hasResults, questionVisible else { return [] }
        return [["id": Self.question, "kind": "review_followup", "text": L("这次评审还需要跟进吗？"),
                 "needs_user_action": true, "question_version": 2, "refs": [ref],
                 "options": [["id": "yes", "label": L("需要")], ["id": "no", "label": L("已经结束")]]]]
    }

    private func write(_ action: String, _ request: [String: Any]) throws {
        if rejectNextWrite {
            rejectNextWrite = false
            throw CoreError.service(status: 409, code: "conflict", message: L("资料已更新，请重试。"))
        }
        switch action {
        case "loop_state":
            guard request["id"] as? String == Self.commitment else { throw notFound }
            loopOpen = false
        case "correct", "audience", "deny":
            guard request["target"] as? String == Self.entryID, !entryDenied else { throw notFound }
            if action == "correct" { entryText = request["text"] as? String }
            if action == "deny" { entryDenied = true }
            if action == "audience", let level = request["level"] as? String { audience = level }
        case "answer":
            guard request["question"] as? String == Self.question, request["version"] as? Int == 2,
                  ["yes", "no"].contains(request["choice"] as? String ?? "") else { throw CoreError.badResponse }
            questionVisible = false
        case "mute": questionVisible = false
        default: break
        }
    }
}

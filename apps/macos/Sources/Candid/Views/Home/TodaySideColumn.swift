import CandidClient
import CandidLocalization
import SwiftUI

/// A menu bar request survives reopening the window. A fresh request also works when Today is already selected.
@MainActor @Observable final class TodayNavigation {
    struct Request: Equatable {
        let id = UUID()
        let item: ContextStatusGlance.Next
    }

    static let shared = TodayNavigation()
    var next: Request?
}

enum TodayAnchor: Hashable {
    case schedule, waiting, appointment(String), loop(String)

    static func matches(_ loop: ContextLoop, _ item: ContextStatusGlance.Next) -> Bool {
        item.kind == "reply" && item.title == loop.what && item.who == loop.counterpart && item.since == loop.since
    }
}

struct TodayAppointment: Identifiable {
    let id: String
    let title: String
    let start: Date
    let end: Date?
    let allDay: Bool
    let location: String?
    let briefing: String?
    let refs: [ContextRef]

    func matches(_ item: ContextStatusGlance.Next) -> Bool {
        guard item.kind == "meeting", let ms = item.start, item.title == title else { return false }
        return abs(ContextDates.timestamp(ms).timeIntervalSince(start)) < 1
    }

    static func rows(schedule: [ContextSchedule], system: AgendaDay?) -> [Self] {
        var live = (system?.allDay ?? []) + (system?.rows.map(\.event) ?? [])
        var result = schedule.map { item in
            let start = ContextDates.timestamp(item.start)
            let end = item.end.map(ContextDates.timestamp)
            // Match occurrences, using the saved row for its current briefing and evidence.
            let index = live.firstIndex { event in
                event.title == item.title && abs(event.start.timeIntervalSince(start)) < 1
                    && end.map { abs(event.end.timeIntervalSince($0)) < 1 } != false
            }
            let event = index.map { live.remove(at: $0) }
            return Self(id: item.id, title: item.title, start: start, end: end, allDay: event?.isAllDay ?? false,
                        location: event?.location, briefing: item.briefing, refs: item.refs)
        }
        result += live.map { event in
            Self(id: event.id, title: event.title, start: event.start, end: event.end, allDay: event.isAllDay,
                 location: event.location, briefing: nil, refs: [])
        }
        return result.sorted {
            if $0.allDay != $1.allDay { return $0.allDay }
            return ($0.start, $0.title, $0.id) < ($1.start, $1.title, $1.id)
        }
    }
}

struct TodaySideColumn: View {
    let model: AIPageModel
    let source: ContextSurfaceSource?
    let appointments: [TodayAppointment]
    let today: ContextToday?
    let isToday: Bool
    let focus: ContextStatusGlance.Next?
    let focusLoop: ContextLoop?
    let contextFailed: Bool
    let openConversation: (AIConversation?) -> Void
    let openSettings: (String) -> Void
    let openEvidence: (ContextEvidenceRecord) -> Void
    let refresh: () async -> Void

    @ViewState private var chats = TodayConversationList()
    @ViewState private var shownAppointments = 4
    @ViewState private var additionalLoops: [ContextLoop]?
    @ViewState private var loopCursor: String?
    @ViewState private var loadingLoops = false
    @ViewState private var loopFailed = false
    @ViewState private var showAllReminders = false

    private var conversations: [AIConversation] {
        let current = model.conversation
        var history = chats.items
        if !current.messages.isEmpty {
            history.removeAll { $0.id == current.id }
            history.append(current)
        }
        return history.sorted { $0.updated > $1.updated }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            schedule
            if isToday {
                reminders
                waiting
                history
            }
        }
        .onChange(of: today?.date) { _, _ in additionalLoops = nil; loopCursor = nil }
        .task(id: TimelineService.shared.channel?.socketPath) {
            if isToday { await chats.loadInitial() }
        }
        .onChange(of: isToday) { _, shown in
            if shown, chats.items.isEmpty { Task { await chats.loadInitial() } }
        }
    }

    private var schedule: some View {
        TodayCard(title: L("日程")) {
            if appointments.isEmpty {
                if isToday && model.calendarAccess != .granted {
                    permission(.calendar)
                } else if today != nil || isToday {
                    Text(L("今天没有日程")).typography(.secondary).foregroundStyle(.secondary)
                }
            } else {
                let focused = appointments.first { row in focus.map(row.matches) == true }
                let shown = appointments.prefix(shownAppointments)
                let rows = focused.map { target in shown.contains(where: { $0.id == target.id }) ? Array(shown) : Array(shown) + [target] }
                    ?? Array(shown)
                ForEach(rows) { appointment in
                    appointmentRow(appointment, selected: appointment.id == focused?.id)
                        .id(TodayAnchor.appointment(appointment.id))
                }
                if appointments.count > rows.count {
                    QuietButton(title: L("更多")) { shownAppointments += 8 }
                }
            }
            if let problem = model.problems["agenda"], isToday { InlineMessage(kind: .warning, text: problem) }
        }
        .id(TodayAnchor.schedule)
    }

    private func appointmentRow(_ appointment: TodayAppointment, selected: Bool) -> some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            HStack(alignment: .firstTextBaseline, spacing: Space.s) {
                Text(appointment.allDay ? L("全天") : appointment.start.clockText)
                    .typography(.secondary, .medium, digits: true).foregroundStyle(.secondary)
                    .frame(width: 42, alignment: .leading)
                VStack(alignment: .leading, spacing: Space.xxs) {
                    Text(appointment.title).typography(.headline).fixedSize(horizontal: false, vertical: true)
                    if let location = appointment.location, !location.isEmpty {
                        Text(location).typography(.secondary).foregroundStyle(.secondary).lineLimit(2)
                    }
                }
            }
            if let briefing = appointment.briefing, !briefing.isEmpty {
                VStack(alignment: .leading, spacing: Space.xxs) {
                    Text(L("会前要点")).typography(.caption, .semibold).foregroundStyle(.secondary)
                    Text(briefing).typography(.body).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                }
            }
            if !appointment.refs.isEmpty, let source {
                DisclosureRow(L("查看依据")) {
                    ContextEvidenceList(refs: appointment.refs, access: source.evidence, openReview: openEvidence)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, Space.xs).padding(.vertical, Space.xxs)
        .background(selected ? Surface.selected.color : .clear, in: RoundedRectangle(cornerRadius: Radius.medium))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var reminders: some View {
        TodayCard(title: L("待办")) {
            if model.remindersAccess != .granted {
                permission(.reminders)
            } else if model.reminders.items.isEmpty, model.reminders.tomorrow == 0 {
                Text(L("今天没有到期的提醒")).typography(.secondary).foregroundStyle(.secondary)
            } else {
                let items = model.reminders.items
                ForEach(items.prefix(showAllReminders ? items.count : 4)) { item in
                    HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                        Image(systemName: "circle").typography(.caption).foregroundStyle(.secondary).accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: Space.xxs) {
                            Text(item.reminder.title).typography(.headline).lineLimit(2)
                            if item.overdueDays > 0 {
                                Text(L("逾期 %@ 天", item.overdueDays)).typography(.secondary).foregroundStyle(Palette.warning)
                            } else {
                                Text(item.reminder.due.clockText).typography(.secondary, digits: true).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                if items.count > 4 {
                    QuietButton(title: showAllReminders ? L("收起") : L("查看全部 %@ 项", items.count)) {
                        showAllReminders.toggle()
                    }
                }
                if model.reminders.tomorrow > 0 {
                    Text(L("＋ %@ 条明天到期", model.reminders.tomorrow))
                        .typography(.caption).foregroundStyle(.secondary)
                }
            }
        }
    }

    @ViewBuilder private func permission(_ kind: AgendaKind) -> some View {
        let access = kind == .calendar ? model.calendarAccess : model.remindersAccess
        let title = kind == .calendar ? L("接入日历") : L("授权")
        QuietButton(title: access == .denied ? L("设置 %@",
                    kind == .calendar ? L("日历") : L("提醒事项")) : title) {
            if access == .denied {
                openSettings("calendar")
            } else {
                Task { await model.requestAccess(kind) }
            }
        }
    }

    @ViewBuilder private var waiting: some View {
        if let source {
            TodayCard(title: L("等你处理")) {
                if let today {
                    let preview = today.waitingOnYou ?? []
                    let initial = additionalLoops ?? preview
                    let extra = focusLoop.flatMap { focused in initial.contains { $0.id == focused.id } ? nil : focused }
                    let rows = initial + (extra.map { [$0] } ?? [])
                    if rows.isEmpty {
                        Text(L("没有等你处理的事")).typography(.secondary).foregroundStyle(.secondary)
                    }
                    ForEach(rows) { loop in
                        let selected = focus.map { TodayAnchor.matches(loop, $0) } ?? false
                        VStack(alignment: .leading, spacing: Space.xxs) {
                            if let person = loop.counterpart, !person.isEmpty {
                                Text(person).typography(.secondary, .semibold).foregroundStyle(Palette.accent)
                            }
                            ContextLoopRow(loop: loop, channel: source.channel, evidence: source.evidence,
                                           openReview: openEvidence, drivesTodayQA: true) {
                                await refresh()
                                if additionalLoops != nil { await loadLoops(from: nil) }
                            }
                        }
                        .padding(.horizontal, Space.xs).padding(.vertical, Space.xxs)
                        .background(selected ? Surface.selected.color : .clear, in: RoundedRectangle(cornerRadius: Radius.medium))
                        .id(TodayAnchor.loop(loop.id))
                    }
                    if let total = today.waitingOnYouTotal, total > preview.count, additionalLoops == nil {
                        QuietButton(title: L("查看全部 %@ 项", total)) { Task { await loadLoops(from: nil) } }
                            .disabled(loadingLoops)
                    }
                    if let loopCursor {
                        QuietButton(title: L("更多")) { Task { await loadLoops(from: loopCursor) } }
                            .disabled(loadingLoops)
                    }
                    if loadingLoops { ProgressView().controlSize(.small) }
                    if loopFailed {
                        ContextFeedback(text: L("加载承诺失败"), actionTitle: L("重试")) { Task { await loadLoops(from: loopCursor) } }
                    }
                } else if !contextFailed {
                    ProgressView().controlSize(.small).accessibilityLabel(L("正在加载今天"))
                }
            }
            .id(TodayAnchor.waiting)
        }
    }

    private func loadLoops(from cursor: String?) async {
        guard let channel = source?.channel, !loadingLoops else { return }
        loadingLoops = true
        defer { loadingLoops = false }
        do {
            let page = try await channel.read(.loops(owner: .me, cursor: cursor))
            let prior = cursor == nil ? [] : (additionalLoops ?? [])
            let seen = Set(prior.map(\.id))
            additionalLoops = prior + page.items.filter { !seen.contains($0.id) }
            loopCursor = page.nextCursor
            loopFailed = false
        } catch {
            loopFailed = true
        }
    }

    private var history: some View {
        TodayCard(title: L("历史对话")) {
            if chats.failed {
                QuietButton(title: L("重试")) { Task { await chats.loadNext() } }
            } else if chats.loading && conversations.isEmpty {
                ProgressView().controlSize(.small).accessibilityLabel(L("历史对话"))
            } else if conversations.isEmpty {
                QuietButton(title: L("问 AI")) { openConversation(nil) }
            } else {
                ForEach(conversations) { item in
                    Button { openConversation(item) } label: {
                        HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                            Text(item.title).typography(.headline).lineLimit(2)
                            Spacer(minLength: Space.xxs)
                            Text(item.updated, format: .dateTime.month().day())
                                .typography(.caption, digits: true).foregroundStyle(.secondary).fixedSize()
                            Image(systemName: "chevron.right").typography(.caption).foregroundStyle(.tertiary).accessibilityHidden(true)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, Space.xxs).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(model.turnRunning && item.id != model.conversation.id)
                }
                if chats.nextCursor != nil {
                    QuietButton(title: L("更多")) { Task { await chats.loadNext() } }.disabled(chats.loading)
                }
            }
        }
    }
}

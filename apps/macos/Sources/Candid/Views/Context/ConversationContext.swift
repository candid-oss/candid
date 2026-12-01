import CandidLocalization
import Foundation

/// The default lookup attached to one question. Core run authorization still
/// determines which dates, sources and records Pi may read.
enum ConversationContext {
    case day(Date)
    case now

    func turn(at sentAt: Date, calendar: Calendar = .current) -> (item: AIContextItem, instruction: String) {
        let iso = Date.ISO8601FormatStyle(timeZoneSeparator: .colon, timeZone: calendar.timeZone)
        let zone = calendar.timeZone.identifier
        switch self {
        case .day(let date):
            let key = ContextDates.key(date, in: calendar.timeZone)
            let item = AIContextItem(id: "conversation-day:" + key, kind: L("日期"), title: key, detail: zone)
            guard let day = calendar.dateInterval(of: .day, for: date) else {
                return (item, L("这次提问选定了本地日期 %@（%@）。", key, zone))
            }
            let instruction = L("这次提问选定了本地日期 %@（%@）。查询这一天的记录时，用 %@ 到 %@ 作为起止时间。如果提问明确指定了别的时间，按提问使用那个时间。",
                                key, zone, day.start.formatted(iso), day.end.formatted(iso))
            return (item, instruction)
        case .now:
            let instant = sentAt.formatted(iso)
            return (AIContextItem(id: "conversation-now:" + instant, kind: L("此刻"), title: instant, detail: zone),
                    L("这次提问来自悬浮球，发送时刻为 %@（%@）。需要即时背景时，先查这个时刻附近的记录。如果提问明确指定了别的时间，按提问使用那个时间。",
                      instant, zone))
        }
    }
}

import CandidClient
import CandidLocalization
import SwiftUI

/// The day row of the timeline page (docs/plans/release-recovery.md#timeline-sizes): the date with ‹ › and the
/// calendar, one line of facts, then 片段 / 节律 and 资料 on the right. Its own view, so it is evaluated when the day
/// or its facts change, not with the playhead or the lanes.
struct TimelineDayHeader: View {
    let date: Date
    let factLine: String
    let showsModes: Bool
    @Binding var mode: TimelineMode
    let jumper: DateJumperModel?
    let onShift: (Int) -> Void
    let onPick: (Date) -> Void
    var openLibrary: (() -> Void)?

    var body: some View {
        let _ = TimelinePerf.tick(.headerBody)
        HStack(alignment: .center, spacing: Space.s) {
            DayTitle(date: date, jumper: jumper, onShift: onShift, onPick: onPick)
            Text(factLine).typography(.secondary, digits: true).foregroundStyle(.secondary).lineLimit(1)
                .contentTransition(.opacity)
            Spacer(minLength: Space.s)
            PillSwitcher(items: [(TimelineMode.episodes, L("片段")), (.rhythm, L("节律"))], selection: $mode, scale: .secondary)
                .opacity(showsModes ? 1 : 0)
            if let openLibrary {
                ChipButton(title: L("资料"), systemImage: "tray", action: openLibrary)
                    .help(L("录音、文件和导入的图片"))
            }
        }
        .animation(Motion.spring, value: date)
    }
}

/// At most three things worth a glance, only when there are any: organizing that is not running (with the switch
/// that fixes it), what waits on you, the next meeting. Each chip is one line, cut to fit.
struct TimelineGlanceStrip: View {
    let isToday: Bool
    let modelConfigured: Bool
    let context: TimelineDayContext
    var openModel: (() -> Void)?
    var openReview: ((ContextLoop) -> Void)?
    @ViewState private var workflows = WorkflowControlModel()
    private let organization = OrganizationControl.shared

    private enum Chip: Identifiable {
        case paused, featuresOff(first: String, count: Int), noModel
        case waiting(ContextLoop), more(Int), meeting(ContextSchedule)
        var id: String {
            switch self {
            case .paused: "paused"
            case .featuresOff: "off"
            case .noModel: "model"
            case .waiting(let loop): "loop:" + loop.id
            case .more: "more"
            case .meeting(let item): "meeting:" + item.id
            }
        }
    }

    private var chips: [Chip] {
        var chips: [Chip] = []
        if !modelConfigured { chips.append(.noModel) }
        else if organization.enabled == false { chips.append(.paused) }
        else if let first = workflows.organizationOff.first { chips.append(.featuresOff(first: first, count: workflows.organizationOff.count)) }
        if isToday {
            let room = 3 - chips.count - (context.nextMeeting == nil ? 0 : 1)
            let shown = context.waiting.prefix(max(0, room))
            chips += shown.map(Chip.waiting)
            if context.waitingTotal > shown.count, chips.count < 3 - (context.nextMeeting == nil ? 0 : 1), !shown.isEmpty {
                chips[chips.count - 1] = .more(context.waitingTotal)
            }
            if let meeting = context.nextMeeting, chips.count < 3 { chips.append(.meeting(meeting)) }
        }
        return Array(chips.prefix(3))
    }

    var body: some View {
        let chips = self.chips
        HStack(spacing: Space.xs) {
            ForEach(chips) { chip in view(chip) }
            Spacer(minLength: 0)
        }
        .frame(height: chips.isEmpty ? 0 : ControlHeight.button)
        .opacity(chips.isEmpty ? 0 : 1)
        .task(id: TimelineService.shared.channel?.socketPath) {
            guard TimelineService.shared.channel != nil else { return }
            async let setting: Void = organization.refresh()
            await workflows.refresh(includeActivity: false)
            await setting
        }
    }

    @ViewBuilder private func view(_ chip: Chip) -> some View {
        switch chip {
        case .noModel:
            GlanceChip(dot: Palette.warning, key: L("整理没在运行"), text: L("还没有可用的模型"), action: (L("设置模型"), openModel))
        case .paused:
            GlanceChip(dot: Palette.warning, key: L("整理已暂停"), text: L("仍在记录"),
                       action: (L("继续整理"), { Task { _ = await organization.setEnabled(true) } }))
        case .featuresOff(let first, let count):
            GlanceChip(dot: Palette.warning, key: L("整理没在运行"),
                       text: count == 1 ? L("%@是关的", OrganizationStatusRow.title(first))
                                        : L("%@等 %@ 项是关的", OrganizationStatusRow.title(first), count),
                       action: (workflows.saving ? L("正在打开…") : L("打开"), { Task { await workflows.enableOrganization() } }))
        case .waiting(let loop):
            GlanceChip(dot: Palette.warning, key: L("等你"), text: loop.what,
                       action: openReview.map { open in (nil, { open(loop) }) } ?? (nil, nil))
        case .more(let total):
            GlanceChip(dot: Palette.warning, key: L("等你"), text: L("还有 %@ 件", total), action: (nil, nil))
        case .meeting(let item):
            let start = ContextDates.timestamp(item.start)
            let minutes = max(0, Int(start.timeIntervalSinceNow / 60))
            GlanceChip(dot: nil, key: L("下一场"), text: "\(start.clockText) \(item.title)",
                       trailing: minutes < 120 ? L("还有 %@ 分钟", minutes) : nil, action: (nil, nil))
        }
    }
}

/// One glance chip: a hairline capsule at most 360 pt wide, a status dot, a quiet key, the text, an optional action.
private struct GlanceChip: View {
    let dot: Color?
    let key: String
    let text: String
    var trailing: String?
    let action: (title: String?, run: (() -> Void)?)
    @ViewState private var hovering = false

    var body: some View {
        let content = HStack(spacing: 6) {
            if let dot { Circle().fill(dot).frame(width: 7, height: 7) }
            Text(key).foregroundStyle(.secondary)
            Text(text).fontWeight(.semibold).lineLimit(1).truncationMode(.tail)
            if let trailing { Text(trailing).foregroundStyle(.tertiary).lineLimit(1).fixedSize() }
            if let title = action.title, action.run != nil {
                Text(title).underline().foregroundStyle(.secondary).fixedSize()
            }
        }
        .typography(.secondary)
        .padding(.horizontal, 10).frame(height: ControlHeight.button)
        .frame(maxWidth: 360, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: Radius.small, style: .continuous).fill(hovering && action.run != nil ? Surface.hover.color : Surface.wash.color))
        .overlay(RoundedRectangle(cornerRadius: Radius.small, style: .continuous).strokeBorder(Surface.hairline, lineWidth: Surface.hairlineWidth))
        if let run = action.run {
            Button(action: run) { content }.buttonStyle(.plain).onHover { hovering = $0 }.help(text)
        } else {
            content.help(text)
        }
    }
}

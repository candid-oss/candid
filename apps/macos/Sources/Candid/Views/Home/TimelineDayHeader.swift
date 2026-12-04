import CandidClient
import CandidLocalization
import SwiftUI

/// The day row of the timeline page (docs/design/timeline.md#timeline-sizes): the date with ‹ › and the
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
    var returnToToday: (() -> Void)?

    var body: some View {
        let _ = TimelinePerf.tick(.headerBody)
        HStack(alignment: .center, spacing: Space.s) {
            if let returnToToday {
                ChromeButton(systemImage: "chevron.backward", help: L("返回"), action: returnToToday)
            }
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

/// A quiet, actionable explanation when organizing is unavailable.
struct TodayOrganizingNotice: View {
    let modelConfigured: Bool
    var openModel: (() -> Void)?
    @ViewState private var workflows = WorkflowControlModel()
    private let organization = OrganizationControl.shared

    private enum Chip: Identifiable {
        case paused, featuresOff(first: String, count: Int), noModel
        var id: String {
            switch self {
            case .paused: "paused"
            case .featuresOff: "off"
            case .noModel: "model"
            }
        }
    }

    private var chips: [Chip] {
        var chips: [Chip] = []
        if !modelConfigured { chips.append(.noModel) }
        else if organization.enabled == false { chips.append(.paused) }
        else if let first = workflows.organizationOff.first { chips.append(.featuresOff(first: first, count: workflows.organizationOff.count)) }
        return chips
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
        }
    }
}

/// An organizing status with one optional recovery action.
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
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: Radius.small, style: .continuous).fill(hovering && action.run != nil ? Surface.hover.color : Surface.wash.color))
        .overlay(RoundedRectangle(cornerRadius: Radius.small, style: .continuous).strokeBorder(Surface.hairline, lineWidth: Surface.hairlineWidth))
        if let run = action.run {
            Button(action: run) { content }.buttonStyle(.plain).onHover { hovering = $0 }.help(text)
        } else {
            content.help(text)
        }
    }
}

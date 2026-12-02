import AppKit
import CandidLocalization
import DesktopCore
import SwiftUI

/// One line of "what else happened then": icon, title, quiet detail; the
/// whole row is a button with a hover tint.
struct FactRow: View {
    let systemImage: String
    let tint: Color
    let title: String
    let detail: String?
    var secondaryTitle = false
    let action: () -> Void
    @ViewState private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: Space.s) {
                Image(systemName: systemImage).foregroundStyle(tint).frame(width: 16)
                Text(title).foregroundStyle(secondaryTitle ? .secondary : .primary).lineLimit(1)
                if let detail { Text(detail).foregroundStyle(.secondary).monospacedDigit().lineLimit(1) }
                Spacer(minLength: 0)
            }
            .typography(.body)
            .padding(.vertical, 6).padding(.horizontal, Space.xs)
            .background(RoundedRectangle(cornerRadius: Radius.small, style: .continuous).fill(hovering ? Surface.hover.color : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.horizontal, -Space.xs)
        .onHover { hovering = $0 }
    }
}

/// An AI instruction opened from the AI lane, in place of the stage. The
/// reply is read from its source on request and never stored here.
struct AIPromptDetailView: View {
    let model: AIInteractionTimeline
    let mark: TimelinePromptMark?
    let scene: TimelineScene
    /// This instruction's place among the day's instructions (1-based) and how many there are.
    var position: (index: Int, count: Int)?
    var onStep: (Int) -> Void = { _ in }
    let onOpen: (TimelineTarget) -> Void
    let onClose: () -> Void

    var body: some View {
        ZStack(alignment: .topLeading) {
            RoundedRectangle(cornerRadius: Radius.card, style: .continuous).fill(.regularMaterial)
                .overlay(RoundedRectangle(cornerRadius: Radius.card, style: .continuous).strokeBorder(Surface.hover.color, lineWidth: 0.5))
                .shadow(color: .black.opacity(0.14), radius: 34, y: 14)
            VStack(alignment: .leading, spacing: Space.m) {
                header
                HStack(alignment: .top, spacing: Space.l) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: Space.s) {
                            if let detail = model.detail {
                                if let note = model.sourceNote { InlineMessage(kind: .note, text: note) }
                                // The instruction as one compact block (empty paragraphs and blank runs dropped).
                                let prompt = AIReplyText.normalize(detail.paragraphs.map(\.text))
                                if !prompt.isEmpty {
                                    AIReplyView(text: prompt)
                                        .padding(Space.m).frame(maxWidth: .infinity, alignment: .leading)
                                        .background(RoundedRectangle(cornerRadius: Radius.large, style: .continuous).fill(Surface.fill.color))
                                }
                                if let reply = model.reply {
                                    SectionLabel(L("AI 的回复 · 从会话文件现读，不存进时间线"))
                                    AIReplyView(text: reply)
                                        .padding(Space.m).frame(maxWidth: .infinity, alignment: .leading)
                                        .overlay(RoundedRectangle(cornerRadius: Radius.large, style: .continuous).strokeBorder(Surface.hairline))
                                } else if model.replyLoading {
                                    HStack(spacing: Space.s) {
                                        ProgressView().controlSize(.small)
                                        Text(L("正在读取回复…")).typography(.secondary).foregroundStyle(.secondary)
                                    }
                                }
                            } else if let error = model.error {
                                InlineMessage(kind: .warning, text: error)
                            } else {
                                ProgressView().controlSize(.small)
                            }
                        }
                    }
                    side.frame(width: 260)
                }
            }
            .padding(Space.l)
        }
        // The reply is read as soon as the instruction is shown; it stays out of the timeline's storage.
        .task(id: model.detail?.event?.id) {
            if model.detail != nil, model.reply == nil, model.canReadReply { await model.readReply() }
        }
    }

    private var header: some View {
        HStack(spacing: Space.s) {
            Text(mark?.kind == .note ? L("笔记") : L("AI 指令")).typography(.section)
                .foregroundStyle(LinearGradient(colors: AIGradient.colors, startPoint: .leading, endPoint: .trailing))
            if let mark { Text(mark.end.map { "\(mark.start.clockText) – \($0.clockText)" } ?? mark.start.clockText).typography(.secondary, digits: true).foregroundStyle(.secondary) }
            Spacer()
            if let position, position.count > 1 {
                HStack(spacing: 2) {
                    ChromeButton(systemImage: "chevron.left", help: L("上一条指令（←）")) { onStep(-1) }.disabled(position.index <= 1)
                    Text("\(position.index) / \(position.count)").typography(.secondary, digits: true).foregroundStyle(.secondary)
                    ChromeButton(systemImage: "chevron.right", help: L("下一条指令（→）")) { onStep(1) }.disabled(position.index >= position.count)
                }
            }
            let links = model.sourceLinks
            if !links.isEmpty {
                QuietMenu(title: L("打开来源")) {
                    if let command = links.resumeCommand {
                        Button(L("在终端继续这个会话"), systemImage: "terminal") { SourceJump.runInTerminal(command) }
                        Button(L("复制继续命令"), systemImage: "doc.on.doc") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(command, forType: .string) }
                    }
                    if let file = links.file {
                        Button(L("在访达中显示会话文件"), systemImage: "folder") { NSWorkspace.shared.activateFileViewerSelecting([file]) }
                    }
                    if let project = links.project {
                        Button(L("打开项目文件夹"), systemImage: "folder.badge.gearshape") { NSWorkspace.shared.open(project) }
                    }
                }
            }
            if let mark, let text = mark.preview {
                QuietButton(title: L("复制指令文字")) { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(text, forType: .string) }
            }
            ChromeButton(systemImage: "xmark", help: L("收起（Esc）"), action: onClose)
        }
    }

    @ViewBuilder private var side: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            if let payload = model.detail?.payload {
                VStack(alignment: .leading, spacing: Space.xxs) {
                    SectionLabel(L("工作"))
                    if case .string(let status)? = payload["status"] {
                        row(L("状态"), ["running": L("工作中"), "done": L("已完成"), "completed": L("已完成"), "interrupted": L("已中断")][status] ?? status)
                    }
                    if case .object(let tools)? = payload["tool_calls"] {
                        row(L("工具调用"), L("%@ 次", tools.values.reduce(Int64(0)) { total, value in if case .int(let n) = value { total + n } else { total } }))
                    }
                    if case .int(let count)? = payload["followups"], count > 0 { row("追问", "\(count) 条") }
                    if case .string(let agent)? = payload["agent"] { row("来源", ["codex": "Codex", "claude_code": "Claude Code", "pi": "pi"][agent] ?? agent) }
                }
            }
            if let mark, let episode = scene.episodes.last(where: { $0.kind == .app && $0.start <= mark.start && $0.end >= mark.start }) {
                VStack(alignment: .leading, spacing: Space.xxs) {
                    SectionLabel(L("当时的屏幕"))
                    FactRow(systemImage: "display", tint: AppTint.color(for: episode.bundleID), title: episode.title, detail: episode.start.clockText) {
                        onOpen(.episode(episode.id))
                    }
                }
            }
            Spacer(minLength: 0)
        }
    }

    private func row(_ title: String, _ value: String) -> some View {
        HStack { Text(title).foregroundStyle(.secondary); Spacer(); Text(value) }.typography(.body).padding(.vertical, 3)
    }
}

/// Small caption heading inside a panel.
private struct SectionLabel: View {
    let text: String
    init(_ text: String) { self.text = text }
    var body: some View { Text(text).typography(.caption).foregroundStyle(.tertiary) }
}

/// Continues an agent session in Terminal. The command is written to a private `.command` file that Terminal
/// opens; no automation permission is needed and nothing runs until Terminal starts it.
enum SourceJump {
    static func runInTerminal(_ command: String) {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("candid-resume", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let file = dir.appendingPathComponent(UUID().uuidString + ".command")
        let script = "#!/bin/zsh -l\nrm -f \"$0\"\n" + command + "\n"
        guard (try? script.write(to: file, atomically: true, encoding: .utf8)) != nil,
              (try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: file.path)) != nil else { return }
        let terminal = URL(fileURLWithPath: "/System/Applications/Utilities/Terminal.app")
        NSWorkspace.shared.open([file], withApplicationAt: terminal, configuration: NSWorkspace.OpenConfiguration())
    }
}

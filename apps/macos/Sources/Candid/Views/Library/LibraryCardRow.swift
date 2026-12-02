import SwiftUI
import CandidLocalization

/// One card in the library list (mockup library.html C): name and time; duration, who spoke and the transcript
/// state; then what the meeting settled, or the one thing to do about the transcript.
struct LibraryCardRow: View {
    let card: LibraryCard
    let selected: Bool
    /// The speech model being downloaded, if any (shown on cards waiting for one).
    let download: SpeechSettingsModel.Model?
    let store: MediaWorkspaceStore
    var getModel: () -> Void = {}
    let action: () -> Void
    @ViewState private var hovering = false
    @ViewState private var choosing = false

    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 11) {
                LibraryGlyph(kind: card.kind)
                VStack(alignment: .leading, spacing: 0) {
                    HStack(alignment: .firstTextBaseline, spacing: Space.xs) {
                        Text(card.title).typography(.headline).lineLimit(1)
                        Spacer(minLength: Space.xxs)
                        if let at = card.at { Text(at.clockText).typography(.caption, .regular, digits: true).foregroundStyle(.tertiary) }
                    }
                    secondLine.padding(.top, 2)
                    thirdLine.padding(.top, 3)
                }
            }
            .padding(10)
            .background(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous)
                .fill(selected ? Surface.selected.color : hovering ? Surface.hover.color : .clear))
            .contentShape(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous))
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("media-card")
        .popover(isPresented: $choosing, arrowEdge: .trailing) {
            TranscribeChooser(recordingID: card.id, store: store) { choosing = false }
        }
    }

    @ViewBuilder private var secondLine: some View {
        HStack(spacing: 6) {
            if card.isRecording {
                if let seconds = card.durationSeconds { Text(mediaTime(seconds)).typography(.secondary, digits: true) }
                if let people = card.people {
                    Text("·")
                    SpeakerAvatars(speakers: card.speakers ?? [], size: 16)
                    Text(people).lineLimit(1)
                }
            } else if let meta = card.meta {
                Text(meta)
            }
            Spacer(minLength: Space.xxs)
            stateTag
        }
        .typography(.secondary).foregroundStyle(.secondary).lineLimit(1)
    }

    /// Finished states sit at the end of the second line; states that need a hand get the third line.
    @ViewBuilder private var stateTag: some View {
        if let t = card.transcript {
            switch t.state {
            case "done": Label(t.text ?? L("已转写"), systemImage: "text.alignleft").labelStyle(.compact)
            case "waiting" where t.action == "run_now": Label(t.text ?? L("插电后转写"), systemImage: "bolt").labelStyle(.compact)
            default: EmptyView()
            }
        }
    }

    @ViewBuilder private var thirdLine: some View {
        let t = card.transcript
        switch t?.state {
        case "running":
            HStack(spacing: Space.xs) {
                LibraryProgressBar(value: t?.progress ?? 0).frame(width: 110)
                Text(progressText(t)).typography(.secondary, digits: true).foregroundStyle(.secondary)
            }
        case "needs_model":
            if let download {
                HStack(spacing: Space.xs) {
                    LibraryProgressBar(value: download.fraction).frame(width: 110)
                    Text(download.state == "verifying" ? L("正在校验语音模型") : L("下载语音模型 %@%%", Int((download.fraction * 100).rounded())))
                        .typography(.secondary, digits: true).foregroundStyle(.secondary).lineLimit(1)
                }
            } else {
                HStack(spacing: Space.xs) {
                    SmallPrimaryButton(title: L("打开转写")) { choosing = true }
                        .accessibilityIdentifier("media-turn-on-transcription")
                    Text(t?.text ?? L("还没有语音模型")).typography(.secondary).foregroundStyle(.tertiary).lineLimit(1)
                }
            }
        case "waiting":
            HStack(spacing: Space.xs) {
                Text(t?.action == "run_now" ? L("省电模式下等插电再转") : (t?.text ?? "")).typography(.secondary).foregroundStyle(.tertiary).lineLimit(1)
                Spacer(minLength: 0)
                if t?.action == "run_now" { ChipButton(title: L("现在转")) { Task { await store.runNow(card.id) } } }
            }
        case "failed", "idle", "queued":
            HStack(spacing: Space.xs) {
                Text(t?.text ?? "").typography(.secondary).foregroundStyle(.tertiary).lineLimit(1)
                Spacer(minLength: 0)
                if t?.action == "transcribe" { ChipButton(title: t?.state == "failed" ? L("再转一次") : L("转写")) { Task { await store.transcribe(card.id) } } }
            }
        default:
            if card.factsLine != nil || card.gist != nil {
                HStack(spacing: Space.xs) {
                    if let line = card.factsLine { Text(line).typography(.secondary, .medium).foregroundStyle(.primary).layoutPriority(1) }
                    if let gist = card.gist { Text(gist).typography(.secondary).foregroundStyle(.secondary) }
                }
                .lineLimit(1)
            }
        }
    }

    private func progressText(_ t: LibraryCard.Transcript?) -> String {
        let percent = Int(((t?.progress ?? 0) * 100).rounded())
        guard let remaining = t?.remainingSeconds, remaining > 0 else { return L("转写中 %@%%", percent) }
        return L("%@%% · 约 %@ 分钟", percent, max(1, Int((remaining / 60).rounded())))
    }
}

struct LibraryGlyph: View {
    let kind: String
    var body: some View {
        Image(systemName: kind == "recording" ? "waveform" : "photo")
            .typography(.headline, .regular).foregroundStyle(.secondary)
            .frame(width: 34, height: 34)
            .background(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous).fill(Surface.fill.color))
    }
}

/// Overlapping initials, one per speaker; unnamed speakers get a plain person.
struct SpeakerAvatars: View {
    let speakers: [LibraryCard.Speaker]
    var size: CGFloat = 16
    var body: some View {
        HStack(spacing: -4) {
            ForEach(Array(speakers.prefix(4).enumerated()), id: \.offset) { index, speaker in
                SpeakerAvatar(name: speaker.named ? speaker.name : nil, index: index, size: size)
            }
        }
    }
}

struct SpeakerAvatar: View {
    let name: String?
    let index: Int
    var size: CGFloat = 16
    var body: some View {
        Group {
            if let name, let last = name.last { Text(String(last)).typography(.caption, .semibold) }
            else { Image(systemName: "person.fill").imageScale(.small) }
        }
        .foregroundStyle(Palette.speakerInk(index))
        .frame(width: size, height: size)
        .background(Circle().fill(Palette.speaker(index)))
        .overlay(Circle().strokeBorder(Palette.canvas, lineWidth: 1))
    }
}

struct LibraryProgressBar: View {
    let value: Double
    var body: some View {
        Capsule().fill(Surface.selected.color).frame(height: 4)
            .overlay(alignment: .leading) {
                GeometryReader { g in Capsule().fill(Palette.accent).frame(width: g.size.width * max(0, min(1, value))) }
            }
            .accessibilityValue(Text("\(Int((value * 100).rounded()))%"))
    }
}

private struct CompactLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 3) { configuration.icon.imageScale(.small); configuration.title }
            .typography(.caption, .regular).foregroundStyle(.tertiary)
    }
}

extension LabelStyle where Self == CompactLabelStyle {
    static var compact: CompactLabelStyle { CompactLabelStyle() }
}

extension SpeechSettingsModel.Model {
    var fraction: Double {
        guard let total = totalBytes, total > 0 else { return 0 }
        return Double(doneBytes ?? 0) / Double(total)
    }
}

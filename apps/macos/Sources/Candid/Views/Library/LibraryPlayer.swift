import SwiftUI
import CandidLocalization

/// Speakers of a recording in order of how long they talked; the index picks their shade everywhere.
struct RecordingVoices {
    let speakers: [MediaLibraryRecord.Speaker]
    let total: Double
    init(_ item: MediaLibraryRecord) {
        speakers = (item.speakers ?? []).filter { $0.key != "unresolved" && $0.dismissed != true }.sorted { $0.seconds > $1.seconds }
        total = speakers.reduce(0) { $0 + $1.seconds }
    }
    func index(of key: String?) -> Int? { speakers.firstIndex { $0.key == key } }
    static func name(_ s: MediaLibraryRecord.Speaker) -> String {
        let label = s.name ?? s.label ?? s.key
        // Earlier multi-file recordings put 「录音段N · 」 in front of the label.
        return label.components(separatedBy: " · ").last ?? label
    }
}

/// Play, where you are, the waveform shaded by who is talking, one lane per speaker, and a mark for each fact.
struct LibraryPlayer: View {
    let item: MediaLibraryRecord
    @ObservedObject var playback: PlaybackController
    let peaks: [Float]
    let marks: [Double]
    let store: MediaWorkspaceStore
    let seek: (Double) -> Void
    let toggle: () -> Void
    @ViewState private var naming: String?

    private var voices: RecordingVoices { RecordingVoices(item) }
    private var duration: Double {
        max(item.durationSeconds ?? 0, playback.duration, item.segments.last?.endSeconds ?? 0, 1)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.xs) {
            HStack(spacing: 10) {
                LibraryPlayButton(playback: playback, action: toggle)
                (Text(mediaTime(playback.position)).foregroundStyle(.primary).fontWeight(.semibold) + Text(" / " + mediaTime(duration)))
                    .typography(.secondary, digits: true).foregroundStyle(.secondary).fixedSize()
                waveform.frame(height: 36)
                QuietMenu(title: playback.rate == 1 ? "1×" : String(format: "%g×", playback.rate)) {
                    ForEach([Float(1), 1.25, 1.5, 2], id: \.self) { rate in
                        Button(String(format: "%g×", rate)) { playback.setRate(rate) }
                    }
                }
                .help(L("播放速度"))
            }
            if !voices.speakers.isEmpty {
                VStack(spacing: 3) {
                    ForEach(Array(voices.speakers.enumerated()), id: \.element.id) { index, speaker in lane(speaker, index: index) }
                }
            }
            if !marks.isEmpty {
                GeometryReader { g in
                    ForEach(Array(marks.enumerated()), id: \.offset) { _, at in
                        RoundedRectangle(cornerRadius: 1.5).fill(Palette.accent).frame(width: 8, height: 8).rotationEffect(.degrees(45)) // style-exempt: content drawing
                            .position(x: g.size.width * min(1, at / duration), y: 6)
                            .onTapGesture { seek(at) }
                            .help(mediaTime(at))
                    }
                }
                .frame(height: 12).padding(.leading, 64).padding(.trailing, 42)
            }
            if let error = playback.error { Text(error).typography(.caption).foregroundStyle(.secondary) }
        }
        .padding(.horizontal, Space.s).padding(.vertical, 10)
        .overlay(RoundedRectangle(cornerRadius: Radius.large, style: .continuous).strokeBorder(Surface.cardEdge, lineWidth: Surface.hairlineWidth))
        .padding(.bottom, Space.xxs)
    }

    private var waveform: some View {
        let segments = item.segments
        let voices = self.voices
        let position = playback.position
        let duration = self.duration
        return GeometryReader { g in
            Canvas { context, size in
                let count = max(1, Int(size.width / 3))
                let barWidth = max(1, size.width / CGFloat(count) - 1)
                for i in 0..<count {
                    let t = (Double(i) + 0.5) / Double(count) * duration
                    let peak = peaks.isEmpty ? 0.15 : Double(peaks[min(peaks.count - 1, i * peaks.count / count)])
                    let height = max(3, CGFloat(peak) * size.height)
                    let speaker = segments.first { t >= $0.startSeconds && t < $0.endSeconds }?.speaker
                    let color = voices.index(of: speaker).map { Palette.speaker($0) } ?? Color.secondary
                    let rect = CGRect(x: CGFloat(i) * size.width / CGFloat(count), y: (size.height - height) / 2, width: barWidth, height: height)
                    context.fill(Path(roundedRect: rect, cornerRadius: 0.5), with: .color(color.opacity(t <= position ? 1 : 0.38))) // style-exempt: content drawing
                }
                let x = size.width * min(1, position / duration)
                context.fill(Path(CGRect(x: x - 0.75, y: -2, width: 1.5, height: size.height + 4)), with: .color(Palette.recording))
            }
            .contentShape(Rectangle())
            .gesture(SpatialTapGesture().onEnded { value in seek(duration * max(0, min(1, value.location.x / g.size.width))) })
        }
        .accessibilityLabel(L("播放位置"))
        .accessibilityValue(mediaTime(position))
    }

    private func lane(_ speaker: MediaLibraryRecord.Speaker, index: Int) -> some View {
        let turns = item.segments.filter { $0.speaker == speaker.key }
        let duration = self.duration
        return HStack(spacing: Space.xs) {
            Button { naming = speaker.key } label: {
                Text(RecordingVoices.name(speaker)).typography(.caption, .regular).foregroundStyle(.secondary).lineLimit(1)
                    .frame(width: 56, alignment: .leading)
            }
            .buttonStyle(.plain)
            .help(speaker.status == .confirmed || speaker.status == .auto ? L("改成别人") : L("这是谁？"))
            .disabled(store.isDemo)
            .popover(isPresented: Binding(get: { naming == speaker.key }, set: { if !$0 { naming = nil } }), arrowEdge: .leading) {
                SpeakerPicker(speaker: speaker, people: store.speakerPeople) { choice in
                    naming = nil
                    Task { await store.label(item, speaker: speaker.key, as: choice) }
                }
                .task { await store.loadSpeakerPeople() }
            }
            GeometryReader { g in
                ZStack(alignment: .leading) {
                    RoundedRectangle(cornerRadius: 2).fill(Surface.fill.color) // style-exempt: content drawing
                    ForEach(Array(turns.enumerated()), id: \.offset) { _, turn in
                        RoundedRectangle(cornerRadius: 1).fill(Palette.speaker(index)) // style-exempt: content drawing
                            .frame(width: max(1, g.size.width * (turn.endSeconds - turn.startSeconds) / duration))
                            .offset(x: g.size.width * turn.startSeconds / duration)
                    }
                }
            }
            .frame(height: 8)
            Text(voices.total > 0 ? "\(Int((speaker.seconds / voices.total * 100).rounded()))%" : "")
                .typography(.caption, .regular, digits: true).foregroundStyle(.secondary).frame(width: 34, alignment: .trailing)
        }
    }
}

struct LibraryPlayButton: View {
    @ObservedObject var playback: PlaybackController
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Image(systemName: playback.isPlaying ? "pause.fill" : "play.fill")
                .typography(.secondary, .bold).foregroundStyle(Palette.onAccent)
                .frame(width: 32, height: 32)
                .background(Circle().fill(Palette.accent))
                .contentTransition(.symbolEffect(.replace))
        }
        .buttonStyle(.plain)
        .disabled(playback.loading)
        .accessibilityLabel(playback.isPlaying ? L("暂停") : L("播放"))
        .accessibilityIdentifier("media-play")
    }
}

/// The transcript by speaker: time (click to listen), who, what. The line being played is highlighted.
struct TranscriptList: View {
    let item: MediaLibraryRecord
    @ObservedObject var playback: PlaybackController
    let play: (Double) -> Void

    var body: some View {
        let voices = RecordingVoices(item)
        if !item.segments.isEmpty {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: Space.xs) {
                    Text(L("转写")).typography(.caption, .semibold).foregroundStyle(.secondary)
                    if voices.speakers.count > 1 { Text(L("· %@ 人", voices.speakers.count)).typography(.caption, .regular).foregroundStyle(.tertiary) }
                    Spacer()
                }
                .padding(.horizontal, 10).padding(.vertical, 6)
                ForEach(Array(item.segments.enumerated()), id: \.offset) { _, segment in
                    row(segment, index: voices.index(of: segment.speaker))
                }
            }
            .accessibilityIdentifier("media-transcript")
        }
    }

    private func row(_ segment: MediaLibraryRecord.Segment, index: Int?) -> some View {
        let current = playback.isPlaying && playback.position >= segment.startSeconds && playback.position < max(segment.endSeconds, segment.startSeconds + 1)
        return HStack(alignment: .firstTextBaseline, spacing: 10) {
            Button(mediaTime(segment.startSeconds)) { play(segment.startSeconds) }
                .buttonStyle(.plain).typography(.secondary, digits: true).foregroundStyle(.secondary)
                .frame(width: 44, alignment: .leading)
                .accessibilityLabel(L("从 %@ 听", mediaTime(segment.startSeconds)))
            HStack(alignment: .top, spacing: 6) {
                if let index {
                    RoundedRectangle(cornerRadius: 2).fill(Palette.speaker(index)).frame(width: 3, height: 14).padding(.top, 2) // style-exempt: content drawing
                }
                Text(segment.shownSpeaker.map { $0.components(separatedBy: " · ").last ?? $0 } ?? "").typography(.secondary, .semibold).foregroundStyle(.secondary).lineLimit(1)
            }
            .frame(width: 64, alignment: .leading)
            Text(verbatim: segment.text).typography(.body).lineSpacing(3).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 10).padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous).fill(current ? Surface.fill.color : .clear))
        .animation(.easeOut(duration: 0.2), value: current)
    }
}

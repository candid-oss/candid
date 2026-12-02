import SwiftUI
import CandidLocalization

/// One library entry (mockup library.html C 「先看结论」). A recording: name and time, then what the meeting settled,
/// who got what and what is still open (each line jumps to where it was said), then the player and the transcript
/// by speaker. A file: name and the image. Rename and delete live in the title row and its 「⋯」 menu.
struct MediaRecordView: View {
    let item: MediaLibraryRecord
    let store: MediaWorkspaceStore
    let requestDelete: () -> Void
    var showInTimeline: ((Date) -> Void)? = nil
    var backToReview: (() -> Void)? = nil
    /// The home timeline detail already shows title and time.
    var showsHeader = true
    var editRequest: UUID? = nil
    var speech: SpeechSettingsModel? = nil
    @ViewState private var previewDirectory = FileManager.default.temporaryDirectory
        .appendingPathComponent("candid-preview-" + UUID().uuidString, isDirectory: true)
    @ViewState private var imageURL: URL?
    @ViewState private var previewError: String?
    @ViewState private var peaks: [Float] = []
    @ViewState private var renaming = false
    @ViewState private var newTitle = ""
    @ViewState private var choosingModel = false
    @FocusState private var titleFocused: Bool
    @StateObject private var playback = PlaybackController()

    private var card: LibraryCard? { item.card ?? store.card(item.id) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if showsHeader { header.padding(.horizontal, Space.l).padding(.top, 18).padding(.bottom, Space.s) }
                if item.kind == .audio {
                    if let facts = card?.facts, !facts.isEmpty {
                        FactsColumns(facts: facts) { play(at: $0) }.padding(.horizontal, Space.l).padding(.bottom, 10)
                    }
                    transcriptState.padding(.horizontal, Space.l)
                    LibraryPlayer(item: item, playback: playback, peaks: peaks, marks: factTimes, store: store) { play(at: $0) } toggle: { play() }
                        .padding(.horizontal, Space.l)
                    if let previewError { Text(previewError).typography(.secondary).foregroundStyle(.secondary).padding(.horizontal, Space.l).padding(.top, Space.xxs) }
                    TranscriptList(item: item, playback: playback) { play(at: $0) }
                        .padding(.horizontal, 14).padding(.top, Space.xxs).padding(.bottom, Space.l)
                } else {
                    Group {
                        if let imageURL { MediaImagePreview(url: imageURL) }
                        else if let previewError { Label(previewError, systemImage: "exclamationmark.triangle").foregroundStyle(.secondary) }
                        else { ProgressView().accessibilityLabel(L("正在加载图片")).frame(maxWidth: .infinity, minHeight: 160) }
                    }
                    .padding(.horizontal, Space.l).padding(.bottom, Space.l)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .onChange(of: editRequest, initial: true) { _, request in if request != nil { startRename() } }
        .task(id: item.contentRevision) {
            if item.kind == .audio, item.recordingParts != nil || item.durationSeconds != nil, !store.isDemo {
                do {
                    let url = try await store.preview(item, directory: previewDirectory)
                    peaks = try await Task.detached(priority: .utility) { try RecordingWaveform.peaks(url, buckets: 400) }.value
                } catch { if !Task.isCancelled { previewError = L("这段录音暂时打不开。") } }
                return
            }
            guard item.kind == .image else { return }
            do { imageURL = try await store.preview(item, directory: previewDirectory) }
            catch { if !Task.isCancelled { previewError = L("这张图片暂时打不开。") } }
        }
        .onDisappear {
            playback.stop()
            try? FileManager.default.removeItem(at: previewDirectory)
        }
    }

    private var factTimes: [Double] {
        guard let f = card?.facts else { return [] }
        return (f.decided + f.todos + f.open).compactMap(\.atSeconds)
    }

    // MARK: Header

    private var header: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: Space.xs) {
                if renaming {
                    TextField(L("名字"), text: $newTitle)
                        .textFieldStyle(.plain).typography(.title).focused($titleFocused)
                        .onSubmit(finishRename).onExitCommand { renaming = false }
                        .accessibilityIdentifier("media-rename-field")
                } else {
                    Text(item.displayTitle).typography(.title).lineLimit(1).textSelection(.enabled)
                        .accessibilityIdentifier("media-record-title")
                    Button(action: startRename) { Image(systemName: "pencil").typography(.secondary).foregroundStyle(.tertiary) }
                        .buttonStyle(.plain).help(L("改名")).accessibilityLabel(L("改名"))
                        .disabled(store.isDemo)
                }
                Spacer(minLength: Space.xs)
                if let showInTimeline {
                    SecondaryButton(title: L("在时间线中查看")) { playback.stop(); showInTimeline(item.displayedDate) }
                }
                ChromeMenu(systemImage: "ellipsis", help: L("更多")) {
                    Button(L("改名"), action: startRename).disabled(store.isDemo)
                    Button(L("在访达中显示")) { Task { await MediaOriginalActions.open(item, store: store, reveal: true) } }.disabled(store.isDemo)
                    if item.kind == .audio {
                        Button(L("拷贝全部转写")) { Task { await MediaOriginalActions.copyText(item, store: store) } }.disabled(item.segments.isEmpty)
                        if card?.transcript?.state == "done" || card?.transcript?.state == "failed" {
                            Button(L("重新转写")) { Task { await store.transcribe(item.id) } }.disabled(store.isDemo || store.busy)
                        }
                    }
                    Divider() // style-exempt: native menu separator
                    Button(L("删除…"), role: .destructive) { playback.stop(); requestDelete() }.disabled(store.isDemo || store.busy)
                }
                .accessibilityIdentifier("media-more")
            }
            Text(metaLine).typography(.secondary, digits: true).foregroundStyle(.secondary)
        }
    }

    /// 「今天 13:08–13:55 · 47 分 12 秒」.
    private var metaLine: String {
        let start = item.displayedDate
        let calendar = Calendar.current
        let day = calendar.isDateInToday(start) ? L("今天") : calendar.isDateInYesterday(start) ? L("昨天")
            : start.formatted(.dateTime.month(.defaultDigits).day())
        guard item.kind == .audio, let seconds = item.durationSeconds, seconds > 0 else {
            return [day + " " + start.clockText, card?.meta].compactMap { $0 }.joined(separator: " · ")
        }
        let end = start.addingTimeInterval(seconds)
        let whole = Int(seconds.rounded())
        let length = whole >= 3600 ? L("%@ 小时 %@ 分", whole / 3600, whole / 60 % 60)
            : whole >= 60 ? L("%@ 分 %@ 秒", whole / 60, whole % 60) : L("%@ 秒", whole)
        return "\(day) \(start.clockText)–\(end.clockText) · \(length)"
    }

    private func startRename() {
        guard !store.isDemo else { return }
        newTitle = item.displayTitle; renaming = true; titleFocused = true
    }
    private func finishRename() {
        renaming = false
        let title = newTitle
        Task { await store.rename(item, to: title) }
    }

    // MARK: Transcript state

    /// The transcript is not there yet: say why in one line and offer the one thing that helps.
    @ViewBuilder private var transcriptState: some View {
        if let t = card?.transcript, t.state != "done", t.state != "none" {
            HStack(spacing: Space.s) {
                Image(systemName: t.state == "running" ? "waveform" : t.state == "failed" ? "exclamationmark.circle" : "text.badge.plus")
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 4) {
                    Text(stateTitle(t)).typography(.headline)
                    if t.state == "running" { LibraryProgressBar(value: t.progress ?? 0).frame(maxWidth: 240) }
                }
                Spacer()
                switch t.action {
                case "get_model":
                    PrimaryButton(title: L("打开转写")) { choosingModel = true }
                        .popover(isPresented: $choosingModel, arrowEdge: .bottom) {
                            TranscribeChooser(recordingID: item.id, store: store) { choosingModel = false }
                        }
                case "run_now": SecondaryButton(title: L("现在转")) { Task { await store.runNow(item.id) } }
                case "transcribe": SecondaryButton(title: t.state == "failed" ? L("再转一次") : L("转写")) { Task { await store.transcribe(item.id) } }
                default: EmptyView()
                }
            }
            .padding(.horizontal, Space.s).padding(.vertical, 10)
            .background(RoundedRectangle(cornerRadius: Radius.large, style: .continuous).fill(Surface.fill.color))
            .padding(.bottom, 10)
        }
    }

    private func stateTitle(_ t: LibraryCard.Transcript) -> String {
        switch t.state {
        case "needs_model": L("转写没开：还没有语音模型")
        case "running":
            if let p = t.progress {
                if let r = t.remainingSeconds, r > 0 { L("转写中 %@%% · 约 %@ 分钟", Int((p * 100).rounded()), max(1, Int((r / 60).rounded()))) }
                else { L("转写中 %@%%", Int((p * 100).rounded())) }
            } else { L("转写中") }
        default: t.text ?? ""
        }
    }

    private func play(at time: Double? = nil) {
        Task {
            await playback.toggleFile(id: item.id.uuidString + (item.contentRevision ?? ""), startAt: time) {
                try await store.preview(item, directory: previewDirectory)
            }
        }
    }
}

/// 定下的 / 交给谁 / 还没定: only the columns that have something. Each line starts with the moment it was said.
private struct FactsColumns: View {
    let facts: LibraryCard.Facts
    let jump: (Double) -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            if !facts.decided.isEmpty { column(L("定下的"), symbol: "checkmark", facts.decided) }
            if !facts.todos.isEmpty { column(L("交给谁"), symbol: "person.2", facts.todos) }
            if !facts.open.isEmpty { column(L("还没定"), symbol: "clock", facts.open) }
        }
        .accessibilityIdentifier("media-facts")
    }

    private func column(_ title: String, symbol: String, _ list: [LibraryCard.Fact]) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Label(title, systemImage: symbol).labelStyle(.compactHeader).padding(.bottom, 5)
            ForEach(list, id: \.self) { fact in
                HStack(alignment: .firstTextBaseline, spacing: 7) {
                    if let at = fact.atSeconds {
                        Button { jump(at) } label: {
                            Text(mediaTime(at)).typography(.caption, .regular, digits: true).foregroundStyle(.secondary)
                                .padding(.horizontal, 5).background(RoundedRectangle(cornerRadius: Radius.small / 2).fill(Surface.fill.color))
                        }
                        .buttonStyle(.plain).help(L("从这里听"))
                    }
                    (fact.yours == true ? Text(L("你")).bold() + Text(L("：")) + Text(fact.text) : Text(fact.text))
                        .typography(.secondary).strikethrough(fact.done == true).fixedSize(horizontal: false, vertical: true)
                }
                .padding(.vertical, 3)
            }
        }
        .padding(.horizontal, 11).padding(.vertical, 9)
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .overlay(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous).strokeBorder(Surface.cardEdge, lineWidth: Surface.hairlineWidth))
    }
}

private struct CompactHeaderLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 5) { configuration.icon.imageScale(.small); configuration.title }
            .typography(.caption, .semibold).foregroundStyle(.secondary)
    }
}

private extension LabelStyle where Self == CompactHeaderLabelStyle {
    static var compactHeader: CompactHeaderLabelStyle { CompactHeaderLabelStyle() }
}

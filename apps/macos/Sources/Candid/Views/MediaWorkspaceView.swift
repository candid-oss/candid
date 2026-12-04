import SwiftUI
import CandidLocalization
import UniformTypeIdentifiers
import ImageIO

/// The library (mockup library.html, version C 「先看结论」): recordings and files as cards on the left, the chosen
/// one on the right. Every word on a card comes from the core (`LibraryCard`, docs/specs/query.md#library).
struct MediaWorkspaceView: View {
    @Bindable var store: MediaWorkspaceStore
    /// Jumps to the record's moment on the home timeline.
    var showInTimeline: ((Date) -> Void)? = nil
    var backToReview: (() -> Void)? = nil
    @ViewState private var importing = false
    @ViewState private var confirmDiscard = false
    @ViewState private var deleting: MediaLibraryRecord?
    @ViewState private var renameRequest: UUID?
    @ViewState private var dropTargeted = false
    @ViewState private var speech = SpeechSettingsModel()
    @ViewState private var loadingLibrary = true
    private struct LoadKey: Equatable {
        let query: String
        let socket: String?
    }

    var body: some View {
        VStack(spacing: 0) {
            if emptyLibrary {
                if backToReview != nil { toolbar }
            } else {
                toolbar
            }
            HairlineDivider()
            notices
            if emptyLibrary {
                emptyContent
            } else {
                HStack(spacing: 0) {
                    list.frame(width: 380)
                    Rectangle().fill(Surface.hairline).frame(width: Surface.hairlineWidth)
                    detail.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        }
        .overlay {
            if dropTargeted {
                RoundedRectangle(cornerRadius: Radius.large, style: .continuous)
                    .strokeBorder(Palette.accent, style: StrokeStyle(lineWidth: 2, dash: [8, 6]))
                    .background(Palette.accent.opacity(0.04), in: RoundedRectangle(cornerRadius: Radius.large, style: .continuous))
                    .overlay { Label(L("放开导入"), systemImage: "square.and.arrow.down").typography(.section) }
                    .padding(Space.m).transition(.opacity).allowsHitTesting(false)
            }
        }
        // The main window's tab bar floats over the top 52 points.
        .padding(.top, 52)
        .animation(Motion.snappy, value: dropTargeted)
        .accessibilityIdentifier("media-workspace")
        .task(id: LoadKey(query: store.query, socket: TimelineService.shared.channel?.socketPath)) {
            if !store.query.isEmpty {
                do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
            }
            await store.refresh()
            if !Task.isCancelled { loadingLibrary = false }
        }
        // Job progress and speech downloads arrive as change-feed events, not from a timer.
        .refresh(on: TimelineService.shared.jobsVersion) { if store.hasActiveJobs || waitingForModel { await store.refresh() } }
        .task(id: TimelineService.shared.speechVersion) { if !store.isDemo { await speech.refresh(); if waitingForModel { await store.refresh() } } }
        .task(id: store.selectedDetailKey) { await store.loadDetails() }
        // The detail side is never an empty panel while there is something to show.
        .task(id: store.cards.first?.id) {
            if store.selectedID == nil, store.draft == nil, let newest = store.cards.first { store.selectedID = newest.id }
        }
        // QA only: select the newest card of a kind for a detail screenshot — `media audio` / `media image`, a recording
        // with conclusions (`media facts`) or one whose transcript is not there yet (`media pending`).
        .onReceive(NotificationCenter.default.publisher(for: QASnapshot.command)) { note in
            guard QASnapshot.isActive, let line = note.object as? String else { return }
            let pick: ((LibraryCard) -> Bool)? = switch line {
            case "media audio": { $0.isRecording }
            case "media image": { !$0.isRecording }
            case "media facts": { $0.factsLine != nil }
            case "media pending": { $0.isRecording && $0.transcript?.state != "done" }
            default: nil
            }
            if let pick, let newest = store.cards.first(where: pick) { store.selectedID = newest.id }
        }
        .mediaFileImporter(isPresented: $importing, store: store)
        .dropDestination(for: URL.self) { urls, _ in
            guard store.canCapture, urls.count == 1, let file = urls.first, file.isFileURL else { return false }
            Task { await store.importFile(file) }
            return true
        } isTargeted: { dropTargeted = $0 && store.canCapture }
        .confirmCapsule(L("丢弃这张截图？"), isPresented: $confirmDiscard, confirmTitle: L("丢弃")) { store.discardDraft() }
        .confirmCapsule(L("删除「%@」？", deleting?.displayTitle ?? L("这条资料")), isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
                        message: L("录音或文件、转写和从里面整理出的结论都会删除。")) {
            if let deleting { Task { await store.delete(deleting) } }
            deleting = nil
        }
    }

    private var waitingForModel: Bool { store.cards.contains { $0.transcript?.state == "needs_model" } }
    private var emptyLibrary: Bool { store.cards.isEmpty && store.draft == nil && store.query.isEmpty }

    private var toolbar: some View {
        HStack(spacing: Space.s) {
            if let backToReview { ChromeButton(systemImage: "chevron.left", help: L("返回"), action: backToReview) }
            Spacer()
            if !emptyLibrary {
                SearchField(prompt: L("搜名字、摘要或转写"), text: $store.query)
                    .frame(width: 230)
                    .accessibilityIdentifier("media-search")
                    .onChange(of: store.query) { _, value in if value.count > 256 { store.query = String(value.prefix(256)) } }
                ChipButton(title: L("导入"), systemImage: "square.and.arrow.down") { importing = true }
                    .disabled(!store.canCapture)
                    .keyboardShortcut("o", modifiers: .command)
                    .help(L("导入录音或图片（⌘O），也可以直接拖进来"))
                    .accessibilityIdentifier("media-import")
            }
        }
        .padding(.horizontal, Space.page).frame(height: 48)
    }

    private var emptyContent: some View {
        VStack(spacing: Space.s) {
            if TimelineService.shared.coreFailure == nil {
                if loadingLibrary && !store.isDemo {
                    ProgressView().controlSize(.small).accessibilityLabel(L("正在读取资料"))
                } else if store.connectionError == nil {
                    Text(L("录音、框选截图和导入的文件会出现在这里。"))
                        .typography(.body).foregroundStyle(.secondary)
                    PrimaryButton(title: L("导入文件")) { importing = true }
                        .disabled(!store.canCapture)
                        .keyboardShortcut("o", modifiers: .command)
                        .accessibilityIdentifier("media-import")
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    /// Only what needs the user: an error, or recordings that keep failing to reach the library.
    @ViewBuilder private var notices: some View {
        if TimelineService.shared.coreFailure != nil && !store.isDemo {
            CoreInterruptionView().padding(.horizontal, Space.page).padding(.vertical, Space.s)
        } else if let error = store.error {
            notice(error, symbol: "exclamationmark.triangle", action: (L("知道了"), { store.error = nil }))
        } else if store.connectionError != nil && !store.isDemo {
            FunctionProblemView(title: L("暂时读不到资料"), available: L("仍可录音，录音会先留在本机。"),
                                actionTitle: L("重试")) { Task { await store.refresh() } }
                .padding(.horizontal, Space.page).padding(.vertical, Space.s)
        } else if store.recordingWarning != nil, store.pendingRecordingCount > 0 {
            notice(L("有 %@ 段录音还没存进资料库，会自动再试。", store.pendingRecordingCount), symbol: "externaldrive",
                   action: (store.recordingSyncing ? L("正在存") : L("现在再试"), { Task { await store.syncRecordings(); await store.refresh() } }))
        }
    }

    private func notice(_ text: String, symbol: String, action: (String, () -> Void)) -> some View {
        HStack(spacing: Space.xs) {
            Image(systemName: symbol).foregroundStyle(Palette.warning)
            Text(text).typography(.secondary).lineLimit(2)
            Spacer()
            QuietButton(title: action.0, emphasized: true, action: action.1)
        }
        .padding(.horizontal, Space.page).padding(.vertical, Space.xxs)
        .background(Palette.warning.opacity(0.08))
    }

    // MARK: List

    private var groups: [(title: String, items: [LibraryCard])] {
        let calendar = Calendar.current
        let grouped = Dictionary(grouping: store.cards) { calendar.startOfDay(for: $0.at ?? .distantPast) }
        return grouped.keys.sorted(by: >).map { day in
            let title = calendar.isDateInToday(day) ? L("今天") : calendar.isDateInYesterday(day) ? L("昨天")
                : day.formatted(.dateTime.month(.defaultDigits).day().weekday(.abbreviated))
            return (title, grouped[day]!.sorted { ($0.at ?? .distantPast) > ($1.at ?? .distantPast) })
        }
    }

    @ViewBuilder private var list: some View {
        if store.cards.isEmpty && store.draft == nil {
            VStack(spacing: Space.xs) {
                Image(systemName: store.query.isEmpty ? "tray" : "magnifyingglass").typography(.title, .light).foregroundStyle(.tertiary)
                Text(store.query.isEmpty ? L("录音、截图和导入的文件会出现在这里") : L("没有匹配「%@」的资料", store.query))
                    .typography(.body).foregroundStyle(.secondary).multilineTextAlignment(.center)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity).padding(Space.m)
        } else {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if let draft = store.draft {
                        sectionTitle(L("待保存"))
                        DraftRow(draft: draft, selected: store.selectedID == nil) { store.selectedID = nil }
                    }
                    ForEach(groups, id: \.title) { group in
                        sectionTitle(group.title)
                        ForEach(group.items) { card in
                            LibraryCardRow(card: card, selected: store.selectedID == card.id && store.draft == nil,
                                           download: downloadState, store: store,
                                           getModel: { store.selectedID = card.id }) { store.selectedID = card.id }
                                .contextMenu {
                                    if let record = store.records.first(where: { $0.id == card.id }) {
                                        MediaContextActions(item: record, store: store, edit: {
                                            store.selectedID = card.id; renameRequest = UUID()
                                        }, remove: { deleting = record })
                                    }
                                }
                        }
                    }
                }
                .padding(.horizontal, 10).padding(.vertical, Space.xxs)
            }
            .scrollIndicators(.never)
            .accessibilityIdentifier("media-timeline")
        }
    }

    /// The chosen speech model's download, shown on cards that wait for it.
    private var downloadState: SpeechSettingsModel.Model? {
        guard let status = speech.status else { return nil }
        return status.models.first { $0.selected && ($0.state == "downloading" || $0.state == "verifying") }
            ?? status.models.first { $0.state == "downloading" || $0.state == "verifying" }
    }

    private func sectionTitle(_ title: String) -> some View {
        Text(title).typography(.caption, .semibold).foregroundStyle(.secondary)
            .padding(.horizontal, 6).padding(.top, Space.s).padding(.bottom, 5)
    }

    @ViewBuilder private var detail: some View {
        if let draft = store.draft, let url = store.draftFile, store.selectedID == nil || store.cards.isEmpty {
            MediaDraftView(draft: draft, url: url, busy: store.busy, save: {
                Task { await store.saveDraft() }
            }, discard: { confirmDiscard = true })
            .id(draft.id)
        } else if let item = store.selected {
            MediaRecordView(item: item, store: store, requestDelete: { deleting = item }, showInTimeline: showInTimeline,
                            editRequest: renameRequest, speech: speech)
                .id(item.id)
                .transition(.opacity)
        } else {
            if !store.cards.isEmpty {
                Text(L("选一条资料")).typography(.body).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }
}

/// A screenshot waiting for 保存 (框选截图 asks before it keeps anything).
private struct DraftRow: View {
    let draft: MediaDraft
    let selected: Bool
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            HStack(spacing: 11) {
                LibraryGlyph(kind: draft.kind == "audio" ? "recording" : "image")
                VStack(alignment: .leading, spacing: 2) {
                    Text(draft.kind == "audio" ? L("录音") : L("截图")).typography(.headline).lineLimit(1)
                    Text(L("确认后才会保存")).typography(.secondary).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
            }
            .padding(10)
            .background(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous).fill(selected ? Surface.selected.color : .clear))
            .contentShape(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous))
        }
        .buttonStyle(.plain)
    }
}

private struct MediaDraftView: View {
    let draft: MediaDraft
    let url: URL
    let busy: Bool
    let save: () -> Void
    let discard: () -> Void
    @StateObject private var playback = PlaybackController()

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Space.m) {
                Text(draft.kind == "audio" ? L("保存这段录音？") : L("保存这张截图？")).typography(.title)
                if draft.kind == "audio" {
                    LibraryPlayButton(playback: playback) { Task { await playback.toggleFile(id: draft.id.uuidString) { url } } }
                } else {
                    MediaImagePreview(url: url)
                }
                HStack(spacing: Space.xs) {
                    PrimaryButton(title: L("保存")) { playback.stop(); save() }
                        .accessibilityIdentifier("media-save-draft")
                    QuietButton(title: L("丢弃…"), role: .destructive, action: discard)
                }.disabled(busy)
            }.frame(maxWidth: .infinity, alignment: .leading).padding(Space.l)
        }.onDisappear { playback.stop() }
    }
}

struct MediaImagePreview: View {
    let url: URL
    /// Decoded once per file, off the main thread; redraws reuse it.
    @ViewState private var image: CGImage?
    @ViewState private var failed = false

    var body: some View {
        Group {
            if let image {
                Image(decorative: image, scale: 1).resizable().scaledToFit()
                    .frame(maxWidth: .infinity, maxHeight: 520)
                    .clipShape(RoundedRectangle(cornerRadius: Radius.large, style: .continuous))
                    .accessibilityLabel(L("已保存的图片"))
            } else if failed {
                Label(L("无法预览此图片"), systemImage: "photo.badge.exclamationmark")
            } else {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity, minHeight: 120)
            }
        }
        .task(id: url) {
            image = nil; failed = false
            let url = self.url
            let decoded = await Task.detached(priority: .userInitiated) { () -> CGImage? in
                guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
                return CGImageSourceCreateThumbnailAtIndex(source, 0, [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceCreateThumbnailWithTransform: true,
                    kCGImageSourceThumbnailMaxPixelSize: 1800
                ] as CFDictionary)
            }.value
            guard !Task.isCancelled else { return }
            image = decoded; failed = decoded == nil
        }
    }
}

func mediaTime(_ seconds: Double) -> String {
    let whole = max(0, Int(seconds.rounded(.down)))
    return whole >= 3600 ? String(format: "%d:%02d:%02d", whole / 3600, whole / 60 % 60, whole % 60) : String(format: "%d:%02d", whole / 60, whole % 60)
}

extension View {
    func mediaFileImporter(isPresented: Binding<Bool>, store: MediaWorkspaceStore) -> some View {
        fileImporter(isPresented: isPresented, allowedContentTypes: [.audio, .png, .jpeg, .webP]) { result in
            switch result {
            case .success(let url): Task { await store.importFile(url) }
            case .failure(let error): store.error = error.localizedDescription
            }
        }
    }
}

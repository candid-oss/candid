import SwiftUI
import CandidLocalization

/// 「打开转写」 (mockup library.html, flow cells): pick one of the built-in speech models, download it, and this
/// recording is transcribed as soon as it is ready. The model list and sizes come from `POST /local/speech`; later
/// changes happen only in Settings → AI → 语音.
struct TranscribeChooser: View {
    let recordingID: UUID
    let store: MediaWorkspaceStore
    let close: () -> Void
    @ViewState private var speech = SpeechSettingsModel()
    @ViewState private var chosen: String?
    @ViewState private var working = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(L("选一个语音模型")).typography(.headline)
            if let status = speech.status {
                if status.supported {
                    ForEach(status.models) { model in option(model) }
                    Label(L("在这台 Mac 上运行，录音不上传"), systemImage: "lock").typography(.caption).foregroundStyle(.secondary)
                } else {
                    Text(L("内置语音模型需要 Apple 芯片的 Mac。可以在设置 → AI 里接一个外部转写服务。"))
                        .typography(.secondary).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            } else {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity, minHeight: 80)
            }
            if let error = speech.error { InlineMessage(kind: .error, text: error) }
            HStack(spacing: Space.xs) {
                Button(L("也可以在设置 → AI 用外部服务")) {
                    close(); NotificationCenter.default.post(name: AIFunctionSettingsView.open, object: nil)
                }
                .buttonStyle(.plain).typography(.caption).foregroundStyle(.secondary)
                Spacer()
                QuietButton(title: L("取消"), action: close)
                PrimaryButton(title: chosenModel?.state == "ready" ? L("转写") : L("下载并转写"), isDefault: true) { start() }
                    .disabled(chosenModel == nil || working || speech.status?.supported != true)
                    .accessibilityIdentifier("media-download-and-transcribe")
            }
        }
        .padding(14).frame(width: 340)
        .task { await speech.refresh(); chosen = chosen ?? speech.status.flatMap(defaultChoice) }
    }

    private var chosenModel: SpeechSettingsModel.Model? { speech.status?.models.first { $0.id == chosen } }

    /// A model already on disk first, then the one settings would use.
    private func defaultChoice(_ status: SpeechSettingsModel.Status) -> String? {
        status.models.first { $0.state == "ready" }?.id ?? status.models.first { $0.id == status.settings.model }?.id ?? status.models.first?.id
    }

    private func option(_ model: SpeechSettingsModel.Model) -> some View {
        let on = chosen == model.id
        return Button { chosen = model.id } label: {
            HStack(spacing: 10) {
                Circle().strokeBorder(on ? Palette.accent : Color.secondary.opacity(0.5), lineWidth: on ? 4 : 1).frame(width: 14, height: 14)
                VStack(alignment: .leading, spacing: 1) {
                    Text(model.name).typography(.headline)
                    Text(SpeechSettingsModel.detail(model.id)).typography(.caption, .regular).foregroundStyle(.secondary).lineLimit(2)
                }
                Spacer(minLength: Space.xs)
                Text(model.state == "ready" ? L("已下载") : L("约 %@", SpeechSettingsModel.size(model.downloadBytes)))
                    .typography(.caption, .regular, digits: true).foregroundStyle(.secondary)
            }
            .padding(.horizontal, 10).padding(.vertical, 9)
            .overlay(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous)
                .strokeBorder(on ? Palette.accent : Surface.hairline, lineWidth: on ? 1.5 : Surface.hairlineWidth))
            .contentShape(RoundedRectangle(cornerRadius: Radius.medium, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    private func start() {
        guard let model = chosenModel else { return }
        working = true
        Task {
            await speech.choose(model.id)
            if model.state != "ready" { await speech.download(model.id) }
            // The job waits for the model and runs by itself once the download is verified.
            await store.transcribe(recordingID)
            working = false
            if speech.error == nil { close() }
        }
    }
}

import AppKit
import CandidClient
import CandidLocalization
import SwiftUI

struct ContextCollaborationView: View {
    let channel: ContextChannel
    var allowsInstallation = true
    var revision = 0
    let dismiss: () -> Void

    @AppStorage("context.collaboration.installDirectory") private var directory = ""
    @ViewState private var profile = ContextLoad<ContextCollaborationProfile?>()
    @ViewState private var installed: ContextProfileInstallation.Read?
    @ViewState private var retry = 0
    @ViewState private var busy = false
    @ViewState private var problem: String?
    @ViewState private var removing: RemovalConfirmation?

    private struct RemovalConfirmation {
        let target: URL
        let data: Data
    }

    private var target: URL? {
        guard allowsInstallation, !directory.isEmpty else { return nil }
        return URL(fileURLWithPath: directory, isDirectory: true).appendingPathComponent(ContextProfileInstallation.filename)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Space.l) {
                HStack(alignment: .firstTextBaseline) {
                    Text(L("和我协作")).typography(.title).accessibilityAddTraits(.isHeader)
                    Spacer()
                    QuietButton(title: L("返回"), action: dismiss)
                }
                switch profile.phase {
                case .loading: ProgressView().controlSize(.small).accessibilityLabel(L("正在读取协作说明"))
                case .failed, .loaded(nil):
                    ContextFeedback(text: L("加载协作说明失败"), actionTitle: L("重试")) { retry += 1 }
                case .loaded(let current?):
                    publication(current)
                }
                if allowsInstallation { installation }
                if busy { ProgressView().controlSize(.small).accessibilityLabel(L("正在保存")) }
                if let problem { InlineMessage(kind: .error, text: problem) }
            }
            .padding(.horizontal, Space.page).padding(.bottom, Space.xl)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .task(id: retry) { await reload() }
        .task(id: target) { if let target { await readFile(at: target) } }
        .onChange(of: revision) {
            // Changes can arrive frequently during recording. Coalesce reads without keeping an old profile on failure.
            Task { await profile.refresh { await fetchProfile() } }
        }
    }

    private func publication(_ current: ContextCollaborationProfile) -> some View {
        VStack(alignment: .leading, spacing: Space.m) {
            Text(L("协作说明只收录你改写过、并设为允许外部 AI 读取的协作相关认识。没有符合条件的认识时会提供通用说明。"))
                .typography(.secondary).foregroundStyle(.secondary)
            if let preview = current.preview, current.previewKey != nil, !preview.isEmpty {
                InlinePanel {
                    VStack(alignment: .leading, spacing: Space.s) {
                        SectionHeader(title: L("预览协作说明"))
                        Text(preview).typography(.body).textSelection(.enabled)
                        PrimaryButton(title: L("发布协作说明")) { publish(current) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            if !current.text.isEmpty {
                VStack(alignment: .leading, spacing: Space.xs) {
                    Text(L("当前版本 %@", current.version)).typography(.headline, digits: true)
                    Text(current.text).typography(.body).textSelection(.enabled)
                }
            } else if current.version == 0 {
                ContextFeedback(text: L("还没有发布协作说明"))
            } else {
                ContextFeedback(text: L("读者范围或内容已变更，旧版已撤下。请查看新预览再发布。"))
            }
        }
        .disabled(busy)
    }

    private var installation: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            SectionHeader(title: L("安装到其他工具"))
            Text(L("能读取所选目录的人或工具也能读取这份文件。更改 Candid 的读者范围后，请回这里更新或移除副本。"))
                .typography(.secondary).foregroundStyle(.secondary)
            HStack(alignment: .firstTextBaseline) {
                QuietButton(title: target == nil ? L("选择安装目录") : L("更换安装目录"), emphasized: true, action: select)
                if let target { Text(target.path).typography(.secondary).foregroundStyle(.secondary).textSelection(.enabled) }
            }
            if let target {
                let current = profile.value ?? nil
                switch installed {
                case .missing:
                    if let current, !current.text.isEmpty {
                        ContextFeedback(text: L("此目录尚未安装协作说明。"))
                        PrimaryButton(title: L("安装")) { apply(.install(current), to: target) }
                    } else {
                        ContextFeedback(text: L("发布后可以安装。"))
                    }
                case .managed(let version, let text, let data):
                    installedVersion(version, text: text, data: data, current: current, at: target)
                case .conflict:
                    ContextFeedback(text: L("同名文件已有手动修改。请选择其他目录安装。"))
                case nil:
                    if !busy, problem != nil {
                        QuietButton(title: L("重新读取")) { apply(.read, to: target) }
                    }
                }
            }
        }
        .disabled(busy)
    }

    private func installedVersion(_ version: Int, text: String, data: Data,
                                  current: ContextCollaborationProfile?, at target: URL) -> some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Text(L("已安装版本 %@", version)).typography(.headline, digits: true)
            if let current, current.text.isEmpty {
                ContextFeedback(text: L("这个副本仍然存在。可以先移除，或发布新版后再更新。"))
            }
            HStack(spacing: Space.xs) {
                if let current, !current.text.isEmpty, current.version != version || current.text != text {
                    PrimaryButton(title: L("更新")) { apply(.update(current, matching: data), to: target) }
                }
                if removing?.target == target, removing?.data == data {
                    QuietButton(title: L("取消")) { removing = nil }
                    QuietButton(title: L("移到废纸篓"), role: .destructive) { confirmRemoval(at: target, matching: data) }
                } else {
                    QuietButton(title: L("移除")) {
                        removing = RemovalConfirmation(target: target, data: data)
                    }
                }
            }
            if let current, !current.text.isEmpty, current.text != text {
                DisclosureRow(L("查看差异")) {
                    InlinePanel {
                        VStack(alignment: .leading, spacing: Space.m) {
                            SectionHeader(title: L("已安装"))
                            Text(text).typography(.body).textSelection(.enabled)
                            SectionHeader(title: L("当前版本"))
                            Text(current.text).typography(.body).textSelection(.enabled)
                        }
                    }
                }
            }
        }
    }

    private func confirmRemoval(at target: URL, matching data: Data) {
        guard removing?.target == target, removing?.data == data else { return }
        removing = nil
        apply(.remove(matching: data), to: target)
    }

    private func fetchProfile() async -> ContextCollaborationProfile? {
        try? await channel.read(.collaborationProfile)
    }

    private func reload() async {
        await profile.load { await fetchProfile() }
    }

    private func publish(_ candidate: ContextCollaborationProfile) {
        guard !busy, let key = candidate.previewKey else { return }
        busy = true
        problem = nil
        Task {
            defer { busy = false }
            do {
                try await channel.publishCollaborationProfile(preview: key, expectedVersion: candidate.version)
            } catch CoreError.service(_, "collaboration_preview_changed", _) {
                problem = L("协作说明有变化，请核对新预览后再发布。")
            } catch {
                problem = L("发布没有确认，请查看重新读取的版本。")
            }
            await reload()
        }
    }

    private func select() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false
        panel.prompt = L("选择安装目录")
        panel.begin { response in
            guard response == .OK, let selected = panel.url else { return }
            chooseDirectory(selected)
        }
    }

    private func chooseDirectory(_ selected: URL) {
        removing = nil
        if directory == selected.path, let target { apply(.read, to: target); return }
        problem = nil
        installed = nil
        directory = selected.path
    }

    private enum FileAction: Sendable {
        case read
        case install(ContextCollaborationProfile)
        case update(ContextCollaborationProfile, matching: Data)
        case remove(matching: Data)

        var publication: ContextCollaborationProfile? {
            switch self {
            case .install(let profile), .update(let profile, _): profile
            case .read, .remove: nil
            }
        }
    }

    private func apply(_ action: FileAction, to target: URL) {
        guard !busy else { return }
        busy = true
        problem = nil
        Task {
            defer { busy = false }
            if let selected = action.publication {
                let loaded = await profile.load(preservingCurrent: true) { await fetchProfile() }
                guard loaded, let authorized = profile.value ?? nil, !authorized.text.isEmpty,
                      authorized.version == selected.version, authorized.text == selected.text else {
                    problem = L("可安装的版本有变化，请核对当前版本后再试。")
                    return
                }
            }
            do {
                installed = try await Task.detached(priority: .utility) {
                    switch action {
                    case .read: break
                    case .install(let profile): try ContextProfileInstallation.install(profile, at: target)
                    case let .update(profile, data): try ContextProfileInstallation.update(profile, at: target, matching: data)
                    case .remove(let data): try ContextProfileInstallation.remove(target, matching: data)
                    }
                    return try ContextProfileInstallation.read(target)
                }.value
            } catch {
                await readFile(at: target)
                problem = L("文件操作失败，请检查所选目录或同名文件后重试。")
            }
        }
    }

    private func readFile(at target: URL) async {
        let result = await Task.detached(priority: .utility) {
            Result { try ContextProfileInstallation.read(target) }
        }.value
        guard !Task.isCancelled, self.target == target else { return }
        switch result {
        case .success(let read): installed = read
        case .failure:
            installed = nil
            problem = L("文件操作失败，请检查所选目录或同名文件后重试。")
        }
    }
}

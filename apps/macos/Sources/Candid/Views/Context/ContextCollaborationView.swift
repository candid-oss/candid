import AppKit
import CandidClient
import CandidLocalization
import SwiftUI

struct ContextCollaborationView: View {
    let channel: ContextChannel
    var allowsInstallation = true
    let dismiss: () -> Void

    @ViewState private var profile = ContextLoad<ContextCollaborationProfile>()
    @ViewState private var url: URL?
    @ViewState private var installed: ContextProfileInstallation.Read?
    @ViewState private var retry = 0
    @ViewState private var busy = false
    @ViewState private var failed = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Space.l) {
                HStack(alignment: .firstTextBaseline) {
                    Text(L("和我协作")).typography(.title)
                    Spacer()
                    QuietButton(title: L("返回"), action: dismiss)
                }
                switch profile.phase {
                case .loading: ProgressView().controlSize(.small)
                case .failed: ContextFeedback(text: L("加载协作说明失败"), actionTitle: L("重试")) { retry += 1 }
                case .loaded(let current):
                    VStack(alignment: .leading, spacing: Space.xs) {
                        if current.text.isEmpty {
                            Text(L("还没有发布协作说明")).typography(.secondary).foregroundStyle(.secondary)
                        } else {
                            Text(L("当前版本 %@", current.version)).typography(.secondary, digits: true).foregroundStyle(.secondary)
                            Text(current.text).typography(.body).textSelection(.enabled)
                        }
                        if let preview = current.preview, let key = current.previewKey, !preview.isEmpty {
                            DisclosureRow(L("预览协作说明")) {
                                VStack(alignment: .leading, spacing: Space.s) {
                                    Text(preview).typography(.body).textSelection(.enabled)
                                    ConfirmButton(title: L("发布协作说明"), confirmTitle: L("发布")) {
                                        Task {
                                            do {
                                                try await channel.publishCollaborationProfile(preview: key, expectedVersion: current.version)
                                                retry += 1
                                            } catch { failed = true }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if allowsInstallation { installation }
                if failed && url == nil {
                    ContextFeedback(text: L("协作说明可能已更新"), actionTitle: L("重新读取")) { failed = false; retry += 1 }
                }
            }
            .padding(.horizontal, Space.page).padding(.bottom, Space.xl)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .task(id: retry) { await profile.load { try await channel.read(.collaborationProfile) } }
    }

    private var installation: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            HStack(alignment: .firstTextBaseline) {
                QuietButton(title: url == nil ? L("选择安装目录") : L("更换安装目录"), emphasized: true, action: select)
                if let url { Text(url.path).typography(.secondary).foregroundStyle(.secondary).textSelection(.enabled) }
            }
            switch installed {
            case .missing:
                if let current = profile.value, !current.text.isEmpty, let url {
                    PrimaryButton(title: L("安装")) { apply(.install(current), to: url) }
                }
            case .managed(let version, let text, let data):
                installedVersion(version: version, text: text, data: data)
            case .conflict:
                ContextFeedback(text: L("同名文件已有手动修改。请选择其他目录安装。"))
            case nil: EmptyView()
            }
            if busy {
                ProgressView().controlSize(.small)
            }
            if failed, let url {
                ContextFeedback(text: L("文件操作失败"), actionTitle: L("重新读取")) { apply(.read, to: url) }
            }
        }
        .disabled(busy)
    }

    private func installedVersion(version: Int, text: String, data: Data) -> some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Text(L("已安装版本 %@", version)).typography(.headline, digits: true)
            Text(L("读者范围变更后，请手动更新或移除已安装的副本。"))
                .typography(.secondary).foregroundStyle(.secondary)
            if let url {
                HStack(spacing: Space.xs) {
                    if let current = profile.value, !current.text.isEmpty, current.version != version || current.text != text {
                        PrimaryButton(title: L("更新")) { apply(.update(current, matching: data), to: url) }
                    }
                    ConfirmButton(title: L("移除"), confirmTitle: L("移到废纸篓")) { apply(.remove(matching: data), to: url) }
                }
            }
            if let current = profile.value, current.text != text {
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

    private func select() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false
        panel.prompt = L("选择安装目录")
        panel.begin { response in
            guard response == .OK, let selected = panel.url else { return }
            let target = selected.appendingPathComponent(ContextProfileInstallation.filename)
            url = target
            installed = nil
            apply(.read, to: target)
        }
    }

    private enum FileAction: Sendable {
        case read
        case install(ContextCollaborationProfile)
        case update(ContextCollaborationProfile, matching: Data)
        case remove(matching: Data)

        var profile: ContextCollaborationProfile? {
            switch self {
            case .install(let profile), .update(let profile, _): profile
            case .read, .remove: nil
            }
        }
    }

    private func apply(_ action: FileAction, to url: URL) {
        guard !busy else { return }
        busy = true
        failed = false
        Task {
            defer { busy = false }
            if let candidate = action.profile {
                let loaded = await profile.load(preservingCurrent: true) { try await channel.read(.collaborationProfile) }
                guard loaded, profile.value == candidate else { return }
            }
            do {
                installed = try await Task.detached(priority: .utility) {
                    switch action {
                    case .read: break
                    case .install(let profile): try ContextProfileInstallation.install(profile, at: url)
                    case let .update(profile, data): try ContextProfileInstallation.update(profile, at: url, matching: data)
                    case .remove(let data): try ContextProfileInstallation.remove(url, matching: data)
                    }
                    return try ContextProfileInstallation.read(url)
                }.value
            } catch {
                failed = true
                installed = nil
            }
        }
    }
}

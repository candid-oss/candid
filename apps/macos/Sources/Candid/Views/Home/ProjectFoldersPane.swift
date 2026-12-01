import AppKit
import CandidLocalization
import SwiftUI

/// The same folder consent flow is used in Recording settings and the first-run guide.
struct ProjectFoldersPane: View {
    let model: ConnectorsModel
    var demoPreview = false
    var onPreview: () -> Void = {}
    @ViewState private var draft: ProjectFolderOptions?
    @ViewState private var editing: ConnectorsModel.Source?
    @ViewState private var preview: (options: ProjectFolderOptions, counts: ProjectFolderPreview)?
    @ViewState private var catalog: ProjectFolderCatalog?
    @ViewState private var catalogSource: String?
    @ViewState private var stopping: ConnectorsModel.Source?
    @ViewState private var busy = false
    @ViewState private var error: String?
    @ViewState private var notice: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            ForEach(model.projectFolders) { source in
                folderRow(source)
                if stopping?.id == source.id { stopConfirmation(source) }
                if catalogSource == source.id, let catalog { catalogSummary(source, catalog) }
                HairlineDivider()
            }
            if let draft {
                editor(draft)
            } else {
                SettingRow(title: L("项目文件夹"), detail: L("读取项目说明与文件变化。文件全文留在原位置。")) {
                    QuietButton(title: L("选择文件夹…"), emphasized: true, action: choose)
                }
            }
            if busy { ProgressView().controlSize(.small) }
            if let error { InlineMessage(kind: .error, text: error) }
            if let notice { InlineMessage(kind: .note, text: notice) }
        }
        .disabled(busy || model.isDemo)
        .onChange(of: preview?.counts.confirmation) { _, confirmation in
            if confirmation != nil { onPreview() }
        }
        .onAppear {
            if model.isDemo && demoPreview {
                let options = ProjectFolderOptions(path: "/Examples/Sample Workspace")
                draft = options
                preview = (options, ProjectFolderPreview(projects: 2, documents: 7, files: 18, confirmation: ""))
            }
        }
    }

    private func folderRow(_ source: ConnectorsModel.Source) -> some View {
        let options = ProjectFolderOptions(source: source)
        let status = source.last_error.map(ConnectorsModel.message) ?? L("已记录 %@ 次文件变化", source.events)
        return SettingRow(title: source.display_name, detail: [options?.path, status].compactMap { $0 }.joined(separator: " · ")) {
            MenuButton(title: L("管理")) {
                Button(L("查看索引")) { perform {
                    catalog = try await model.projectCatalog(source)
                    catalogSource = source.id
                } }
                Button(L("立即同步")) { perform {
                    if let reason = try await model.syncProject(source) { notice = BackgroundPower.label(reason) }
                    else { notice = L("同步完成") }
                    if catalogSource == source.id { catalog = try await model.projectCatalog(source) }
                } }
                Button(L("编辑范围")) {
                    editing = source; draft = options; preview = nil; error = nil; notice = nil
                }
                .disabled(options == nil)
                Button(L("停用来源…")) { stopping = source }
            }
            .accessibilityLabel(L("管理 %@", source.display_name))
        }
    }

    private func editor(_ options: ProjectFolderOptions) -> some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Label(options.path, systemImage: "folder").typography(.body).textSelection(.enabled)
            FoldRow(title: L("调整读取范围"), initiallyOpen: editing != nil) {
                Text(L("排除的相对路径（每行一项）")).typography(.secondary)
                TextEditor(text: field(\.exclusions)).typography(.body).frame(minHeight: 58)
                    .accessibilityLabel(L("排除的相对路径（每行一项）"))
                QuietField(title: L("Git 邮箱（可选）"), text: field(\.gitEmail))
            }
            if let preview, preview.options == options {
                Text(L("%@ 个项目 · %@ 个文档 · %@ 个文件", preview.counts.projects, preview.counts.documents, preview.counts.files))
                    .typography(.body, .medium)
                Text(L("首次扫描建立目录基线和项目简介，之后记录文件变化。"))
                    .typography(.secondary).foregroundStyle(.secondary)
            }
            HStack {
                QuietButton(title: L("取消")) { closeEditor() }
                Spacer()
                if let preview, preview.options == options {
                    PrimaryButton(title: editing == nil ? L("确认授权") : L("保存读取范围")) { perform {
                        do {
                            try await model.saveProject(options, preview: preview.counts, source: editing)
                            closeEditor()
                        } catch {
                            self.preview = nil
                            throw error
                        }
                    } }
                } else {
                    PrimaryButton(title: busy ? L("试算中…") : L("试算")) { perform {
                        preview = (options, try await model.previewProject(options))
                    } }
                }
            }
        }
    }

    private func field(_ key: WritableKeyPath<ProjectFolderOptions, String>) -> Binding<String> {
        Binding(get: { draft?[keyPath: key] ?? "" }, set: { value in
            draft?[keyPath: key] = value
            preview = nil
        })
    }

    private func catalogSummary(_ source: ConnectorsModel.Source, _ result: ProjectFolderCatalog) -> some View {
        InlinePanel {
            VStack(alignment: .leading, spacing: Space.xs) {
                SettingRow(title: result.ready ? L("%@ 个项目 · %@ 个文档 · %@ 个文件", result.projects.count, result.documents, result.files)
                                               : L("等待建立目录基线")) {
                    QuietButton(title: L("收起")) { catalogSource = nil; catalog = nil }
                }
                ForEach(result.projects.prefix(24)) { card in
                    Text(L("%@ · %@ 个文档", card.path.isEmpty || card.path == "." ? source.display_name : card.path, card.document_count))
                        .typography(.secondary).foregroundStyle(.secondary)
                }
            }
        }
    }

    private func stopConfirmation(_ source: ConnectorsModel.Source) -> some View {
        InlinePanel {
            VStack(alignment: .leading, spacing: Space.xs) {
                Text(L("停用后停止读取此文件夹。可以保留时间线里的记录，或同时删除。"))
                    .typography(.secondary)
                HStack {
                    QuietButton(title: L("取消")) { stopping = nil }
                    Spacer()
                    QuietButton(title: L("停用并保留记录")) { stop(source, deleting: false) }
                    QuietButton(title: L("停用并删除记录"), role: .destructive) { stop(source, deleting: true) }
                }
            }
        }
    }

    private func stop(_ source: ConnectorsModel.Source, deleting: Bool) {
        perform {
            await model.revoke(source, deleteStored: deleting)
            error = model.error
            if error == nil {
                stopping = nil
                if catalogSource == source.id { catalogSource = nil; catalog = nil }
                if editing?.id == source.id { closeEditor() }
            }
        }
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.title = L("选择项目文件夹")
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.begin { response in
            guard response == .OK, let url = panel.url else { return }
            closeEditor()
            draft = ProjectFolderOptions(path: url.path)
        }
    }

    private func closeEditor() {
        draft = nil; editing = nil; preview = nil; error = nil; notice = nil
    }

    private func perform(_ action: @escaping () async throws -> Void) {
        guard !busy, !model.isDemo else { return }
        busy = true; error = nil; notice = nil
        Task {
            defer { busy = false }
            do { try await action() }
            catch { self.error = ConnectorsModel.describe(error) }
        }
    }
}

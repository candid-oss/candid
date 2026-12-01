import CandidClient
import CandidLocalization
import Foundation

struct ProjectFolderOptions: Equatable {
    var path: String
    var exclusions = ""
    var gitEmail = ""

    init(path: String) { self.path = path }

    init?(source: ConnectorsModel.Source) {
        guard case .object(let config) = source.config, case .string(let path)? = config["path"] else { return nil }
        self.path = path
        if case .array(let values)? = config["exclude"] {
            exclusions = values.compactMap { if case .string(let value) = $0 { return value }; return nil }.joined(separator: "\n")
        }
        if case .string(let email)? = config["git_email"] { gitEmail = email }
    }

    var config: CoreJSON {
        let excluded = exclusions.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        var fields: [String: CoreJSON] = ["path": .string(path), "exclude": .array(excluded.map(CoreJSON.string))]
        let email = gitEmail.trimmingCharacters(in: .whitespacesAndNewlines)
        if !email.isEmpty { fields["git_email"] = .string(email) }
        return .object(fields)
    }
}

struct ProjectFolderPreview: Decodable {
    let projects: Int
    let documents: Int
    let files: Int
    let confirmation: String
}

struct ProjectFolderCatalog: Decodable {
    struct Card: Decodable, Identifiable {
        let path: String
        let document_count: Int
        var id: String { path }
    }

    let ready: Bool
    let projects: [Card]
    let files: Int
    let documents: Int
}

extension ConnectorsModel {
    static let projectKind = "project.folder"

    var projectFolders: [Source] {
        sources.filter { $0.kind == Self.projectKind && $0.connected }
    }

    func previewProject(_ options: ProjectFolderOptions) async throws -> ProjectFolderPreview {
        struct Response: Decodable { let result: ProjectFolderPreview }
        let data = try await call(["action": "dry_run", "kind": .string(Self.projectKind), "config": options.config])
        return try JSONDecoder().decode(Response.self, from: data).result
    }

    func saveProject(_ options: ProjectFolderOptions, preview: ProjectFolderPreview, source: Source?) async throws {
        var body: [String: CoreJSON] = ["action": source == nil ? "authorize" : "update", "config": options.config,
                                        "confirmation": .string(preview.confirmation)]
        if let source { body["source_id"] = .string(source.id) }
        else { body["kind"] = .string(Self.projectKind) }
        _ = try await call(body)
        await refresh()
    }

    func projectCatalog(_ source: Source) async throws -> ProjectFolderCatalog {
        let data = try await call(["action": "project_catalog", "source_id": .string(source.id)])
        return try JSONDecoder().decode(ProjectFolderCatalog.self, from: data)
    }

    func syncProject(_ source: Source) async throws -> String? {
        struct Response: Decodable { let state: String; let reason: String? }
        let data = try await call(["action": "project_sync", "source_id": .string(source.id), "manual": .bool(true)], timeout: 180)
        let response = try JSONDecoder().decode(Response.self, from: data)
        await refresh()
        return response.state == "waiting" ? response.reason ?? "waiting_power" : nil
    }
}

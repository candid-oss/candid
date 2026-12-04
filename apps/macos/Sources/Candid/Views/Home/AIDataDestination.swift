import AIProviders
import CandidLocalization
import Foundation

/// Settings copy for a destination and the permissions already returned by the core.
/// The core still decides whether an individual input and call can use the selected route.
enum AIDataDestination {
    static func provider(in config: ProviderConfig, roles: [String], skipUnavailable: Bool = false) -> AIProvider? {
        for role in roles {
            guard let ref = config.assignment(role)?.model else { continue }
            if let provider = config.provider(ref.providerID), provider.enabled { return provider }
            if !skipUnavailable { return nil }
        }
        return nil
    }

    static func isLocal(_ provider: AIProvider) -> Bool {
        guard let url = URLComponents(string: provider.baseURL), url.scheme == "http" || url.scheme == "https" else { return false }
        return ["localhost", "127.0.0.1", "[::1]", "::1"].contains(url.host ?? "")
    }

    /// An empty permissions list means there is a configured destination but no source may be sent.
    static func label(_ provider: AIProvider?, allowRemote: Bool = true, approvedSources: [String]? = nil) -> String {
        guard let provider else { return L("去向：等待模型") }
        if isLocal(provider) { return L("去向：仅本机") }
        if !allowRemote { return L("去向：仅允许本机，等待本机模型") }
        // Older configurations may label a network address as local. Reflect the real host in the UI.
        if provider.destination == .onDevice {
            return L("%@ 标为本机，实际地址在远程", provider.name)
        }
        if let approvedSources {
            if approvedSources.isEmpty { return L("去向：%@，等待来源授权", provider.name) }
            return L("发往 %@ 的已授权来源：%@", provider.name, approvedSources.joined(separator: L("、")))
        }
        return provider.destination == .cloud ? L("发往在线服务 %@", provider.name) : L("发往自托管服务 %@", provider.name)
    }

    @MainActor static func timelineScope(_ workflows: WorkflowControlModel, selected: [String], kind: String? = nil) -> [String] {
        workflows.sourceCatalog.filter {
            $0.readable && (kind == nil || $0.kind == kind)
                && (selected.contains("*") || selected.contains($0.id))
                && workflows.remoteSources.contains($0.id)
        }.map(\.title)
    }

    @MainActor static func mediaScope(_ workflows: WorkflowControlModel, provider: AIProvider, selected: [String]) -> [String] {
        // Approvals are stamped with the core's provider configuration. A settings edit can precede the next snapshot.
        guard workflows.remoteProviders.contains(provider) else { return [] }
        return AIDataPermissionsView.mediaSources.compactMap { source, title in
            selected.contains(source) && workflows.approvals[source + ":" + provider.providerID] == true ? title : nil
        }
    }
}

import CandidClient
import CandidLocalization
import Foundation
import Observation

/// The settings page and the guide use the same confirmed value from the active library.
@MainActor @Observable final class OrganizationControl {
    static let shared = OrganizationControl()

    enum Action: Equatable {
        case read
        case set(Bool)
    }

    private struct Request: Encodable {
        let action: String
        var enabled: Bool?
    }

    private struct Reply: Decodable {
        let enabled: Bool
    }

    private(set) var enabled: Bool?
    private(set) var busy = false
    private(set) var problem: String?
    private let request: (Action) async throws -> Bool

    init(channel: @escaping () -> LocalChannel? = { TimelineService.shared.channel }) {
        self.request = { action in
            guard let channel = channel() else { throw CoreError.unreachable(L("时间线库尚未打开")) }
            let body: Request
            switch action {
            case .read: body = Request(action: "organization")
            case .set(let value): body = Request(action: "set_organization", enabled: value)
            }
            let reply: Reply = try await channel.post("/local/workflows", body: body)
            return reply.enabled
        }
    }

    init(request: @escaping (Action) async throws -> Bool) {
        self.request = request
    }

    func refresh() async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            let confirmed = try await request(.read)
            guard !Task.isCancelled else { return }
            enabled = confirmed
            problem = nil
        } catch {
            guard !Task.isCancelled else { return }
            enabled = nil
            problem = L("无法读取自动整理状态。")
        }
    }

    @discardableResult
    func setEnabled(_ value: Bool) async -> Bool {
        guard !busy else { return false }
        busy = true
        defer { busy = false }
        do {
            enabled = try await request(.set(value))
        } catch {
            // If the reply was lost after a write, reread before deciding whether it took effect.
            enabled = try? await request(.read)
        }
        let confirmed = enabled == value
        problem = confirmed ? nil : L("无法确认已保存自动整理设置。")
        return confirmed
    }
}

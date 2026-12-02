import AIProviders
import CandidClient
import CandidLocalization
import SwiftUI

/// The optional daily cap on online models. No cap is the default: online calls run and an unknown price is
/// recorded as unknown. With a cap, a model with no published price waits, because its cost cannot be bounded.
@MainActor @Observable final class ModelBudgetModel {
    private struct Amount: Decodable { let limit_usd: Double? }

    /// False until the core has answered once.
    private(set) var loaded = false
    /// nil means no cap.
    private(set) var limit: Double?
    private(set) var busy = false
    private(set) var error: String?

    func refresh(on channel: LocalChannel) async {
        await request(["action": "budget"], on: channel)
    }

    /// `nil` removes the cap.
    func save(_ limit: Double?, on channel: LocalChannel) async {
        if let limit, !limit.isFinite || limit < 0 { return }
        await request(["action": "set_budget", "limit_usd": limit.map { $0 as Any } ?? NSNull()], on: channel)
    }

    private func request(_ command: [String: Any], on channel: LocalChannel) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            let body = try JSONSerialization.data(withJSONObject: command)
            let reply = try JSONDecoder().decode(Amount.self, from: try await channel.send("POST", "/local/models", body: body).checked())
            guard !Task.isCancelled else { return }
            limit = reply.limit_usd
            loaded = true
            error = nil
        } catch where !Task.isCancelled {
            self.error = L("每日金额设置暂不可用，可重试。")
        } catch {}
    }
}

struct ModelBudgetSettings: View {
    let model: ModelBudgetModel
    let isDemo: Bool
    @ViewState private var draft = ""
    @Environment(\.locale) private var locale

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingRow(title: L("每日花费上限"), detail: detail) {
                if model.loaded {
                    if model.limit != nil {
                        TextField(L("每日花费上限（美元）"), text: $draft)
                            .textFieldStyle(.roundedBorder)
                            .monospacedDigit()
                            .multilineTextAlignment(.trailing)
                            .frame(width: 72)
                            .onSubmit(save)
                        QuietButton(title: L("保存"), action: save)
                            .disabled(value == nil || value == model.limit)
                    }
                    CapsuleChoice(options: [(false, L("不限")), (true, L("设上限"))], selection: Binding(
                        get: { model.limit != nil },
                        set: { capped in
                            guard let channel = TimelineService.shared.channel, capped != (model.limit != nil) else { return }
                            Task { await model.save(capped ? 1 : nil, on: channel) }
                        }
                    ))
                } else if model.busy {
                    ProgressView().controlSize(.small)
                } else {
                    QuietButton(title: L("重新读取")) { Task { await refresh() } }
                        .disabled(TimelineService.shared.channel == nil)
                }
            }
            .disabled(isDemo || model.busy || TimelineService.shared.channel == nil)
            if let error = model.error { InlineMessage(kind: .error, text: error).padding(.bottom, Space.xs) }
            if invalid { InlineMessage(kind: .warning, text: L("请输入大于或等于 0 的金额。")).padding(.bottom, Space.xs) }
        }
        .task(id: TimelineService.shared.channel?.socketPath) { await refresh() }
        .onChange(of: model.limit, initial: true) { _, limit in
            if let limit { draft = String(limit) }
        }
    }

    private var detail: String {
        model.limit == nil
            ? L("只算在线模型；本机模型不花钱。")
            : L("美元，按本地日期重置；设为 0 暂停在线模型。设了上限后，没有公开价格的在线模型会暂停。")
    }

    private var invalid: Bool { model.limit != nil && !draft.isEmpty && value == nil }

    private var value: Double? {
        let trimmed = draft.trimmingCharacters(in: .whitespaces)
        guard let amount = Double(trimmed) ?? (try? Double(trimmed, format: .number.locale(locale))),
              amount.isFinite, amount >= 0 else { return nil }
        return amount
    }

    private func refresh() async {
        if let channel = TimelineService.shared.channel { await model.refresh(on: channel) }
    }

    private func save() {
        guard !isDemo, let value, let channel = TimelineService.shared.channel else { return }
        Task { await model.save(value, on: channel) }
    }
}

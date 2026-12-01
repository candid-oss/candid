import AIProviders
import CandidClient
import CandidLocalization
import SwiftUI

@MainActor @Observable final class ModelBudgetModel {
    private struct Amount: Decodable { let limit_usd: Double }
    private struct Command: Encodable { let action: String; var limit_usd: Double? }

    private(set) var limit: Double?
    private(set) var busy = false
    private(set) var error: String?

    func refresh(on channel: LocalChannel) async {
        await request(Command(action: "budget"), on: channel)
    }

    func save(_ limit: Double, on channel: LocalChannel) async {
        guard limit.isFinite, limit >= 0 else { return }
        await request(Command(action: "set_budget", limit_usd: limit), on: channel)
    }

    private func request(_ command: Command, on channel: LocalChannel) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            let reply: Amount = try await channel.post("/local/models", body: command)
            guard !Task.isCancelled else { return }
            limit = reply.limit_usd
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
        VStack(alignment: .leading, spacing: Space.xs) {
            SettingRow(title: L("每日远端金额上限（美元）"), detail: L("每天按本地日期重置。设为 0 暂停远端模型。")) {
                if let limit = model.limit {
                    TextField(L("每日远端金额上限（美元）"), text: $draft)
                        .textFieldStyle(.roundedBorder)
                        .monospacedDigit()
                        .multilineTextAlignment(.trailing)
                        .frame(width: 92)
                        .onSubmit(save)
                    QuietButton(title: L("保存"), action: save)
                        .disabled(value == nil || value == limit)
                } else if model.busy {
                    ProgressView().controlSize(.small)
                } else {
                    QuietButton(title: L("重新读取")) { Task { await refresh() } }
                        .disabled(TimelineService.shared.channel == nil)
                }
            }
            .disabled(isDemo || model.busy || TimelineService.shared.channel == nil)
            if let error = model.error { InlineMessage(kind: .error, text: error) }
            if invalid { InlineMessage(kind: .warning, text: L("请输入大于或等于 0 的金额。")) }
        }
        .task(id: TimelineService.shared.channel?.socketPath) { await refresh() }
        .onChange(of: model.limit, initial: true) { _, limit in
            if let limit { draft = String(limit) }
        }
    }

    private var invalid: Bool { model.limit != nil && !draft.isEmpty && value == nil }

    private var value: Double? {
        guard let amount = editableUSD(draft, locale: locale),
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

struct ModelPricingSettings: View {
    let models: ModelSettingsModel
    let isDemo: Bool
    var showsDemoEditor = false
    @ViewState private var editing: ModelRef?

    private var rows: [AIModel] {
        if isDemo && showsDemoEditor {
            return [AIModel(providerID: "sample", modelID: "sample/remote-vision", displayName: L("远端模型（合成样例）"))]
        }
        return models.remoteModels
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            Text(L("填服务商公布的美元报价。截图等媒体请求还需要模型的上下文长度。"))
                .typography(.secondary).foregroundStyle(.secondary)
            if rows.isEmpty {
                Text(L("没有已启用的远端模型")).typography(.secondary).foregroundStyle(.secondary)
            }
            ForEach(rows) { model in
                SettingRow(title: model.displayName ?? model.modelID, detail: details(model)) {
                    QuietButton(title: editing == model.ref ? L("收起") : L("编辑")) {
                        editing = editing == model.ref ? nil : model.ref
                    }
                }
                if editing == model.ref || (isDemo && showsDemoEditor) {
                    InlinePanel {
                        ModelPriceEditor(model: model, models: models) { editing = nil }
                            .id(model.ref)
                    }
                }
                HairlineDivider()
            }
        }
        .disabled(isDemo)
    }

    private func details(_ model: AIModel) -> String {
        let provider = models.config.provider(model.providerID)?.name
        let quote = models.hasUSDQuote(model) ? L("已配置美元报价") : L("缺少美元报价")
        let context = model.contextWindow.map { L("上下文 %@ tokens", $0) }
        return [provider, quote, context].compactMap { $0 }.joined(separator: " · ")
    }
}

private struct ModelPriceEditor: View {
    let model: AIModel
    let models: ModelSettingsModel
    let close: () -> Void
    @Environment(\.locale) private var locale
    @ViewState private var input = ""
    @ViewState private var output = ""
    @ViewState private var context = ""

    private var amountIn: Double? { price(input) }
    private var amountOut: Double? { price(output) }
    private var contextSize: Int? {
        guard let tokens = try? Int(context.trimmingCharacters(in: .whitespaces), format: .number.locale(locale)),
              tokens > 0 else { return nil }
        return tokens
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            HStack {
                QuietField(title: L("输入（美元/百万 tokens）"), text: $input)
                QuietField(title: L("输出（美元/百万 tokens）"), text: $output)
            }
            QuietField(title: L("上下文长度（tokens）"), text: $context)
            HStack {
                Spacer()
                QuietButton(title: L("取消"), action: close)
                PrimaryButton(title: L("保存")) {
                    guard let amountIn, let amountOut else { return }
                    if models.savePricing(for: model.ref, input: amountIn, output: amountOut, contextWindow: contextSize) { close() }
                }
                .disabled(amountIn == nil || amountOut == nil || (!context.isEmpty && contextSize == nil))
            }
        }
        .onAppear {
            if model.cost?.currency == "USD" {
                input = model.cost?.perMtok.input.map { String($0) } ?? ""
                output = model.cost?.perMtok.output.map { String($0) } ?? ""
            }
            context = model.contextWindow.map { $0.formatted(.number.locale(locale)) } ?? ""
        }
    }

    private func price(_ text: String) -> Double? {
        guard let value = editableUSD(text, locale: locale),
              value.isFinite, value >= 0 else { return nil }
        return value
    }
}


private func editableUSD(_ text: String, locale: Locale) -> Double? {
    let trimmed = text.trimmingCharacters(in: .whitespaces)
    // Keep the exact stored value editable, including fractional quotes below one cent.
    return Double(trimmed) ?? (try? Double(trimmed, format: .number.locale(locale)))
}

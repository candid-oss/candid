import CandidClient
import CandidLocalization
import SwiftUI

/// The offer to start again from the last few days: archive the library whole, keep the last N days, organize
/// them in one go. Shown once to libraries with a long history, and from About me on request.
struct FreshStartOffer: View {
    let session: DesktopSession
    let close: () -> Void
    @Bindable var model = FreshStartModel.shared
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            Text(L("从最近几天开始")).typography(.title)
            if model.archiving {
                working
            } else {
                choose
            }
            Spacer(minLength: 0)
            if let error = model.error { InlineMessage(kind: .error, text: error) }
            HStack(spacing: Space.xs) {
                Spacer()
                if !model.archiving {
                    QuietButton(title: L("暂不")) {
                        UserDefaults.standard.set(true, forKey: FreshStartModel.offeredKey)
                        model.error = nil
                        close()
                    }
                    PrimaryButton(title: L("归档并重新开始"), isDefault: true) {
                        Task {
                            if await model.archiveAndStart(session: session) {
                                close()
                                NotificationCenter.default.post(name: .candidQuickAction, object: "about-me")
                            }
                        }
                    }
                    .disabled(session.isDemo || TimelineService.shared.channel == nil)
                }
            }
        }
        .padding(Space.page)
        .frame(width: 520, height: 420)
        .floatingSurface()
        .task(id: model.days) { await model.loadPlan() }
        .animation(reduceMotion ? nil : Motion.snappy, value: model.archiving)
    }

    private var choose: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            if let plan = model.plan, plan.libraryDays > plan.days {
                Text(L("你的资料库已有 %@ 天的记录。一次全部整理会很费电，也要很久。", plan.libraryDays)).typography(.body)
            }
            Text(L("Candid 可以把现在的资料库整份归档，原样只读保留；新的资料库只带最近几天，马上一次整理完，在「关于我」里给出对你的第一版认识。归档以后可以再补回来。"))
                .typography(.body).fixedSize(horizontal: false, vertical: true)
            SettingsGroup(title: L("带上最近")) {
                SettingRow(title: L("%@ 天", model.days), detail: estimateLine) {
                    CapsuleChoice(options: FreshStartModel.dayChoices.map { ($0, L("%@ 天", $0)) }, selection: $model.days)
                }
            }
            Text(L("录音、截图和设置都会保留；更早的记录在归档里，Candid 不会改动它。"))
                .typography(.secondary).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    /// Which service gets the content; no time or call count until the run has measured its own pace.
    private var estimateLine: String? {
        guard let provider = model.plan?.estimate.provider else { return nil }
        return L("内容交给 %@ 处理。", provider)
    }

    private var working: some View {
        VStack(alignment: .leading, spacing: Space.s) {
            ProgressView().progressViewStyle(.linear)
            Text(model.step ?? L("正在准备…")).typography(.body)
            Text(L("记录暂停一会儿，完成后自动继续，不用重新打开 Candid。")).typography(.secondary).foregroundStyle(.secondary)
        }
    }
}

/// About me while Candid has not started organizing yet: what it will do, what it costs, one button.
struct FirstRunStart: View {
    let status: FreshStartStatus
    var openModel: (() -> Void)?
    @Bindable var model = FreshStartModel.shared

    var body: some View {
        InlinePanel {
            VStack(alignment: .leading, spacing: Space.s) {
                Text(L("Candid 还没开始认识你")).typography(.headline)
                if status.modelReady {
                    Text(L("它会把最近 %@ 天的记录一次整理完：看截图里的内容、理清每段时间做了什么、找出事项和相关的人，然后写下对你的第一版认识，每条都附依据。", status.days))
                        .typography(.body).fixedSize(horizontal: false, vertical: true)
                    Text(estimate).typography(.secondary).foregroundStyle(.secondary)
                    HStack(spacing: Space.xs) {
                        PrimaryButton(title: L("开始整理")) { Task { await model.startRun() } }
                            .disabled(model.sending)
                        if status.freshStart == nil {
                            QuietButton(title: L("只带最近几天重新开始…")) {
                                NotificationCenter.default.post(name: .candidShowFreshStart, object: nil)
                            }
                        }
                    }
                } else {
                    Text(L("先接上模型。Candid 用它读截图、整理每段时间，再写下对你的认识。")).typography(.body)
                    if let openModel { PrimaryButton(title: L("设置模型"), action: openModel) }
                }
                if let error = model.error { InlineMessage(kind: .error, text: error) }
            }
        }
    }

    private var estimate: String {
        if let provider = status.estimate.provider ?? status.provider {
            return L("先读最近一天，读完就写下第一版认识，再接着读更早的。内容交给 %@ 处理。不用等插电，可以随时暂停。", provider)
        }
        return L("先读最近一天，读完就写下第一版认识，再接着读更早的。不用等插电，可以随时暂停。")
    }
}

/// About me while the first run goes: which day it is reading, what it is doing, how long is left.
struct FirstRunProgress: View {
    let status: FreshStartStatus
    @Bindable var model = FreshStartModel.shared

    var body: some View {
        InlinePanel {
            VStack(alignment: .leading, spacing: Space.s) {
                HStack(alignment: .firstTextBaseline) {
                    Text(title).typography(.headline, digits: true)
                    Spacer()
                    if status.state == .paused {
                        QuietButton(title: L("继续"), emphasized: true) { Task { await model.resume() } }.disabled(model.sending)
                    } else {
                        QuietButton(title: L("暂停")) { Task { await model.pause() } }.disabled(model.sending)
                    }
                }
                ProgressView(value: fraction).progressViewStyle(.linear)
                    .accessibilityLabel(L("整理进度"))
                Text(detail).typography(.secondary, digits: true).foregroundStyle(.secondary)
            }
        }
    }

    /// Days already read, plus how far the stage in progress is.
    private var fraction: Double {
        guard status.days > 0 else { return 0 }
        let stages = status.stages.filter { $0.total > 0 }
        let inDay = stages.isEmpty ? 0 : stages.map { Double($0.done) / Double($0.total) }.reduce(0, +) / Double(stages.count)
        return min(1, max(Double(status.daysRead) / Double(status.days), inDay))
    }

    /// What is known so far, in days: the newest day first, then the older ones.
    private var title: String {
        if status.daysRead == 0 { return L("正在认识你：先读最近一天") }
        if status.daysRead >= status.days { return L("已认识最近 %@ 天", status.days) }
        return L("已认识最近 %@ 天 · 正在读更早的 %@ 天", status.daysRead, status.days - status.daysRead)
    }

    private var detail: String {
        if status.state == .paused { return L("已暂停。继续后接着整理。") }
        if let waiting = status.waiting { return FreshStartModel.waitingText(waiting) }
        let stage = status.activeStage.map { FreshStartModel.stageTitle($0.id) } ?? L("在整理")
        if status.remainingMinutes > 0 {
            return L("%@ · 预计还要 %@", stage, FreshStartModel.duration(minutes: status.remainingMinutes))
        }
        return stage
    }
}

/// Above the first understanding: where it came from.
struct FirstRunSources: View {
    let status: FreshStartStatus

    var body: some View {
        let from = Date(timeIntervalSince1970: TimeInterval(status.fromMs) / 1000)
        Text(L("这是 Candid 根据 %@ 起最近 %@ 天的记录写下的第一版认识，之后会随新记录更新。展开一条可以看依据。",
               from.formatted(.dateTime.month().day()), status.days))
            .typography(.secondary).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
    }
}

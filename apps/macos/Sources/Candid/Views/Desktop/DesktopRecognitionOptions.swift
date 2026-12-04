import CandidLocalization
import DesktopCore
import SwiftUI

struct DesktopRecognitionOptions: View {
    @Bindable var session: DesktopRecognitionSession
    let kind: DesktopRecognitionKind

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            if session.policy(kind).mode != .manual { timingGroup(kind) }
            if kind == .vision {
                SettingsGroup(title: L("描述方式")) {
                    SwitchRow(title: L("参考这张图已有的 OCR 文字"), detail: L("有 OCR 结果时随图提供，模型仍需与原图核对；没有时直接看图。"),
                              isOn: $session.useOCRReference)
                    HairlineDivider()
                    SettingRow(title: L("输出上限")) {
                        StepperControl(text: "\(session.maximumTokens) token", value: $session.maximumTokens, range: 256...8_192, step: 256)
                    }
                }
            }
            if let reason = session.powerWait[kind] {
                InlineMessage(kind: .note, text: L("%@；在「AI 功能 → 后台处理」里调整何时处理。", BackgroundPower.label(reason)))
            }
        }
    }

    @ViewBuilder private func timingGroup(_ kind: DesktopRecognitionKind) -> some View {
        SettingsGroup(title: L("处理时机")) {
            SwitchRow(title: L("也处理已有截图"), isOn: binding(\.includeHistory, for: kind))
        }
    }

    private func binding<Value>(_ path: WritableKeyPath<DesktopRecognitionPolicy, Value>, for kind: DesktopRecognitionKind) -> Binding<Value> {
        Binding(get: { session.policy(kind)[keyPath: path] }, set: { value in
            var policy = session.policy(kind)
            policy[keyPath: path] = value
            session.setPolicy(policy, for: kind)
        })
    }
}

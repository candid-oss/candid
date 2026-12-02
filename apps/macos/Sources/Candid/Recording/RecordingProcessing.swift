import SwiftUI
import CandidLocalization

struct RecordingProcessing: Decodable, Equatable {
    let state: String
    let kind: String
    let reason: String?
    let stage: String?
    let createdMs: Int64
    let updatedMs: Int64
    let stageSeconds: Int?
    let elapsedSeconds: Int
    let completedSeconds: Double?
    let totalSeconds: Double?
    let cancellationSupported: Bool?
    let modelMayContinue: Bool?
    let stopConfirmed: Bool?
    /// What the user can do about a wait (`download_speech_model`), from the core.
    var action: String? = nil
    var isActive: Bool { ["queued", "running", "cancelling"].contains(state) }
    var isWaiting: Bool { state == "queued" && reason != nil }
    var revisionKey: String { "\(state):\(stage ?? ""):\(reason ?? ""):\(updatedMs):\(elapsedSeconds):\(completedSeconds ?? 0):\(stopConfirmed == true)" }
    var label: String {
        if state == "cancelling" { return L("正在停止模型计算") }
        if state == "cancelled", reason == "user_cancelled" || reason == nil { return stopConfirmed == false ? L("结果已取消，停止未确认") : L("已停止") }
        if let reason, state != "done" {
            return ["waiting_speech_model":L("等待语音模型"), "speech_start_failed":L("语音模型没能启动"), "speech_rejected":L("语音模型没能处理这段录音"), "bad_json":L("转写服务返回的结果看不懂"), "waiting_model_offline":L("语音模型没有响应，稍后自动重试"), "missing_source":L("录音文件找不到了"), "waiting_feature_source":L("此来源未开启该功能"), "waiting_feature_remote":L("此功能仅允许本机模型"), "waiting_feature_budget":L("已到每日调用上限"), "waiting_model":L("尚未选择模型"), "waiting_authorization":L("模型尚未授权"), "waiting_recording_transcript":L("等待转写完成"), "feature_disabled":L("语音识别已关闭"), "offline":L("模型服务离线"), "timeout":L("模型请求超时"), "http_429":L("模型服务繁忙"), "inference_failed":L("模型计算失败"), "cancel_unconfirmed":L("未收到服务停止确认"), "waiting_budget":L("等待预算额度"), "waiting_budget_cost_unknown":L("模型费用配置待确认"), "waiting_power":L("等待接入电源"), "waiting_thermal":L("等待 Mac 降温"), "waiting_manual":L("等待手动处理")][reason] ?? L("处理未完成：%@", reason)
        }
        if state == "failed" { return L("识别失败") }
        if state == "done" { return L("已完成") }
        if state == "queued" { return L("排队中") }
        return ["starting":L("正在启动计算任务"), "decoding":L("正在读取音频"), "loading_model":L("正在加载模型"), "transcribing":L("正在转写"), "voiceprints":L("正在提取声纹"), "speaker_grouping":L("正在整理整条录音的说话人"), "finalizing":L("正在保存结果")][stage ?? ""] ?? L("正在等待模型返回")
    }
    var recoverySettings: Bool { (reason?.hasPrefix("waiting_") == true || reason == "feature_disabled") && !needsSpeechModel }
    var needsSpeechModel: Bool { action == "download_speech_model" }
}

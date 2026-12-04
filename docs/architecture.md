# 架构总览

<a id="overview"></a>
<a id="modules"></a>

## 谁负责什么

| 部分 | 负责 | 到哪里找 |
|---|---|---|
| Rust 核心 | 接收记录、管理时间线库和原件、整理和查询、权限审计、后台作业和模型记账 | `core/`。数据逻辑在 `candid-store`，网络、进程与调度在 `candid-service`，文件和网络来源在 `candid-connectors` |
| Mac App | 界面、屏幕与声音采集、系统权限、日历、通知、钥匙串 | `apps/macos/`。通过 `CandidClient` 使用核心 |
| 对外入口 | 脚本用 `candid`，外部 AI 用 MCP。App 挂接 Pi 运行对话与技能，工具由扩展转交核心 | `candid-cli`、`agents/pi-extension/`、`agents/skills/` |
| 语音推理 | 本机转写和区分说话人。核心管理下载、启动、分窗和拼接；声纹认人目前仍使用可选的 Python 服务 | [语音规格](specs/speech.md) |

<a id="processes"></a>

## 进程怎么连

Mac App 启动包内的 `candid serve`，经当前用户私有的 Unix 套接字调用 `/local/…`。在线命令和 Pi 扩展经本机回环 HTTP 连核心，客户端按令牌限制范围。`candid mcp` 给外部 AI 提供 MCP 的标准输入输出入口，再转给核心。备份、恢复等离线库操作由核心工具执行。通道和故障规则见[本地通道](specs/local-channel.md#local-channel)与[查询接口](specs/query.md#access)。

<a id="flows"></a>
<a id="storage"></a>

## 一份资料怎么流转

1. 平台采集和连接器交一批记录给核心。核心在同一次事务中去重、入库、核对原件并推进来源进度。[入库协议](specs/connectors.md#ingest-connectors)
2. 核心把记录整理成对话、消息、摘录、活动段、人物、条目和认识。需模型时经核心通道调用并记账。[整理层](specs/curation.md) · [认识整理](specs/memory-runtime.md)
3. Mac、Pi 和外部 AI 从同一个库读资料。核心按来源许可、访问方范围和当前证据版本决定它们能看到什么。[查询与审计](specs/query.md)
4. 时间线、原件、App 设置和凭据各有存放位置。备份范围见[数据位置与迁移](data-migration.md)。

<a id="rules"></a>

## 代码放哪

业务规则放核心。读取文件和网络的连接器放核心，调用操作系统权限和采集接口的放平台端。平台端把系统数据交给核心，不直接改时间线库。核心可独立编译，不依赖 App。模型调用归核心；当前 Swift 的例外见[待迁移代码](#debts)。

核心依赖方向为 `candid-cli → candid-service → candid-store` 和 `candid-service → candid-connectors → candid-store`。提示词在 `core/prompts/`，固定流程目录在 `core/workflows/`。工程和测试规则见[工程规范](engineering.md)。

<a id="seams"></a>

## 怎么扩展

- 新来源走[入库协议](specs/connectors.md#ingest-connectors)。
- 新调用方用 [MCP 或命令行](specs/query.md#access)，平台界面用[本地通道](specs/local-channel.md#local-channel)。
- 新 AI 行为先用[技能](specs/agents.md)。需要后台固定步骤时再扩核心，并给全流程测试加对应样例。

<a id="platforms"></a>

## 各平台现在到哪

| 平台 | 当前状态 |
|---|---|
| macOS | 正式实现。SwiftUI App 启动独立核心 |
| Windows | 有 Tauri 原型，可用合成样例和 Mac 上的独立核心预览。Windows 命名管道、系统采集、托盘和安装包待实现。[原型](../apps/windows/README.md) · [系统接入计划](plans/windows-platform-v1.md) |
| 安卓、iOS | 还没有 App 或同步实现。已定前台手机入口，核心计划编进手机 App，重整理在电脑上。安卓先做。[同步与手机](plans/mobile-sync-v1.md) |
| Linux / NAS | 核心监听本机。独立的远程访问与交付形态待设计 |

平台交付顺序见[产品意图](product.md#open)。

<a id="debts"></a>

## 待迁移的 Swift 代码

| 现行例外 | 位置 |
|---|---|
| 截图识别的提示词、证据裁切、结果处理 | `DesktopPlatform/DesktopImageRecognition.swift`、`DesktopMarkdownEvidence.swift` |
| 识别的批次、重试、引擎轮换 | `Candid/DesktopRecognitionSession.swift` |
| 悬浮球选在线语音时直连服务商，绕过核心记账 | `Candid/VoiceInput.swift` |
| 对话及技能的提示词拼装、历史截断 | `Candid/AIConversation.swift`、`AIPageModel.swift`、`AISkills.swift`、`PromptCatalog.swift` |
| App 另存模型设置和用量；模型桥还有测试走的直连实现 | `AIProviders/TemporaryStores.swift`、`Candid/AIRuntime.swift`、`AIProviders/AIClient.swift`、`Cost.swift`、`Wire.swift` |
| 采集会话里保留活动切分、内容签名和发送确认匹配 | `Candid/DesktopSession.swift`、`DesktopCore/` |

本地通道与入库协议的完整快照见[契约缺口](contracts/README.md#gaps)。其他待办见[大修中的工作](roadmap.md#overhaul)。各批合入后，按实际入口更新本页和相关规格。

<a id="upkeep"></a>
<a id="sources"></a>

## 结构决定

[Rust 核心和平台端](decisions/024-rust-core.md) · [自带语音](decisions/026-builtin-speech.md) · [决定流水](decisions/log.md)

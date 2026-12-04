<a id="local-channel"></a>

# 本地通道接口清单

**中文** · [English](local-channel.en.md)

**状态**：已实现。

本文列出核心本地通道（Unix 套接字）上的接口，供 App 与本机命令行调用。查询工具本身、访问方与鉴权见[查询接口](query.md)。

本地通道（`/local/…`，另有 `/health` 和 `/v1/…`）只在 Unix 套接字上提供。清单整理自 `core/crates/candid-service/src/local.rs`、`pi.rs`、`agenda.rs`，**尚无快照守护**（见[第 11 节](query.md#open)）。除特别注明外，带令牌的请求返回 403 `internal_only`（外部访问方不能用）。

| 路径 | 方法 | 一句话用途 |
|---|---|---|
| `/v1/<35 个工具>` | POST | 查询工具；无令牌按 App，有令牌按该访问方 |
| `/v1/app_*`（12 个：`app_person_correct`、`app_people_candidates`、`app_activities`、`app_activity`、`app_day_shots`、`app_media`、`app_recognition`、`app_pending_recognition`、`app_ocr`、`app_frame_changes`、`app_retention_count`、`app_day_counts`） | POST | App 自用的读写工具，只认内部访问方 |
| `/v1/<agent 写工具>`（6 个，见第 8 节） | POST | agent 写工具；App 无令牌，Pi 用自己的运行令牌 |
| `/health` | GET | 进程、库和端点身份 |
| `/local/status` | GET | 同步阶段、事件数、最近变更、问题、最近核对 |
| `/local/events` | GET | 变更推送：换行分隔的 JSON（`hello`、`status`、`data`、`clients`），连接保持到一方关闭；订阅者上限 8 |
| `/local/clients` | GET | 已登记访问方及近期使用 |
| `/local/clients` | POST | 登记访问方，可选 `context_writes`。返回一次性令牌与配置 |
| `/local/clients/revoke` | POST | 撤销访问方（「本机命令行」不可撤销，409） |
| `/local/sync` | POST | 立即触发一次同步（202） |
| `/local/verify` | POST | 核对桌面账本与时间线 |
| `/local/sources` | GET / POST | 列出来源 / 按种类和名称登记（已有则复用） |
| `/local/ingest` | POST | 提交一个 `IngestBatch`（见 [连接器](connectors.md)）；桌面批次要求已完成直写切换（否则 409 `cutover_pending`） |
| `/local/desktop/cutover` | POST | 导入桌面账本剩余内容并切换为直写 |
| `/local/desktop/legacy-preferences` | GET | 读账本里保留的采集设置 |
| `/local/desktop/delete` | POST | 按活动或记录 id 删除（墓碑） |
| `/local/desktop/retention` | POST | 删除 `before_ms` 之前的桌面记录 |
| `/local/desktop/free-space` | POST | 按目标字节数丢弃最旧的截图原件 |
| `/local/ai-conversations` | POST | App 的对话列表、搜索、读取、按版本写入、旧历史迁移和本地引用解析 |
| `/local/agents` | GET | AI 会话来源的授权设置与已存条数 |
| `/local/agents/consent` | POST | 保存某 agent 的授权（可同时删除已存内容） |
| `/local/agents/query` | POST | 以 App 身份现读 AI 会话（同 `agent` 工具） |
| `/local/connectors` | GET / POST | 连接器管理（列出、授权、更新、撤销、同步、密钥、分级） |
| `/local/power` | POST | 电源状态上报、「后台处理」档位、状态查询、平台层后台工作的许可与记账（见[模型](models.md#power)） |
| `/local/media` | POST | 媒体管理命令（App）；资料卡见[资料库](library.md) |
| `/local/jobs` | POST | 作业管理命令（App） |
| `/local/records` | POST | 记录管理；带令牌时只允许 `action=query` |
| `/local/models` | POST | 模型设置命令。金额上限见[模型调用](models.md#budget) |
| `/local/models/authorize` | POST | 授权一次模型调用 |
| `/local/models/complete` | POST | 执行一次模型调用，回复文字、用量、调用编号，以及服务商提供的结束原因 `finish_reason` 和实际模型 `served_model` |
| `/local/workflows` | POST | 固定流程命令 |
| `/local/compose` | POST | 按用户历史生成回复草稿 |
| `/local/automation` | POST | 技能与自动化管理命令 |
| `/local/screen` | POST | 屏幕相关命令 |
| `/local/speech` | POST | 内置语音模型的状态、下载、取消、删除和转写引擎选择（见[语音](speech.md#channel)） |
| `/local/speech/transcribe` | POST | 悬浮球语音输入：WAV 进、文字出，`?preview=1` 为预览；请求体上限 4 MB |
| `/local/voiceprints` | POST | 声纹管理命令 |
| `/local/context` | POST | 以 App 身份读取上下文、写入反馈。用 `action` 指定操作，参数平铺。响应和审计与对外工具共用。带授权头返回 403 `internal_only`。 |
| `/local/agenda` | POST | 「今天」栏：待批准提案、承诺候选、条目与备忘的决定（见[第 7 节](query.md#proposals)） |
| `/local/pi/start`、`/local/pi/stop`、`/local/pi/idle` | POST | 启动、停止、置空闲 Pi 运行 |
| `/local/pi/run` | GET | 当前运行状态 |
| `/local/pi/model` | POST | Pi 的模型网关：用运行冻结的模型做一次对话补全；只认 Pi 的运行令牌 |

`app_recognition` 加 `include_organized: true` 时，附回与选中截图事件直接相连的消息和摘录 `organized`。每条仍须满足所有来源的当前权限。列表按时间排序，至多 64 条，每条正文最长 2048 字符。识别作业沿用默认值，仅读识别结果。

`/local/…` 路径共 35 条（含 `/local/events`），另有 `/health`、`/v1/…` 三组。命令类接口按 `action` 分派，完整动作清单在各自的代码里。

<a id="local-organization"></a>

## 整理总开关

App 通过本地套接字 `POST /local/workflows` 读写[整理总开关](workflows.md#organization-setting)。这两个动作仅供 App 使用。

| 请求体 | 返回 |
|---|---|
| `{"action":"organization"}` | `{"enabled":true}` 或 `{"enabled":false}` |
| `{"action":"set_organization","enabled":false}` | `{"enabled":false,"changed":true}`。值相同则 `changed` 为 `false` |

写入要求 `enabled` 为布尔值，类型无效返回 400。实际变化发布 `data` 与 `power` 事件。

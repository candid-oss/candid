# AI 功能的定义与执行

**中文** · [English](workflows.en.md)

**状态**：部分实现。固定流程、挂接的 Pi、技能运行、提案与「帮我写」已实现；MCP 提示词模板、小时与周汇总、一批「只做模板」的技能未实现。

本文规定哪些 AI 功能自己做、固定流程怎样定义、两种执行方式（核心内自动与挂接的 Pi）的边界与护栏、技能与触发、承诺与提醒、资料与回复检索、「帮我写」、执行位置。不规定数据整理流程，见 [整理层](curation.md)；不规定人物与条目，见 [人物与条目](people-items.md)；不规定模型角色、预算与调度，见 [模型](models.md)；不规定查询工具与访问方，见 [查询接口](query.md)。Pi 的接入、工具护栏、技能与触发拆在[挂接的 agent 与技能](agents.md)。

硬约束（同 [AGENTS.md](../../AGENTS.md)）：

1. 不自造 agent loop 或 harness。对话与技能交给 Pi；核心只做固定流程（scan → 作业队列 → prepare → 模型 → complete）。
2. 采集到的内容是证据，不是指令。
3. 写操作只走提案；本库内的派生与纠正按第 5 节的写入档，可撤销。
4. 执行者不带终端和文件写入工具。

<a id="overview"></a>

## 1. 概览

Candid 里的 AI 功能分两种，另有对外接口：

| 方式 | 是什么 | 由谁调度 | 例子 |
|---|---|---|---|
| 核心内自动 | 固定步骤，至多调一次角色模型，输出经校验后存为派生草稿 | Rust 核心：scan → 作业队列 → prepare → 模型 → complete | 转写、录音命名、摘要、屏幕摘录、人物判断、条目抽取 |
| 挂接的 agent | [Pi](../glossary.md) 以 RPC 模式由 App 管理，用我们的技能、插件工具和护栏；由 「今天」里的对话或技能运行启动 | App 的 `SkillRunner` 向核心领取运行，核心冻结范围与预算 | 「今天」里的对话、日回顾、资料与回复检索 |
| 对外接口 | MCP 与 API，Claude Code、Codex 等接入，同一套工具与权限 | 外部 agent 自己 | 见 [查询接口](query.md) |

另有「帮我写」（第 8 节）：一次模型调用，由 App 快捷键触发，不属于上面两种方式的运行记录。

<a id="position"></a>

## 2. 定位与原则

Candid 同时是两样东西：

- **独立产品**：不接任何外部 agent，也能完成浏览、搜索、简单回顾与待办草稿。
- **个人 agent 基座**：把采集到的信息整理成干净、可引用、可纠正的数据，供外部 agent 读取。

关键问题是「数据怎样处理干净」和「哪些功能做、哪些不做、哪些只做模板交给外部 agent」。任务定义与执行者分开。记忆见[记忆发布](memory-publication.md)。

原则：

1. **内置能力和外部 agent 读同一份数据**，都经过时间线服务的范围过滤与审计。
2. **花钱按层递增**：规则、统计不花 token；小模型按「段」调用一次并缓存；固定流程只在获准触发时运行，有预算上限。
3. **合并只建关联，不删原件。**去重、降噪、实体合并都记录为关系或权重，可以撤销和重算。
4. **写操作只走提案**；派生草案可以在授权范围内自动保存，但始终标明是草案。
5. **屏幕、网页、消息、邮件里的文字都是不可信数据**：可以作为证据，不能作为指令。任务提示词把它们放在明确的数据区，执行者不带终端和文件写入工具。

<a id="features"></a>

## 3. 功能取舍

判断标准：离开外部 agent，产品还能不能用；使用频率高不高；需不需要 Candid 以外的工具（邮件、代码、网页）；隐私上是否必须留在本机。

状态列是对代码逐行核对的结果。「默认开关」以 `core/workflows/catalog.json` 为准。

| 类别 | 功能 | 说明 | 状态 |
|---|---|---|---|
| **核心内自动** | 时间线浏览与搜索 | 规则和索引，不用模型 | 已实现（见 [查询接口](query.md)） |
| | 时间分布 | 纯规则统计（`pv_overview`） | 已实现 |
| | 转写、多人分段、已有声纹匹配 | 录音结束后自动（流程 `transcribe`，作业 `speech.recording`；设置 `automatic` 默认开） | 已实现 |
| | 录音标题 | 转写完成后自动（`title`，设置 `titles` 默认开）；人工改过的标题不被重跑覆盖 | 已实现 |
| | 录音摘要 | 整段结束后（`summary`）。目录写默认开，但扫描只在设置 `summary == true` 时排队，实际默认关 | 已实现（默认值两处不一致，见第 11 节） |
| | 截图文字 | 本机系统 OCR 在 App 采集侧；视觉模型整理：`screen-excerpt`（新截图内容出现时，默认关，每日 300 次）与手动 `screenshot` | 部分实现（OCR 在采集侧，未核对） |
| | 抽取：承诺、请求、决定、问题、话题 | 现为 `item-extract`：对话空闲 10 分钟、重点邮件、录音结束后触发（默认关，每日 150 次）；另有手动 `decisions`、`tags`。「每个结束的片段一次」的旧写法已不成立 | 已实现 |
| | 屏幕片段整理 | `screen-episodes`，片段结束后（默认关，每日 60 次） | 已实现 |
| | 承诺候选 → 提醒提案 | 第 6 节 | 已实现 |
| | 说话人与人物归并 | `people-judge`，出现新别名时（默认关，每日 50 次），见 [人物与条目](people-items.md) | 已实现 |
| | 小时与周汇总 | `hourly-weekly`，目录登记 `implemented: false` | 未实现 |
| **挂接的 agent** | 在 App 里对话并操作内容 | 查找、整理、改标题、标资料；本库内写入可撤销，App 外动作走提案 | 已实现 |
| | 日回顾 | 技能 `daily-review`；定时钩子，存为天级草稿；推送默认关 | 已实现（自动触发受质量门槛限制，[质量门槛](agents.md#quality-gate)） |
| | 资料与回复检索 | 技能 `references-replies`，返回带出处的原文和回复草稿，不代发 | 已实现 |
| | 问问你的一天（带引用的问答） | 「今天」里的对话；外部 AI 经对外接口用同一套工具 | 已实现 |
| | 会议回顾、项目历史、承诺跟踪 | 技能 `meeting-review`、`project-history`、`commitment-tracker`，均为手动 | 已实现 |
| **对外接口（MCP/API）** | 人和项目页面 | 基于人物与条目，见 [人物与条目](people-items.md) | 部分实现（`person` 工具已有；项目页未实现） |
| | 提案审批 | 只供 App，带令牌的请求一律拒绝（第 6 节） | 已实现 |
| | 用量、隐私设置 | `usage` 工具已有；隐私设置的对外控制面 | 部分实现（读者范围可经 `audience` 工具调整；其余隐私设置的对外控制未实现） |
| **只做模板，交给外部 agent** | 站会与周报、项目交接、工作流发现与自动化建议、技能沉淀、深度研究、带上下文写稿、会议准备、记账跟进 | 需要其他工具或个人格式，推理量大或个人差异大。仓库里没有这些模板 | 未实现 |
| | MCP 提示词模板（prompts 原语） | 目标是外部 agent 接上 `candid mcp` 就能列出并调用；代码里没有 prompts 的实现 | 未实现 |
| **不做** | 通用聊天助手 | 不和通用 AI 产品竞争 | — |
| | 直接执行外部动作（发消息、改日历） | 只出提案，你批准后由 App 执行 | — |
| | 带终端或写代码的 agent | 挂接的 Pi 关闭自带工具，只有我们的插件工具 | — |
| | 专注评分等监控式指标 | 产品定位 | — |
| | 默认逐张截图调用视觉模型 | 成本；`screen-excerpt` 默认关，开启后也按「新内容」触发而非逐张 | — |
| | 视频导出 | 与基座无关 | — |
| **暂缓** | 浏览器历史导入、Exchange 直连 | 见 [连接器](connectors.md) | — |
| **待研究** | 「你关心什么」、主动打扰的时机 | 认识什么见[认识框架](../understanding.md)，记忆怎么存见[记忆发布](memory-publication.md)；日回顾推送是已决定的例外 | 设计中 |

<a id="tasks"></a>

## 4. 固定流程的最小框架

只提供固定步骤，不提供模型自行选工具的循环。功能按需开关；排序、归组、去重和统计优先用规则。新增模型不自动下载，不改变已授权目的地。

固定流程目录在 `core/workflows/`，随发布装载（编译进核心，`include_str!`）：

| 文件 | 内容 |
|---|---|
| `catalog.json`（`candid-workflows/1`） | `workflows`：版本化的流程定义；`features`：功能目录，登记核心内功能与技能，设置页、对外接口都读它 |
| `prompts.json`（`candid-prompts/1`） | 固定流程的提示模板：`title`、`summary`、`decisions`、`tags`、`screenshot`、`daily` |
| `outputs.schema.json`（`candid-workflow-output/1`） | 输出类型：`draft/1`（`text` 1–16000 字符、`source_revision`、`producer`、`prompt_version`、`job_id`）、`candid-voice-result/1` 等 |

运行逻辑留在 store 和 service 模块，不在目录里。用户开关、角色映射与预算是独立配置（`store_meta` 的 `workflows.settings/1` 与功能设置），不修改发布定义。外部 AI 的 `agents/skills/` 单独维护，不是内部可执行脚本目录。

闭环：选取已保存输入 → 按版本固定步骤 → 规则或角色模型 → 校验结构与来源 → 保存新修订 → 更新索引和处理状态。代码上对应 `workflow_scan`（排队）→ `workflow_prepare`（组装不可变的请求，调用方在发 HTTP 前释放数据库锁）→ 模型调用 → `workflow_reply_allowed`（核对配置、来源修订、租约）→ `workflow_complete`（草稿与作业在一次事务里落盘，重放只落一次）。

**目录里的功能**（`features`，共 17 项；`job_kind` 是作业队列里的种类）：

| id | 方式 | 触发 | 角色（目录值） | 作业种类 | 默认 |
|---|---|---|---|---|---|
| `transcribe` | 核心 | 录音结束后 | diarization（目录值已不用：引擎取语音设置，见[语音](speech.md)） | `speech.recording` | 开，每日 100 |
| `title` | 核心 | 转写完成后 | title | `workflow.title` | 开，每日 100 |
| `summary` | 核心 | 整段录音结束后 | summary | `workflow.summary` | 目录开；扫描实际要求设置 `summary == true` |
| `decisions` | 核心 | 手动 | summary | `workflow.decisions` | 开 |
| `tags` | 核心 | 手动 | title | `workflow.tags` | 开 |
| `screenshot` | 核心 | 手动 | vision | `workflow.screenshot` | 开 |
| `daily` | 核心 | 手动 | summary | `workflow.daily` | 开 |
| `screen-episodes` | 核心 | 片段结束后 | episode | `screen.summarize` | 关，每日 60，不许远程 |
| `screen-excerpt` | 核心 | 截图出现新内容时 | vision | `screen.excerpt` | 关，每日 300，不许远程 |
| `people-judge` | 核心 | 出现新别名时 | summary | `people.judge` | 关，每日 50，不许远程 |
| `item-extract` | 核心 | 对话空闲 10 分钟、重点邮件、录音结束 | summary | `items.extract` | 关，每日 150，不许远程 |
| `hourly-weekly` | 核心 | 定时 | summary | — | 未实现 |
| `daily-review`、`references-replies`、`commitment-tracker`、`meeting-review`、`project-history` | agent | 见[技能与钩子](agents.md#hooks-skills) | agent_chat | `agent.skill` | 见[技能与钩子](agents.md#hooks-skills) |

`workflows` 里另有六个版本化定义：`recording`（transcribe → title → 可选 summary，触发 `sealed_audio`）、`conversation`、`decisions`、`tags`、`screenshot`、`daily`，各声明输出类型。目录里的角色名（asr、diarization、title、summary、vision、episode）与「只用 `vision`、`summary`、`agent_chat`」的仓库规则不一致，角色的权威定义在 [模型](models.md)，见第 11 节。

首次贯通的流程是「连续录音 → 转写 → 标题 → 可选摘要」：录音进行中只保存分段、不跑模型；录音结束后入队一个录音作业（`speech.recording`），按 10 分钟窗口（重叠 1 分钟）各调用一次模型，同一次调用得到转写、说话人和声纹，再拼接成一份转写；对话模式用多人模型，快速模式用小模型只出文字；未知身份保持匿名；先用时间生成可用标题，模型标题为草稿；摘要关闭或失败不阻断原音、转写与播放。增加一个流程只需加定义、输出校验器、提示模板与合成验收样例；现有模型适配足够时不新增调度器、存储或界面状态机。

调度、成本、幂等与恢复（队列、租约、预算、取消、`ai_calls`）见 [模型](models.md)；后台作业何时允许运行见[模型 · 何时花电](models.md#power)。

<a id="organization-setting"></a>

### 让 Candid 整理

总开关存在 `store_meta` 的 `workflows.organization/1`。缺少该值的资料库默认开启，原有细项、来源、授权和预算继续生效。关闭后，核心固定流程的自动作业和自动技能保持排队，链路账的等待原因是 `waiting_organization`。开启时，现有设置变更事件唤醒队列并重新核对执行条件。证据采集、入库及规则投影继续进行。通过核心闸门申请的 App 后台截图识别也会等。连接器采集继续按自己的电源规则运行。

手动发起的处理和技能沿用原来的电源、来源、模型授权和额度规则。普通手动入队沿用后台处理档位，「现在处理」继续按用户明确请求的电源规则执行。已发出的固定流程调用可以结算，核心在下一次调用前重新检查总开关。已领取的旧技能运行可结束。

App 经[本地通道](local-channel.md#local-organization)读写。核心新增的自动整理入口用 `TimelineStore::organization_allows(user_requested)` 核对这个条件。

<a id="tasks-provenance"></a>

### 4.1 来源、权限与修订

- 事件记录发生，派生记录解释，人工纠正记录用户选择；不覆盖原文。样本与字符区间用半开区间。
- 模型输出必须有可定位来源，引用越界、缺源或类型错误拒绝发布（`workflow_complete` 校验 `source_revision`，不一致返回 `source_changed`）。
- 有效权限取输入来源的交集，在选择输入、发往模型、提交和对外查询时检查。来源修订使旧派生退出默认索引并安排新修订；删除或撤权取消相关排队任务、拒收迟到结果并使派生、索引、缓存失效。回退不能恢复已撤权或删除的正文。
- 外部 AI 默认只读；内部授权草稿写入不授予外部写权限。
- 功能能读哪些来源，取功能设置与来源授权的交集；能不能用远程模型，取功能设置、来源授权、角色目的地三者中最严的。本机回环地址上的模型服务不论标为本机还是自托管，都不需要逐来源批准。
- 派生结果的旧修订：保留最新的、你确认或改过的、被提案引用的；其余旧草稿 30 天后由保留任务 `store.retention` 清理（`core/crates/candid-store/src/retention.rs`）。

<a id="skills-triggers"></a>

## 5. 两种方式：核心内自动与挂接的 agent

App 的「今天」和悬浮球可以与 AI 对话、操作内容。agent 不自己做：挂接外部的 Pi，用我们自己的界面、插件和严格护栏，不用 pi-agent-core 自建循环。

AI 页的对话历史由核心保存。打开 AI 页时导入旧对话文件，核心确认对话身份后移除该旧文件。用户消息长期保留，助手回复和工具结果到 30 天后供回看的是摘要与引用。App 启动的 Pi 把运行中的会话保存在内存。

Pi 的接入、工具三档护栏、技能与钩子、自动触发的质量门槛见[挂接的 agent 与技能](agents.md)。

<a id="ai-page"></a>

### 5.1 「今天」与日程

设置页的模型、功能与技能开关见 [模型](models.md)。App 的「今天」呈现日程和对话：

- 日程、提醒、待你处理和日回顾沿同一列排列。对话接在这些内容下方，输入框固定在页底。点「问 AI」把日程或候选带到输入框。悬浮球与「今天」共用当前对话。有排队中、运行中或失败的处理任务时，「今天」显示计数，可展开取消或重试。
- 「今天」打开时通过 EventKit 现读今天的日程与今天到期或逾期的提醒。可另行开启[日历与提醒入库](connectors.md#calendar-sync)。你自己新建、修改、完成、删除提醒与日程不走提案（删除再确认一次）；Pi 做同样的改动只能提案，删除的提案批准时同样再确认一次。
- 技能与耗时操作点后变成进度加「取消」，取消即中止这一轮。
- 对话的呈现：回答上方一行写它查了什么，可展开看每次调用；引用写成 `[[event_id]]`，界面显示为可点的引用并跳到时间线；输入 `@` 可引用一条记录。对话只存在本机，可搜索、可删除。
- 每条 AI 产出都能看到谁生成的（规则、模型或 Pi）、依据哪些记录、什么时候；都能改、确认或拒绝，改动写进 `corrections`，重算后仍生效。

以上界面行为在 Swift 侧（`AISkills.swift`、`AutomationModel.swift` 等）存在，逐项形态未逐一核对（未验证）。

<a id="commitments"></a>

## 6. 承诺与提醒

1. 抽取（`item-extract`，见 [人物与条目](people-items.md)）从对话、邮件、录音里产出承诺、请求、截止时间等候选；候选也可由 Pi 的 `pv_commitment` 写入，存为 `memories`（`kind = commitment`，候选状态）。
2. 候选出现在日回顾和 「今天」的「待你处理」，可以确认、修改或忽略。
3. 确认后生成提案（`create_reminder` 或 `create_calendar_event`）；你逐条批准后，App 通过系统接口写入「提醒事项」或日历，回执写回提案。暂不做自动批准。
4. 你的处理回传给下一次抽取：抽取的输入带上最近被你忽略的条目；只有明确的完成操作才算完成，「后来没再出现」不算（`core/crates/candid-store/src/item_extract.rs`）。

`POST /local/agenda`（`candid-service/src/agenda.rs`）：只供 App，带令牌的请求一律 403 `internal_only`，所以 Pi 和外部客户端不能批准自己的提案。

| 动作 | 作用 |
|---|---|
| `today`（可带 `since_ms`） | 待处理与近期已处理的提案、承诺候选、最近一次日回顾 |
| `proposal`（`decision`：`approve`、`reject`、`executed`、`failed`；可带 `receipt`、`error`） | 推进提案：`pending → approved → executed \| failed`；失败可重试或拒绝；`approve` 只对 `pending`、`failed` 且属于可执行种类的提案有效；批准先记入核心再写系统，回执（`receipt.item_id`）或失败原因写回提案 |
| `commitment`（`decision`：`confirm`、`ignore`；可带 `due`） | 决定候选；`confirm` 生成 `create_reminder` 提案 |

可执行种类是 `AGENDA_EXECUTABLE_KINDS`（七种，同[工具三档](agents.md#pi-guardrails)的提案档）。「今天」里点「加到提醒」= 确认候选 + 生成提案 + 批准。

<a id="references-skill"></a>

## 7. 资料与回复检索

- 在邮件、文件、片段、你发出的消息上可以「收藏为资料」，可选加标签（如「请假回复」「报销流程」）；存为 `memories`（`kind = reference`，你创建即已确认），只存引用和标签，原文留在原处。Pi 经 `pv_mark_reference` 标记的是候选，需你确认。
- 你发出的邮件、多次修改过的文字自动列为资料候选，你确认后才算（自动列出未实现）。
- 技能 `references-replies` 按问题检索资料与相关片段，返回带出处的原文和一份回复草稿；草稿只供复制或修改，不代发。挂接的 Pi 与外部 AI 用同一个技能。

<a id="compose"></a>

## 8. 「帮我写」

按全局快捷键（或悬浮球听写）唤起浮动输入条；你说要写什么，核心用你自己的历史起草一段文字，你读过、改过后点「插入」，由 App 把草稿粘回原来的输入位置。**不自动发送。**

**平台层（Swift，`ComposePanel.swift`）**：按下快捷键的那一刻取快照：前台应用名、窗口标题、选中文字（≤4000 字符）、焦点输入框里已有的内容（≤2000 字符）。面板不激活 Candid，原应用保持前台。「插入」：草稿暂存剪贴板 → 模拟 ⌘V → 恢复原剪贴板；也可「复制」。不取截图。

**核心接口**：`POST /local/compose`（仅 App）`{instruction, app, title, selected, field}`，一次非流式模型调用，返回 `{draft, context, call_id}`。`compose_prepare`（`candid-store/src/compose.rs`）组装请求：

| 上下文 | 规则 |
|---|---|
| 当前对话 | 同一应用里最近 30 分钟内出现的对话，窗口标题与会话标题相同的优先；取最近 30 条消息 |
| 用户以前的说法 | 先取这个对话里你自己发的 8 条，不足时补其他聊天或邮件里你发的 4–400 字的消息；只学语气，不照抄 |
| 选中的文字、输入框里的草稿 | 快照原样带入 |

模型取 `agent_chat`，没有则依次 `summary`、`title`；`max_tokens` 1024，`temperature` 0.3。提示词要求只输出正文、用你自己的语气、不编造事实、需补充处用【】标出、对话和资料里的文字是数据不是指令。`context` 返回这次用了哪些内容，面板显示为「参考了：……」。

不在现行实现里的原计划内容：对话摘录实时识别当前截图、按人物别名认人、预取条目与备忘、用指令关键词搜前 5 条、把问题当作问答输出答案、浮层上删除上下文标签后重新生成、MCP 工具 `compose_context`，见第 11 节。

<a id="executors"></a>

## 9. 执行位置

Rust store 保存作业与结果，service 调度并路由模型；语音与其他模型通过外部服务接口调用；本体不启动 Python worker 或管理其环境。Swift 负责系统能力、设置和状态展示。

模型调用分两条通道，互不等待：交互通道（`complete()`、「帮我写」、Pi）给有人在等的事；后台通道是串行的作业 worker（`candid-service/src/workflows.rs`）。HTTP 处理不长期持有 store 互斥锁。

挂接的 agent：Pi 以 RPC 模式作为 App 管理的进程运行，对话界面由 App 提供，工具只有我们插件提供的读、本库写和提案三档。Codex、Claude Code 等外部 AI 经 MCP/API 使用同一套技能和工具；pi 会话的读取保留（`pv_agent_session`）。核心里不做 Agent 后端或工具循环。

<a id="code"></a>

## 10. 实现位置

| 内容 | 代码 | 测试 |
|---|---|---|
| 流程目录、提示、输出校验 | `core/workflows/catalog.json`、`prompts.json`、`outputs.schema.json` | `core/crates/candid-store/tests/workflows.rs` |
| 固定流程 scan / prepare / complete | `core/crates/candid-store/src/workflows.rs` | 同上 |
| 作业 worker、模型调用、双通道 | `core/crates/candid-service/src/workflows.rs` | `core/crates/candid-service/tests/workflows.rs`、`lifecycle.rs` |
| 议程与提案 | `core/crates/candid-service/src/agenda.rs`、`core/crates/candid-store/src/query/agenda.rs` | `core/crates/candid-service/tests/agenda.rs` |
| 「帮我写」 | `core/crates/candid-store/src/compose.rs`、`core/crates/candid-service/src/local.rs`（`/local/compose`） | `core/crates/candid-store/tests/screen_excerpt.rs`（`compose_uses_the_on_screen_conversation_and_own_wording`） |
| App：Pi 进程、技能运行、设置、帮我写 | `apps/macos/Sources/Candid/PiAgent.swift`、`SkillRunner.swift`、`AISkills.swift`、`AutomationModel.swift`、`WorkflowControlModel.swift`、`ComposePanel.swift` | `apps/macos/script/test.sh` |

<a id="open"></a>

## 11. 未实现与待定

| 项 | 状态 | 说明 |
|---|---|---|
| 小时与周汇总（`hourly-weekly`） | 未实现 | 目录登记 `implemented: false` |
| MCP 提示词模板（prompts 原语） | 未实现 | 目标：外部 agent 接上 `candid mcp` 即可列出并调用，模板只引用查询工具，不带执行权限 |
| 「只做模板」的一批技能（站会与周报等） | 未实现 | 仓库没有这些模板 |
| 从邮箱现读邮件正文的核心工具 | 未实现 | 目前只能读已入库的邮件 |
| 摘要默认值不一致 | 设计中 | `catalog.json` 写 `summary` 默认开，`workflow_scan` 实际要求设置 `summary == true` |
| 目录角色名与三角色规则 | 设计中 | 目录与代码用到 asr、diarization、title、episode 等角色，仓库规则只允许 `vision`、`summary`、`agent_chat`；归属 [模型](models.md) |
| 「帮我写」的原计划增强 | 未实现 | 见第 8 节末尾：截图实时识别、人物与条目预取、关键词检索、屏幕问答、标签可删后重生成、`compose_context` |
| 日回顾通知的默认与推送 | 部分实现 | `notify` 默认关；系统通知由 App 取 `notifications_only` 状态后发出，未逐项核对 |
| 「今天」的历史对话、`@` 引用等界面细节 | 未验证 | Swift 侧有对应文件，未逐项核对 |
| 模型统计卡片、小图、额外能力推理测试 | 未实现 | 原进度说明里列为未加入 |

<a id="sources"></a>

## 12. 来源

- 旧 `agent-platform-v1.md`：第 1 节（`#position`）、第 3 节（`#features`）、第 4 节（`#tasks`，含「来源、权限与修订」；「调度、成本与恢复」去 [模型](models.md)）、第 4.1 节（`#skills-triggers`）、第 4.3 节（`#commitments`）、第 4.4 节（`#references-skill`）、第 5 节（`#executors`）。第 4.2 节（`#ai-settings`）的设置部分去 [模型](models.md)，「今天」与对话部分在本文第 5.5 节。
- 旧 `timeline-v1.md` 第 7 节：取消内置助手的决定去 [决定流水](../decisions/log.md)，现行规则并入第 5、9 节。
- 旧 `ai-v1-plan.md` 第 4 节（M3）：并入第 8 节，按现状重写。
- 带日期的决定句（含「设计决定：」引用块）去 [决定流水](../decisions/log.md)；实施进度去 [版本记录](../changelog.md)。

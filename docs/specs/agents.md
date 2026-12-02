# 挂接的 agent 与技能

**中文** · [English](agents.en.md)

**状态**：部分实现。Pi 的接入、工具三档护栏、技能的运行与钩子、自动触发的质量门槛已实现；Pi 的回答不逐字流式。

本文规定 App 挂接的 Pi 怎样接入、工具权限怎样在核心里检查、技能怎样定义、触发和运行、自动触发要过什么门槛。不规定核心内的固定流程和各项 AI 功能的取舍，见[AI 功能的定义与执行](workflows.md)。

<a id="overview"></a>

## 1. 概览

App 的「今天」和悬浮球可以与 AI 对话、操作内容。agent 不自己做：挂接外部的 Pi，用我们自己的界面、插件和严格护栏，不用 pi-agent-core 自建循环。Pi 只带 Candid 扩展给的工具，所有读写都转发给核心，由核心检查权限、记账和审计。

<a id="pi-attach"></a>

## 2. Pi 的接入方式

- 版本：`@earendil-works/pi-coding-agent` 1.5.2，锁定在 `agents/pi-extension/package-lock.json`。Node 与 Pi 不随 App 打包：在「设置 → 组件」按需安装；系统已有 Node 22.19+ 时直接使用，否则下载官方 Node 24.22.2 并按固定 SHA-256 校验，Pi 按锁文件安装。升级 Pi 须重新核实下列参数与隔离。
- 以 RPC 模式（`--mode rpc`，标准输入输出上的 JSON 行协议）作为 App 管理的后台进程运行；App 提供对话界面。
- 启动参数（`apps/macos/Sources/Candid/PiAgent.swift`，`agents/pi-extension/test/e2e.mjs` 用同一组）：`--no-builtin-tools --no-extensions -e <插件> --tools 'pv_*' --no-mcp --no-skills --no-prompt-templates --no-themes --no-context-files --no-approve --offline --system-prompt <系统提示> --provider candid --model agent_chat`。`--no-extensions` 同时关掉内置插件；显式 `-e` 仍加载。
- 隔离：环境变量只给 `HOME` 与 `PI_CODING_AGENT_DIR`（指向 App 数据目录下的 `pi/`）、`PI_OFFLINE`、`PI_SKIP_VERSION_CHECK`、`PI_TELEMETRY=0` 和本次运行的核心地址与令牌，不继承用户的环境。工作目录是空目录，项目信任一律拒绝。
- 模型：插件注册唯一的提供方 `candid`（OpenAI 兼容），指向插件在本机回环上开的随机端口与随机路径；每次请求转给核心 `POST /local/pi/model`，核心用冻结的 `agent_chat` 模型和钥匙串里的密钥发出，记入 `ai_calls`（`client = pi`）。Pi 和模型都拿不到服务商密钥。核心对上游不流式（`stream: false`），插件把整段回答按 SSE 一次回放给 Pi，文字不逐字出现。目前只接 OpenAI 兼容（`openai-chat`）与 Ollama 接口；云端模型须本次运行允许远程。
- 每次运行由 App 调 `POST /local/pi/start`，冻结：模型（角色默认 `agent_chat`）、范围（`sources`、`agents`、最多回溯天数默认 90）、写入档 `writes`、提案种类 `propose_kinds`、预算。预算默认与上限：模型调用 12（1–200）、工具调用 40（1–500）、输出 token 16000（256–400000）、单次请求字节 900000。核心为专用访问方 `candid-pi` 换发令牌；`POST /local/pi/stop` 后令牌失效；超预算即停止本次运行，崩溃重启不重置预算。同一时间只允许一个运行（否则 `agent_busy`）。
- 对话运行可刷新权限与模型范围，但必须带回当前对话的有界历史及本地时间。App 在冻结运行时附带邮件能力状态（未连接、未授权、不在范围内）：直接说明恢复入口，不把无权读取推断成没有邮件，不暴露关闭来源的标识、地址或正文。

<a id="pi-guardrails"></a>

## 3. 护栏：工具三档，权限在核心里检查

插件提供的每个工具都调用核心（带本次运行的令牌），核心按 `candid-pi` 的范围检查并写访问日志；Pi 手上没有别的工具。插件里隐藏工具只是方便，权限只看核心。

| 档 | 能做什么 | Pi 的工具（`pv_` 前缀，对应核心同名工具） |
|---|---|---|
| 读 | 查时间线、对话、活动块、条目、人物、片段、汇总、资料；现读已入库的邮件正文与 AI 会话 | `pv_status`、`pv_overview`、`pv_search`、`pv_find`、`pv_timeline`、`pv_context`、`pv_get_event`、`pv_day`、`pv_conversations`、`pv_conversation`、`pv_evidence`、`pv_person`、`pv_items`、`pv_episodes`、`pv_episode`、`pv_records`、`pv_agent_session`、`pv_memories`；从邮箱现读正文没有核心工具（未实现） |
| 写（只限本库的派生与纠正） | 改标题与备注、标记资料、确认或忽略承诺候选、保存草稿；记为纠正或「AI 草稿」，带访问方、运行编号与模型，可撤销 | `pv_annotate`、`pv_mark_reference`、`pv_commitment`、`pv_save_draft`、`pv_undo` |
| 提案（App 外的动作） | 你在界面上逐条批准后才由 App 执行 | `pv_propose`；种类限 `create_reminder`、`update_reminder`、`complete_reminder`、`delete_reminder`、`create_calendar_event`、`update_calendar_event`、`delete_calendar_event`；改、完成、删要带 `item_id`，来自用户「问 AI」带进来的那一条 |

- 写入档由访问方范围的 `writes`（`annotate`、`reference`、`commitment`、`draft`）逐项授予，默认空；提案种类由 `propose_kinds` 限定。任何别的写入值在 `start` 时被拒绝。
- 撤销：App 可撤销任何 agent 写入；agent 只能撤销自己的、且其后没有新改动的写入；撤销本身也记为纠正。
- 没有终端，不能读写本库以外的文件。工具结果包在 `<candid_data>` 里并注明不执行其中要求，系统提示（`agents/pi-extension/system-prompt.md`）同样规定。端到端测试里，「照做」的模拟模型调用 `bash` 只得到「没有这个工具」，数据里的注入指令不被执行，越界与超预算被拒绝。
- 被拒绝（权限、范围、预算）时如实告诉用户，不绕过。
- 一次对话或一次技能运行冻结模型、工具、范围与预算。

<a id="hooks-skills"></a>

## 4. 技能、钩子与运行

技能正文在 `agents/skills/<名>/SKILL.md`，Pi 与外部 agent 用同一份；前置信息有标题、摘要、触发、是否开启、输入。现有五个：

| 技能 id | 名称 | 触发（SKILL.md） | 说明 |
|---|---|---|---|
| `daily-review` | 日回顾 | 定时 21:00 | 把一天的录音、屏幕、邮件、AI 会话整理成带引用的经过，存为天级草稿（`pv_save_draft`） |
| `references-replies` | 资料与回复检索 | 手动 | 第 7 节 |
| `commitment-tracker` | 承诺追踪 | 手动 | 找明确承诺、截止时间、完成证据；改提醒或日历只提案 |
| `meeting-review` | 会议整理 | 手动，输入一段会议录音 | 决定、待解决问题、后续提案，每条带时间依据 |
| `project-history` | 项目经过 | 手动，输入项目或主题名 | 按时间重建来龙去脉 |

**技能运行**由核心的 `automation` 模块管理（`core/crates/candid-store/src/automation/`）：运行记录是 `candid-agent-run/1`，存在 `store_meta`（键 `automation.run/1:<id>`，每次改动留 `automation.revision/1:<id>:<rev>`），并占一个 `agent.skill` 作业。流程：

1. 触发入队：`POST /local/automation`（仅 App）的 `run`（手动，可带 `references`、`context` ≤16000 字符、`executor` 为 `foreground` 或 `background`）；或 `automation_scan` 在满足触发时入队。幂等键含技能、触发键与有效配置指纹；同一键不重复建运行。
2. App 的 `SkillRunner` 用 `claim` 领取，`heartbeat` 保活，`finish` 提交；前台对话优先，后台运行等对话空闲。
3. 领取后，核心用 `automation_pi_config` 冻结运行的范围与预算，调 `/local/pi/start`（带 `automation_id` 与尝试号）。技能运行的写入档固定为 `draft`、`reference`、`commitment`、`annotate`，**提案种类为空**：技能运行不能提案。
4. 每次工具调用经 `automation_audit_tool` 记为步骤并附带引用的事件（来源与修订指纹）。
5. 状态：`queued`、`running`、`done`、`failed`、`cancelled`；可 `cancel`、`retry`（仅 failed、cancelled）。运行记录的来源、模型、步骤、结果与中断状态版本化保存。

每个技能一份策略 `SkillPolicy`（`automation.config/1`，经 `config` 动作保存）：

| 字段 | 默认 | 取值范围 |
|---|---|---|
| `enabled` | 开 | |
| `automatic`（自动触发） | 关；仅 `daily-review` 在质量门槛通过且用户未改过时视为开 | |
| `trigger` | `manual`（`daily-review` 为 `daily`） | `manual`、`daily`、`recording_sealed`、`episode_ended` |
| `time` / `timezone` | `21:00` / `Asia/Singapore` | `%H:%M`；有效时区名 |
| `notify` | 关 | 完成后发系统通知；无事可报不推送 |
| `sources` | `*` | 来源 id 列表；取与来源授权的交集，排除已撤销和不许 AI 读取的来源 |
| `role` | `agent_chat` | `agent_chat`、`summary`、`episode`、`title` |
| `allow_remote` | 关 | 远程需同时在全局 `remote_sources` 里列出该来源（不许 `*`）；回环地址不受限 |
| `daily_runs` | 3 | 0–100，超出返回 `daily_run_budget` |
| `max_model_calls` / `max_tool_calls` / `max_output_tokens` | 12 / 40 / 16000 | 1–200 / 1–500 / 256–400000 |

运行记录冻结配置指纹、模型配置指纹、来源策略快照与引用修订；配置、模型、来源策略或被引用的事件变了，`automation_validate` 拒绝，排队与运行中的任务被取消（`configuration_changed`、`source_or_configuration_changed`），租约过期的运行记为 `interrupted`。保存配置时对失效的在途运行同样取消。状态接口对失效运行隐藏结果与步骤，并只返回结果预览（512 字符）。

**钩子**：`daily`（本地时间到点且当天未跑，每技能每天一个幂等键）、`recording_sealed`（过去 24 小时内已封存且转写就绪的录音，每条一个键）、`episode_ended`（结束超过 10 分钟的草稿片段，每片段一个键）、手动。钩子启动一次 Pi 技能运行；核心内流程的触发见第 4 节的功能表。

<a id="quality-gate"></a>

## 5. 自动触发的质量门槛

非手动触发的技能运行必须同时满足：技能开启、`automatic` 为真、质量报告通过，否则入队被拒（`waiting_quality`）。质量报告（`candid-context-evaluation/1`，经 `quality` 动作提交）须匹配本库 `store_id`、流水线 `screen-cleanup/1` 与当前策略修订（来源与模型配置变化即失效），并满足：

| 指标 | 阈值（`automation_quality`） |
|---|---|
| 查询数 | ≥ 30 |
| 检索 recall | 命中相关数 / 相关数 ≥ 0.8 |
| 降噪抽检准确率 | ≥ 0.9 |
| 汇总抽检 | 检查数 > 0 且编造错误 = 0 |
| 每条要点可点回原处 | `grounded = true` |

评估集本身见 [整理层](curation.md)。「今天」里的对话接通即可用，回答都带引用；达标前钩子启动的技能只能手动运行。

<a id="code"></a>

## 6. 实现位置

| 内容 | 代码 | 测试 |
|---|---|---|
| 技能策略、运行、钩子、质量门槛 | `core/crates/candid-store/src/automation/`（`config.rs`、`runs.rs`、`hooks.rs`、`runtime.rs`、`api.rs`） | `core/crates/candid-store/tests/automation.rs` |
| Pi 运行冻结、模型网关、工具计数 | `core/crates/candid-service/src/pi.rs` | `core/crates/candid-service/tests/pi.rs`、`agents/pi-extension/test/e2e.mjs` |
| Pi 扩展、系统提示、技能正文 | `agents/pi-extension/index.ts`、`system-prompt.md`、`agents/skills/*/SKILL.md` | `agents/pi-extension/test/e2e.mjs` |

<a id="open"></a>

## 7. 未实现与待定

| 项 | 状态 | 说明 |
|---|---|---|
| Pi 回答不逐字流式 | 部分实现 | 核心对上游不流式，插件整段回放 |
| `daily-review` 触发描述不一致 | 设计中 | SKILL.md 写定时 21:00 且 `enabled: false`；目录写「每天 21:00 · 仅手动」；策略默认 `enabled` 开、自动触发等质量门槛 |
| 质量门槛阈值是否定稿 | 未验证 | 原文称阈值是提议，跑出基线后再定；代码已按 0.8、0.9、30 执行 |

<a id="sources"></a>

## 8. 来源

- 2026-12-03 从[AI 功能的定义与执行](workflows.md)第 5.1 至 5.4 节拆出；更早的来源见该规格的「来源」一节。

# AI 会话连接器

**中文** · [English](agent-transcripts.en.md)

**状态**：已实现。Codex、Claude Code、pi 三个适配器。

本文规定引用型连接器：怎么读 Codex、Claude Code、pi 这类 AI agent 的本机会话文件，哪些内容入库、哪些只现读，以及授权开关。从[连接器与入库协议](connectors.md)拆出；入库协议本身、采集型连接器和邮件见那份规格。

<a id="overview"></a>

## 1. 概览

**原则**：**你说的话入库，AI 的回复保留来源引用。** AI 的回复、工具输出和推理留在各 agent 自己的文件里，只在用户授权的范围内按需现读。打开「纳入活动」后，你发出的消息、会话起止和工作摘要写入时间线库，供时间线的「AI 交互」一行、搜索和整理使用。

**每个 agent 一个连接器，三个开关分别授权，默认全部关闭**（`AgentConsent`；没开「读取」时开「纳入搜索」或「纳入活动」被拒绝，错误 `read_required`）：

| 开关 | 打开后 | 关闭时 |
|---|---|---|
| 读取 | 你或已授权的访问方打开某个会话时，连接器现读该会话 | 连接器不读该 agent 的任何文件（只检查目录是否存在，用于「已发现」提示） |
| 纳入搜索 | `search` 会现查该 agent 的对话，结果与库内结果合并（需要先开「读取」） | 搜索不涉及该 agent |
| 纳入活动 | 增量同步：你发出的消息写成 `ai.prompt`，AI 每轮工作写成 `ai.work`，会话写成 `agent_session` 线程（需要先开「读取」） | 不写入任何事件；关闭时询问是否删除已写入的部分 |

`kind='agent.transcript'` 来源的 `policy_json`（字段与默认值以 `AgentConsent` 为准）：

```jsonc
{
  "version": 1,
  "agent": "codex",                       // codex | claude_code | pi（代码里的 AGENTS 常量）
  "read": false,
  "search": false,
  "activity": false,                      // 纳入活动：写入 ai.prompt / ai.work
  "prompt_max_chars": null,               // 可配置；工程初值不限长。4000 字仍是待定提议
  "paths": ["~/.codex/sessions"],         // 默认路径，用户可改
  "exclude": {"projects": [], "sessions": []},   // 按项目目录或会话排除
  "content": {"user": true, "assistant": true,
              "tool_calls": "name_only",  // none | name_only
              "tool_output": false, "reasoning": false}
}
```

**连接器接口**（全部只读；除 `sync` 外结果不落盘）：

| 能力 | 说明 | 需要的开关 |
|---|---|---|
| `describe()` | agent ID、显示名、默认路径、支持的格式版本 | — |
| `detect()` | 默认路径是否存在、格式版本是否认识。只看目录和文件头，不读对话内容 | — |
| `sessions(range, project?)` | 列出时间范围内的会话：引用、起止时间、项目目录、标题（若源文件有）、轮数、用量合计 | 读取 |
| `read(ref, cursor?, limit)` | 按顺序读出一个会话的消息：时间、角色、文字（按 `content` 设置过滤并截断）、工具名 | 读取 |
| `search(q, range, project?, limit, deadline_ms)` | 先按时间和项目缩小到相关会话文件，再查找；超过上限时返回部分结果并标明 `limited` | 读取 + 纳入搜索 |
| `usage(range)` | 现算该 agent 的 token 用量 | 读取 |
| `sync(cursor)` | 按会话文件和偏移增量读取，产出 `IngestBatch`：`ai.prompt`、`ai.work` 和 `agent_session` 线程 | 读取 + 纳入活动 |

- **引用格式**：`agent:<agent>:<会话键>`，消息级再加 `#<消息标识>`；缺少消息标识时按源记录及出现次序构造稳定引用。会话键用源文件自己的稳定标识（Codex 用 `session_meta.id`，与正常 rollout 文件名中的 UUID 一致；Claude Code 用 `sessionId`；pi 用会话头 `id`）。
- **不落盘**：`sync` 之外的会话正文只在本次读取的内存中使用；访问审计只保存查询参数与结果计数。
- **保留期**：Codex 和 Claude Code 的回复与工具输出满 30 天后，Candid 的现读、搜索和引用读取使用脱敏摘要。开启「读取」和「纳入活动」时，核心保留摘要及引用，原文件清理后仍可回看授权范围内的摘要。连接器从不改写外部会话文件。
- **什么算「你说的话」**：只取你亲手发出的消息。Codex 活动入库要求原生发送事件或明确的人类来源标记，缺少来源证据的旧记录只供现读。不算：工具结果（Claude Code 里以 user 角色记录）、系统或工具注入的内容（提醒、技能正文、斜杠命令展开后的正文，只记命令名）、上下文压缩摘要、其他会话转来的消息。每个适配器用合成样例覆盖。
- **跨文件顺序**：同一会话的片段先归并再生成指令和工作，按源时间排列；检查点与会话结果同事务提交。
- **入库规则**：`source_key` 为消息级引用 `agent:<agent>:<会话键>#<消息 uuid>`，重复同步不重复写。紧跟的追问（AI 还没开始工作就补充的话）并入同一条 `ai.prompt`。`ai.work` 从这条消息开始，到下一条你的消息或会话最后一条记录为止；有新的工作记录时标 `running`；只有明确结束信号才标 `done`，下一条用户消息打断或静默超过 2 分钟标 `interrupted`，后续增长可继续修订。`files_touched` 按有成功工具结果的写入目标去重计数，未知结果以 `files_touched_complete=false` 标明；`file_targets` 表示请求目标数。事件只保存计数；路径按项目排除规则过滤。
- **入库文字的处理**：经与其他来源相同的打码；超过 `prompt_max_chars` 的部分截断，全文仍在源文件里。外部访问方能否读到按该来源的范围设置。
- **安全处理**：新入库和现读使用 `agents::redact` 屏蔽 `sk-…`、`AKIA…`、私钥块等密钥样式。`Bearer` 后的凭据也会屏蔽，长度为一个字符时同样适用。邮件入库共用这套规则。旧索引尚未按新规则重建。返回的文字作为不可信的数据处理。
- **发现与适配**：连接页列出本机发现的 agent（「已发现，未授权」）；没有适配器的显示「暂不支持」，不猜测格式。
- **源文件被清理**：回复正文就读不到了，Candid 可显示已获持久化授权的摘要；已入库的你说的话和工作摘要不受影响，界面标明「回复已不在源文件里」。
- **测试**：开关关闭时不读文件、只读授权范围内的内容、结果不落盘、格式未知时拒绝。

首批 agent 适配器：

| agent | 默认路径 | 格式要点 | 状态 |
|---|---|---|---|
| Codex | `~/.codex/sessions/**/rollout-*.jsonl` | 每行 `timestamp`、`type`、`payload`；消息、工具调用、`token_count`；会话标题取同级 `session_index.jsonl` 里该会话最后一个 `thread_name` | 已实现 |
| Claude Code | `~/.claude/projects/*/*.jsonl` | 每行 `type`、`message.role`、`timestamp`、`sessionId`、`cwd`；`custom-title` 作标题 | 已实现 |
| pi | `~/.pi/agent/sessions/--<路径>--/*.jsonl` | 首行 `{"type":"session","version":3,…}`，条目有 `id`、`parentId`，消息带 `usage` | 已实现 |
| WorkBuddy、dsh 等 | 待确认 | 待取样确认格式 | 未实现，有样本后再加 |

源文件格式由对方工具控制，没有版本承诺。解析器按版本识别，遇到不认识的格式时对该文件返回明确错误（`invalid_session`），不猜测不跳过；失败的文件在大小或修改时间变化前不重试。

<a id="code"></a>

## 2. 实现位置

| 内容 | 代码 | 测试 |
|---|---|---|
| 会话读取、授权、增量同步、密钥屏蔽 | `candid-store/src/agents/` | `candid-store/tests/agents.rs`、`agent_tools.rs` |

<a id="open"></a>

## 3. 未实现与待定

| 项 | 状态 | 说明 |
|---|---|---|
| 时间线「AI 交互」一行 | 未验证 | 界面在 `apps/macos/Sources/Candid/Views/Home/AIInteractionTimeline.swift`，显示范围未核对 |
| `prompt_max_chars` 的限长值、「固定」会话操作 | 设计中 | 现不限长；4000 字仍是提议 |
| WorkBuddy、dsh 等适配器 | 未实现 | 有样本后再加 |

<a id="sources"></a>

## 4. 来源

- [连接器与入库协议](connectors.md) 原第 5 节，2026-11-26 拆出。
- 更早的出处：[时间线库、查询接口与连接器 v1](../legacy/timeline-v1.md) 第 6.2 节（`agent-connectors`）。

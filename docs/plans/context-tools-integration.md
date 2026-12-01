# 对外上下文接口接入

**状态**：部分实现。链路账、跨来源块和 v17 记忆读写已接通。生产交付物和运行目的地授权待 I2 接入。

**目标**：让 App、Pi 与获准的 MCP 和 CLI 使用同一份按身份裁剪的结果，旧查询继续接受原来的参数与引用。
**本批范围**：核心鉴权、审计、分页、v17 已发布对象的读写、确切出处与共用契约验收。
**完成后**：将已公开的行为并入[查询规格](../specs/query.md#query-api)、[契约清单](../contracts/README.md#list)和版本记录，并删除本页。

<a id="steps"></a>

## 步骤

| 步骤 | 状态 | 验收 |
|---|---|---|
| 请求及权限入口 | 已实现 | 本地请求把 `action` 作为操作名，工具调用由工具名选择操作。核心重读当前客户端范围，沿用访问日志。外部用户操作逐项检查 `scope.writes`，自述和改写正文在访问日志里脱敏。本人的读者档只接受核心的内部注册。 |
| 合成结果和兼容验收 | 已实现 | [夹具](../../core/fixtures/context-tools/synthetic.json)用同一批结果对照三种身份。检查框架上限、混合出处、计数、翻页时缩小范围或撤权、删源、响应体积和单项写权限。旧版用实际查询检查 `day` 下钻、`person` 重名及翻页、`search` 和 `thread` 的现读引用。 |
| 共享入口 | 部分实现 | E1 合并后登记 App 的链路账入口，复用 `ledger` 查询与审计。测试覆盖本地入口拒绝外部和 Pi 令牌、回环拒绝该路径、与旧调用结果一致。跨来源块已接入 App、Pi、MCP、CLI，使用同一个当前授权投影。其余操作等真实投影。 |
| 真实投影 | 部分实现 | I1a 块和 I1b v17 已发布事、认识及冷启动使用核心权限投影。I2 交付投影和运行身份待接入。 |

<a id="implementation"></a>

## 实现取值

- 复用已有游标编码，绑定操作、查询、客户端和读者档。续页定位在上一页最后实际返回的排序值和 ID，避免更早的结果撤权或删除后错过后续结果。查询参数由实际投影补齐默认值，再绑定游标。每页按当前授权过滤，发布水位仅固定可进入该次分页的版本。
- 共用鉴权要求正文和派生内容权限。页内裁剪由投影携带游标完成；核心在所有读取返回前执行访问方的字节上限。合成条目使用实际入库事件作为底层出处，沿用现有的 SQL 范围和原文过滤检查。
- 同一个名字的写权限只授权该项操作。目标是否当前可读、是否还能更改及是否允许扩大读者范围，由真实写入在提交时一起校验。Pi 的本机档需由受信运行入口验证实际模型目的地；MCP、CLI 和 App 请求体都无法声明自己的读者档。

<a id="wire-checks"></a>

## 共用契约验收

Rust 核心的 `context_tools::wire_tests` 和 Swift 的 `ContextWireContract` 都读同一份[合成样例](../../core/fixtures/context-tools/app-wire.json)。Swift 用实际 `CandidClient` 类型编码请求、解码结果，Rust 检查核心操作解析和响应序列化。链路账与 App 缺口共用同一 Rust 类型。

```bash
cargo test --manifest-path core/Cargo.toml -p candid-store --lib context_tools
apps/macos/script/test.sh --context-wire
```

在 I3 与 I4 尚未合入同一工作树时，给 Swift 命令传入环境变量 `CANDID_CONTEXT_APP_PACKAGE`，值为 I3 工作树中的 `apps/macos` 绝对路径。这使独立验收使用 I3 的实际客户端。答题请求先校验正整数版本和非空选项编号，核心事务接口见[情境选择题交接](#context-questions)。

<a id="v17-interface"></a>

## v17 实际接口

App 使用 `POST /local/context`，请求平铺 `action` 与参数。MCP/CLI 以工具名选择同一个操作，Pi 运行内使用对应读工具。时间为 Unix 毫秒。

| 操作 | 请求与响应 |
|---|---|
| `work_threads` | 可选 `state`、`limit`、`cursor`。返回按最近活动排序的摘要页。 |
| `work_thread` | 按 `id` 返回一件事、段落及已关联的块。块仍在读取时，`main` 为空。查不到可读的事返回 404。 |
| `about_me` | 可选 `entries`、`level`（`line`、`paragraph`、`evidence`）、`limit`、`cursor`。报告当前有效读者档和发布版本。认识的配方、场景和深度选择待数据层提供对应元数据。 |
| `coldstart` | 无参数。只返回当前范围内各来源的计数与阶段。未开始时返回 `not_started`。 |
| `context_reference` | 原样传 `id`、`kind`、整数 `revision`、可选 `revision_fingerprint` 和有类型的 `span`。有可读的确切修订时返回 `available`、来源、毫秒时间、可读摘录和可选跟进出处。找不到确切修订或当前无权时统一返回 `{"status":"unavailable","reason":"reference_unavailable"}`。 |
| `note`、`deny`、`correct` | 写入 v17 自述层，返回登记的 `id`。带目标的自述在事务内核对当前可见性。纠正在本人档钉住，否认撤下对象。 |
| `undo`、`audience` | 按 `change_note` 撤回仍可撤的对象修订，返回 `restored`；按 `target`、`level` 调整读者档，返回 `ok`。 |

列表默认 50 条，最多 200 条。首读将发布变更的水位写入游标，续页仍只看当前可读版本。页之后的新版本留给重新读取，已撤权的对象立即从续页和计数消失。外部默认只读。App 登记访问方时可通过 `POST /local/clients` 的可选 `context_writes` 明确授予其中的操作。用户反馈逐项检查指定写权限和目标的当前可见性，Pi 以外部读者档读取，直到有可信的本机推理授权。写反馈时沿用访问日志，日志记录操作与结果，正文脱敏。

新版确切引用只打开当前保留且复验通过的来源、观察或本人自述。音频片段可以定位至指定时间，只有指向整个转写段时才返回全文摘录。旧 `evidence`、`records`、`get_event` 继续接受旧参数。I3 可用 `ContextRead.reference(ref)` 和 `ContextReferenceResult.status` 接入依据展开，`unavailable` 走原有来源不可用状态。旧整数解码器仍可消费 `revision`。

<a id="context-questions"></a>

## 情境选择题交接

核心实现位于 [questions.rs](../../core/crates/candid-store/src/memory_store/questions.rs)。I2 使用以下接口：

| 调用 | 接入位置 |
|---|---|
| `take_context_question_on_expand(client, current)` → `Result<Option<ContextQuestionView>>` | 仅在认证为 App 的展开事件发生、且首屏已决定可展示选择题时调用。返回可直接加入 `attention.items` 的一条题目。成功取出即计入七天额度，同一场合只发一次。常规提示读取沿用原入口。 |
| `answer_context_question(client, &ContextAnswer, current)` → `Result<ContextQuestionOutcome>` | 外层从 `ContextRequest::answer()` 取经校验的请求并沿用访问审计，核心在同一事务内重读并提交。成功返回 `{"status":"answered","id":"…"}` 或 `{"status":"skipped"}`。题目已撤销、过期、处理过或查不到时返回 `question_unavailable`。 |

`current` 是同步的 SQLite 只读函数，签名为 `FnOnce(&TimelineStore) -> Result<Option<ContextQuestion>>`。两处使用同一条确定性规则。提交时按请求的问题 ID 重找当前场合。候选携带场合的稳定 ID、正整数版本、固定截止时间、读者档、当前可读的 v17 对象修订，以及由规则给出的选项。各选项使用稳定 ID，并提供「都不是」和「跳过」。只有明确选择写成自述时才记入规则给出的陈述。候选在数据库中仅留指纹和领取回执，回执记录问题版本、选择和自述 ID。该状态沿用现有工作流元数据。

App 的正式答题入口已接事务。当前没有真实候选，打开悬浮球只显示有效提示。现有模型 `waiting_authorization` 依赖具体来源与供应方的权限批准，不能由一条自述解除。冷启动的 `needs_user_action` 只表明需要处理，未给出可转为自述的确定选项。合成套件发布实际 v17 观察来验收核心权限和事务。

<a id="seam-issues"></a>

## 剩余接缝

- App 已接入今天、此刻、未结承诺、协作说明、提示与免打扰。选择题的真实触发规则见[情境选择题交接](#context-questions)。
- 外部客户端的未结承诺投影、人物关系展开、跨类型检索与读取配方仍待接入，沿用原有条目、人物与检索工具的契约。

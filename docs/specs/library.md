# 资料库

**中文** · [English](library.en.md)

**状态**：已实现。卡片字段、转写状态和会议结论由核心给出，Mac App 的资料页按[样张 C](../design/mockups/library.html)展示；「加到提醒」和导出音频未实现。

本文规定资料页（回看里的录音和文件）每张卡和一条录音的详情给用户看什么、这些话由谁整理。不规定录音怎样转写（见[语音](speech.md)），不规定条目怎样抽取（见[人物与条目](people-items.md#item-extract)）。

<a id="rules"></a>

## 1. 原则

- **一个录音一张卡**，文件（截图、导入的图片）也一张卡。
- 空资料库显示一处说明和「导入文件」。有第一张卡或待保存截图时，再显示列表和详情。
- **卡上的每句话由核心整理好**：App 只排版，不读转写、作业或条目行来拼卡片。
- **卡上只放用户能做的事**：打开转写、现在转、再转一次；改名、删除在详情的标题行和「⋯」里，也在右键菜单里。
- 不上屏：来源与处理状态等技术字段、待入库分组、刷新按钮、条数统计、采样率等文件信息、内部编号、文件扩展名。

<a id="cards"></a>

## 2. 资料卡

App 经本地通道请求 `POST /local/media {"action":"library","q"?,"limit"?}`，得到 `{"items":[卡…]}`，按时间从新到旧（`limit` 默认 200，最多 1000）。`q` 在名字、摘要、结论和转写里找（NFKC、小写）。`{"action":"item","id"}` 的回答另带同一张卡（`card` 字段），给详情用。

| 字段 | 内容 |
|---|---|
| `id`、`kind` | 资料编号；`recording` 或 `image` |
| `title` | 你起的名字；没有就用自动命名（[固定流程](workflows.md)的 `title` 步骤）；再没有就是「录音 · 13:08」「截图 · 10:58」或去掉扩展名的文件名 |
| `at`、`duration_seconds` | 发生时间（没有就用导入时间）；录音时长 |
| `meta` | 文件卡的一词说明：「截图」或「图片」 |
| `speakers` | 说话人，按说话时长从多到少：`name`（没认出的用模型给的标签）、`named`、`share`（占比 0–1） |
| `people` | 一句话：「我、林舟、周夏」「只有你」「一个人」「5 个人」；没有说话人时为空 |
| `transcript` | 转写状态，见[第 3 节](#transcript) |
| `facts` | 这场会的结论，见[第 4 节](#facts) |
| `facts_line` | 卡上的结论行：「定了 2 件 · 1 件交给你」「1 件交给别人」「2 件还没定」；什么都没有时为空 |
| `gist` | 一句摘要：有录音摘要时取第一行，否则取第一条结论；截图取读出文字的第一行。最多 60 字 |

听不到文字的来源（用户关了该来源的文字）不给结论和摘要。

<a id="transcript"></a>

## 3. 转写状态

`transcript` 是 `{"state","text","action"?,"progress"?,"remaining_seconds"?}`。状态按下面的顺序判断：

| `state` | `text` | `action` | 什么时候 |
|---|---|---|---|
| `done` | 已转写 / 没听到说话 | — | 转写完成 |
| `running` | 转写中 | — | 作业在跑；有进度时给 `progress`（0–1），进度过 5% 后按已用时间估 `remaining_seconds` |
| `needs_model` | 还没有语音模型 | `get_model` | 作业在等语音模型，或所选内置模型还没下载 |
| `waiting` | 插电后转写 / 等 Mac 凉下来再转写 / 后台处理设成了手动 | `run_now` | 作业等电源闸门 |
| `waiting` | 今天的模型用量到上限了，明天再转；语音模型暂时没有响应，稍后自动再试 | — | 等预算或模型恢复，用户做什么都没用 |
| `queued` | 排队转写 | — | 其他排队 |
| `failed` | 语音模型没能启动 / 语音模型处理不了这段录音 / 录音文件找不到了 / 上次没转成 | `transcribe` | 作业失败 |
| `idle` | 还没转写 | `transcribe` | 没有作业 |
| `none` | — | — | 文件卡；读出了文字的截图是 `done`「已读出文字」 |

`get_model` 在 App 里弹出「选一个语音模型」：三个内置模型（名字、擅长什么、下载量），选中后「下载并转写」——App 保存选择、开始下载（[语音](speech.md#download)），并给这条录音排一个转写作业；作业等模型下载校验完自动开始。下载中卡上显示下载进度。`run_now` 走 `/local/jobs` 的 `run_now`；`transcribe` 走 `recognize`。

<a id="facts"></a>

## 4. 会议结论

`facts` 是 `{"decided":[…],"todos":[…],"open":[…],"counts":{…}}`，来自[条目抽取](people-items.md#meeting-points)对这条录音的会议对话（`rec:<录音事件>`）：

- `decided`：会上定下的；`open`：提出但没定的。每条 `{"text","at_seconds"}`。
- `todos`：抽取出的、没被忽略且未取消的条目，`{"item_id","text","yours","done","at_seconds"}`，`yours` 表示要你做。
- `at_seconds` 是依据那句话在录音里的秒数（依据消息背后的转写片段的开始）。依据的话不在了（重新转写、删除），这条结论也不显示。
- 每类最多给 8 条；`counts` 是全部条数，结论行按它写。

<a id="detail"></a>

## 5. 一条录音的详情

从上到下：名字（点铅笔就地改名）、「在时间线中查看」、「⋯」（改名、在访达中显示、拷贝全部转写、重新转写、删除）；一行时间与时长；**结论三栏**（定下的、交给谁、还没定，只显示有内容的栏，每条前的时刻点一下从那里播放）；转写没好时一行状态和对应按钮；播放器（播放、当前时刻/总长、按说话人着色的波形、播放速度、每个说话人一条轨和占比、结论的时刻标记；点说话人名字可以「这是谁？」）；按说话人的转写，正在播放的那句高亮。文件卡的详情是名字和图片。

删除一条录音，同时删掉它的会议结论（`items.meeting/1:` 记录）。

<a id="code"></a>

## 6. 实现位置

| 部分 | 代码 | 测试 |
|---|---|---|
| 卡片、转写状态、结论 | `core/crates/candid-store/src/media_library.rs` | `candid-store/tests/media_library.rs` |
| 会议结论的写入 | `core/crates/candid-store/src/items.rs`（`op_meeting_point`） | 同上；`candid-service/tests/lifecycle.rs` |
| App 资料页 | `apps/macos/Sources/Candid/Views/MediaWorkspaceView.swift`、`Views/Library/` | `Tests/DesktopSessionTests/LibraryCardTests.swift` |

<a id="open"></a>

## 7. 未实现与待定

| 项 | 状态 | 说明 |
|---|---|---|
| 「加到提醒」 | 未实现 | 样张里交给你的待办旁有这个按钮；条目确认写入提醒事项的通路还没接到资料页 |
| 导出音频 | 未实现 | 「⋯」里暂无；可以「在访达中显示」 |
| 详情里的会议应用名 | 未实现 | 样张的时间行带「腾讯会议」，核心还没有把录音和当时的会议应用连起来 |
| 搜索结果 | 未实现 | 回看里搜索的结果目前只在资料卡范围内找 |

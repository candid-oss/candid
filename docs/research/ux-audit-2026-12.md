# 体验审查：真实资料库副本上的每个界面

**状态**：已完成（2026-12-02）。未采用：作为[体验重整](../archive/experience-reset.md)样张与界面落地的输入，尚无规格采用。

**问题**：按[体验重整第 1 节的标准](../archive/experience-reset.md#standard)和[第 3 节各界面的意图](../archive/experience-reset.md#surfaces)，现在装到主人电脑上的这一版，每个界面第一眼给人看什么、用户想看什么、差在哪、原因在代码还是数据、是主人要选的设计还是缺陷？

**方法**：

- 分支 `claude/ux-audit-f14b59`（基于 6aea1d7），`apps/macos/script/build_and_run.sh --build-only` 构建（见下文阻断问题 1）。
- `scripts/smoke_real_copy.sh --keep`：真实资料库只读备份成副本（5.4 GB），独立核心、独立运行目录、单独 bundle ID 的 QA 实例；后台处理档位改为「手动」，不调模型。
- 在保留的副本上再起一次核心和 App（加 `--floating-ball`），用 QA 命令补拍其余界面；悬浮球的录音中、语音输入几种状态 App 只在合成数据上预览，另起一个 `--mock` 实例拍。
- 新增两条只在 QA 下生效的命令：`callshot NAME`（会议录音提醒，应用名用占位）、`media audio|image`（资料页选中最新的录音或图片）。见 `apps/macos/Sources/Candid/QASnapshot.swift`、`CandidApp.swift` 的 `callPromptSnapshot`、`Views/MediaWorkspaceView.swift`。
- 对照每张截图读对应代码，找出文字和状态从哪来。

**截图位置**（含真实内容，只在本机，不进仓库）：

- 冒烟：`~/CandidLab/ux-audit-2026-12-02/smoke/`（`report.md` 是主链计数）
- 补拍：`~/CandidLab/ux-audit-2026-12-02/shots/`（`mock-` 开头的是合成数据）

**截图和主人实际所见的差别**（读结论时要扣除）：

- QA 实例用临时用户目录：悬浮球、截图开关等偏好是默认值；读不到钥匙串，需要密钥的模型服务算「未连接」，所以各页的「尚未配置模型」主人那里可能不出现，取而代之的是「整理没在运行：截图摘录等 4 项是关的」（见今天、关于我）。
- 档位被改成「手动」，所以今天页写「等待手动处理」；主人那里是默认「省电」。
- 设置页的「拉高窗口」受屏幕高度限制，AI 页最底部「后台处理」一节没拍全。
- 菜单栏图标没有拍真实菜单栏；它和悬浮球用同一个图形（`CandidMark.menuBarImage`），以悬浮球截图代替。

## 观察与数据

### 0. 先修的三件事（不修，其他会话的截图和验收都不可信）

| # | 现象 | 原因 | 类型 |
|---|---|---|---|
| B1 | 集成线编译不过：`cargo build` 报找不到 `today_glance` 模块；构建脚本仍以 0 退出，App 包可能带着旧核心 | 提交 a15a17c 在 `core/crates/candid-store/src/query/mod.rs` 声明了 `mod today_glance;`，但文件从未提交；只以未跟踪文件存在于 release-recovery 工作区。main、`claude/data-extraction` 和所有从 6aea1d7 切出的分支都缺 | 缺陷（集成） |
| B2 | 副本核心启动时以可写方式打开**真实** Hub 目录里的 `vault/media_timeline/service.sqlite` 并加排他锁 | `media_migrations.origin` 存的是真实 Hub 的绝对路径；`prepare_media` → `migrate_media`（`core/crates/candid-store/src/media.rs`）对每个 origin 都去拿锁。真实 App 在跑时拿不到锁；不在跑时副本会锁住真实目录里的文件 | 缺陷（违反「只读真实库」；冒烟脚本和 candid-lab 都受影响） |
| B3 | 副本上资料页整页报「输入无效：旧库迁移未完成，请完成核对后重试」、0 条；今天、回看、关于我、设置顶部一直挂着「资料搜索暂不可用，可重试」 | B2 拿锁失败 → 写入 `store_meta` 的 `media.migration.pending` → `media_command` 对除迁移外的一切请求报错。审查时在自己的副本里清掉这两项后资料页恢复（12 条），报错条也随之消失 | 缺陷；同时说明一处迁移失败会让整个资料库和全局搜索失效，用户看到的是一句无法操作的技术话 |

### 1. 菜单栏图标

- **第一眼**：一个开口的 c 加一个点。点是珊瑚色（在记录或在录音）、灰色（暂停）、空心圈（有问题）。录音时图标右边多一个时长。
- **用户想要**：在记录 / 在录音（带时长）/ 暂停 / 有问题，四种一眼分清。
- **问题**：
  - 屏幕在记录和麦克风在录音是同一个珊瑚点，只靠右边有没有时长区分。`CandidMark.state`。设计选择。
  - 在记录但有权限问题时显示空心圈，看不出还在记录。`CandidMark.state` 里 `recordingScreen && !alerting` 的判断。缺陷（状态互相遮盖）。

### 2. 菜单栏面板

截图：`shots/menu-panel.png`，`shots/mock-menu-recording-audio.png`

- **第一眼**：一行「● 已暂停」，下面两个按钮「开始记录」「打开 Candid」。没有别的。
- **用户想要**（[3.3](../archive/experience-reset.md#menubar)）：状态一句话（记录中 · 整理到几点）、录音 / 截图 / 记一笔 / 暂停四个动作、接下来一件事、最近一段的主线。
- **问题**：
  - 只剩记录开关和打开窗口；录音、截图、记一笔都不在。`Views/Home/MenuBarPanel.swift` 的 `MenuBarPanel.body` 只有这两颗按钮。设计（主人已提过，样张会话出版本）。
  - 状态行只有「正在记录 / 已暂停 / 正在录音」，没有整理进度。核心没有给菜单栏的「人话状态」接口，`statusLine` 在 Swift 里拼。前后端一致性问题，需核心提供。
  - 录音中状态行是「已暂停，正在录音」这类组合，用户会疑惑到底在不在录。`statusLine` 的拼法。缺陷（文案）。

### 3. 悬浮球

截图：`shots/ball-idle.png`、`ball-open.png`、`ball-open-hint.png`、`ball-settings.png`；合成数据 `shots/mock-ball-*.png`

**静止的球**

- **第一眼**：和菜单栏同一个 c 标，圆角方块底。录屏幕和录音时一样是珊瑚点，没有时长环、没有红点。
- **用户想要**（[3.2](../archive/experience-reset.md#ball)）：球即状态，录音时有时长环；在听时有声波；会议开始时球旁轻提示。
- **问题**：
  - 录音和记录长得一样，没有时长。`FloatingBall.swift` 的 `FloatingBallView` 只画 `CandidMark` 图形。设计（样张）。
  - 语音识别中球变成系统转圈（`mock-ball-voice-recognizing.png`）。`FloatingBallView` 在 `.transcribing` 时用 `ProgressView`。这是主人说的「莫名转圈」之一。设计。
  - **悬浮球默认不显示**：设置 → 通用里「显示悬浮球」默认关（`Views/Home/SettingsDetailPages.swift` 的 `@AppStorage(FloatingPreferences.ballKey) ... = false`）。新用户根本见不到它。等主人决定。

**点开的面板**（真实副本，暂停状态）

- **第一眼**：顶行「‖ 已暂停　开始记录　…　×」；一个「问 Candid…」输入框加话筒；一行「尚未配置模型　设置模型」；一行折叠的「› 提示」，点开是「暂无提示」。
- **用户想要**：最上面输入框（打字或按住说话），下面录音 / 截图 / 记一笔三个动作，再下面最多一条「接下来」；没有记录开关、转圈和说明文字。
- **问题**：
  - 顶行是记录开关。`FloatingPanelView.header` 里的 `QuietButton(title: 开始记录/暂停记录)`。录音时顶行变成「正在录音　开始记录」（`mock-ball-open-recording.png`），录音和屏幕记录两个概念挤在一行，用户分不清按钮管哪个。设计（[3.2](../archive/experience-reset.md#ball) 已定去掉）。
  - 「提示」折叠行没有内容时也在，点开只有「暂无提示」。`Views/Context/ContextFloatingView.swift` 的 `ContextFloatingView` 无条件放 `DisclosureRow(L("提示"))`，内容来自 `ContextAttentionView` 读 `.attention`。缺陷（空内容不该占行）。
  - 面板一打开先转圈：`ContextFloatingView` 在 `.now` 读取期间显示 `ProgressView`；问答进行中 `answer()` 里也是转圈加「正在想…」。截图在加载完后拍，没留下转圈，但代码路径确定。设计 + 缺陷。
  - 录音、截图、记一笔藏在「…」菜单里（`FloatingPanelView.actions`），截图根本不在菜单里。设计。
  - 有数据时（合成样例）面板显示「当前这件事」和一条待办（标为完成 / 放弃 / 查看依据），信息量是对的方向，但和 [3.2](../archive/experience-reset.md#ball) 的「最多一条接下来」相比按钮过多。设计。

**悬浮球设置**（面板里「…」→ 悬浮球设置）

- 语音输入的「识别引擎」「云端来源」在这里单独选，现在会用「macOS 系统识别」。`FloatingSettings.swift`。[第 4 节](../archive/experience-reset.md#voice)要求转写模型只在设置 → AI 出现一次，这里是第二处。旧路径，等语音会话收口。

**语音输入**

- 在听：球变声波，面板输入框变「正在听」加实时文字、停止键（`mock-ball-voice-listening.png`）。方向对。
- 失败：红字「按住久一点再说」加「知道了」（`mock-ball-voice-failed.png`）。可以接受。

### 4. 会议录音建议

截图：`shots/call-prompt.png`（新增 `callshot` 渲染，应用名为占位）

- **第一眼**：屏幕右上角一个带标题栏的独立小窗「Candid · 通话录音」：「某应用 正在使用麦克风」「开始后录制所有系统声音和麦克风。请先告知通话参与者。」「通话结束后自动停止录音」，按钮「本次忽略」「开始内录」。
- **用户想要**：球旁轻轻弹出「录这场会？」，点一下开始。
- **问题**：
  - 独立窗口，和悬浮球割裂。`Recording/CallRecordingReminder.swift` 的 `CallRecordingReminder.show` 新建 `NSPanel`（`.titled`）放在屏幕右上。设计（主人已提，样张）。
  - 「开始内录」是行话。`CallRecordingPrompt`。缺陷（文案）。
  - 触发范围包含所有浏览器（Chrome、Safari、Edge、Firefox、Arc、Brave 等，`CallAudioProcess.prefixes`）：任何网页用麦克风都会弹。只有「本次忽略」，没有「这个应用别再问」。等主人决定。

### 5. 今天

截图：`smoke/today.png`、`smoke/today-minimum.png`

- **第一眼**：日期和前后箭头；一行「尚未配置模型　设置模型」；一句大字「在电脑前 X 小时 Y 分，大半在 A 和 B。」；两个数字（在电脑前、次问 AI）；一张「今天的几段」卡片，13 行；右栏「日程：今天没有日程 · 接入日历」「等你处理：没有等你处理的事」；底部一个对话输入框。
- **用户想要**（[3.4](../archive/experience-reset.md#today)、[release-recovery 3.7](../design/timeline.md#layout-candidates)）：主人选定的**横向时间线**，整理后的段名与主线；机制行不上屏。
- **问题**：
  - 不是选定的横向时间线，是两栏「今天」加对话。`Views/Home/AIHomeView.swift` 嵌 `Views/Context/ContextTodayView.swift`（注释写的是 direction B，today-home 样张）。时间线在「回看」里。设计已定，未落地（今天时间线会话在做）。
  - 13 行里 4 行的标题是来源种类「屏幕」「AI 会话」，下面没有任何说明；有两对行起始时刻相同（同一分钟一行应用名、一行「屏幕」）。原因：`ContextTodayView.blockRows` 在 Swift 里拼标题——`block.main ?? block.label ?? 来源种类`；核心 `day_blocks` 在同一时段按来源各出一个块，没有整理名时界面只能写来源种类，相邻同名才合并，异名同时刻不合并。违反[第 1 节](../archive/experience-reset.md#standard)「前后端一致」：段名应由核心整理好。缺陷。
  - 多数行标题是应用名，副行又以同一应用名开头（「A · A 47 分钟」），一行信息重复。同上，`blockRows` + `appLine`。缺陷。
  - 列表最底下一行是前一天夜里开始、跨过午夜的块，只写时刻不写日期，看起来像今天的 23 点。`blockRows` 按开始时间排序后倒序，不标跨日。缺陷。
  - 「还没整理成活动：等待手动处理　改为随时整理」是机制行；在主人那里会是「省电」档的说法。`ContextTodayView.activityBlocks` 的 `organizingNote`。设计（[3.4](../archive/experience-reset.md#today) 要求机制行不上屏，改成顶栏「整理到几点」）。
  - 卡在哪没说清：核心今天返回 20 个活动块、0 条变化、0 条进行中的事；整理层四个功能（截图摘录、活动块概括、人物判断、条目抽取）在这个库上是关的，屏幕概括作业取消了 954 次（953 次原因是功能关闭）。可页面只显示「尚未配置模型」，因为 `readingSurface` 里 `modelConfigured == false` 的分支会把 `OrganizationStatusRow`（能说「4 项是关的 → 打开」的那一行）挡掉。缺陷（两个原因只显示一个，且在主人机器上可能显示另一个）。
  - 旧路径：`HomeRootView.todayContext` 传 `currentDayFallback: AITodayColumn(...)`，`ContextTodayView.partialDay` 在核心还没发布 today 时先显示旧今天栏；`AIHomeView` 在没有 `todayContext` 时整页退回旧 `header + AITodayColumn`。正是[第 1 节第 4 条](../archive/experience-reset.md#standard)点名的「先闪旧页」。旧路径，删。
  - 「今天」查询在副本核心上 4.1 秒才返回（38.8 KB）。数据层性能，记一笔。

### 6. 关于我

截图：`smoke/about-me.png`；合成数据 `shots/mock-about-me.png`

- **第一眼**：标题「关于我」，右上「记一笔」；「尚未配置模型　设置模型」；一行灰字「还没有认识条目」。其余整页空白。
- **用户想要**（[3.4](../archive/experience-reset.md#today)）：有出处的认识按主题分组；没有时说清卡在哪，例如「正在认识你：已读 2 天中的 1 天」。
- **问题**：
  - 空白，不说为什么。数据：记忆相关 13 张表全部 0 行；冷启动状态 `not_started`；条目表 0 行，人物提及 0 行。`ContextAboutView.content` 在 `modelConfigured == false` 时直接写「还没有认识条目」，`ContextHistoryProgress` 对 `notStarted` 什么也不画（`EmptyView`）。缺陷 + 冷启动会话的范围。
  - 分组按条目 id 的首字母（`Dictionary(grouping:) { $0.id.prefix(1) }`，`group == "A"` 才展开），不是按主题。合成数据下只有一条「在做什么」，旁边写来源「我的本机 AI」。缺陷（分组靠内部编号）。
  - 两套「关于我」：通道没连上时 `HomeRootView.aboutMe` 用 `AboutMePlaceholder`（加载中就是一个转圈），连上后用 `ContextAboutView`。旧路径。

### 7. 回看（时间线）

截图：`smoke/review.png`、`shots/review.png`、`shots/review-after-lib.png`

- **第一眼**（加载完）：日期、一行「记录 X 小时 Y 分 · N 个应用」，右上「片段 / 节律」「资料」「导入」；左侧当前一段的应用和时段、「2 段有截图 · 中途切换 1 次」；中间一张大截图；底部 3 小时视图的四条轨（屏幕、截图、AI、录音）、播放键和 60×。
- **加载前 3 至 4 秒**：「还没有记录」加一个大的「开始记录」按钮和转圈（`review-after-lib.png`，加载稳定检测也被它骗过）。
- **问题**：
  - 加载中显示空状态「还没有记录」+「开始记录」。`Views/Home/TimelineHomeView.swift` 的标题行在 `scene.isEmpty` 时写「还没有记录」，`scene` 在第一次构建前就是空的。缺陷。
  - 同一天的在电脑前时长，回看和今天两页差 28 分钟（各自算：回看用 `scene.recordedSeconds`，今天用核心 `glance.screenSeconds`）。缺陷（同一个数两处算）。
  - 中间大截图上下各留出约三分之一屏空白，详情区占比小。设计（时间线会话按 [3.7 尺寸规则](../design/timeline.md#timeline-sizes)重做）。
  - 资料库入口只有右上一个「资料」小按钮。设计（[3.5](../archive/experience-reset.md#library)）。

### 8. 资料库与一段录音的详情

截图：`shots/library.png`、`library-audio.png`、`library-image.png`（B3 修正后重拍）；`smoke` 里没有这一页

- **第一眼**：大标题「资料 12 条」，搜索框、蓝色「导入」、刷新；左列按天分组，11 条录音、1 张框选截图。8 条录音的名字都是「Mac 录音.wav」，副行「时刻 · 系统声音与麦克风 · 已识别 / 识别失败」。右侧选中录音：名字、来源和时间、「在时间线中查看」、「编辑标题与备注」、播放键、一条波形、「转写　处理未完成：本机模型离线或超时，请重试」、四个按钮「重新转写」「重新转写并区分说话人」「AI 重命名」（灰）「总结」（灰），红字「删除这条资料…」，下面大片空白。
- **用户想要**（[3.5](../archive/experience-reset.md#library)）：一个录音一张卡：自动起的名字、时长、几个人、一句摘要、转写状态；卡上只有播放、看转写、改名、删除；转写没开时一个「打开转写」带到语音下载。
- **问题**：
  - 名字是写死的。核心 `media.rs` 合成录音条目时 `item["filename"] = "Mac 录音.wav"`；自动命名作业 `workflow.title` 最后一次完成在 11-23，之后没跑过（整理功能关 + 语音服务不在）。缺陷 + 语音会话（自动命名）。
  - 列表看不到时长、人数、摘要，只看到来源和「已识别 / 识别失败」。`MediaWorkspaceView.list` 的 `row` 只有标题和一行 detail。设计（样张）。
  - 一段录音由多个分段拼成：副本里 9 段录音共 59 个分段，最多一段 25 个、两段各 12 个。列表已按 `recording_id` 合成一条，但转写里的说话人被改成「录音段N · 原标签」（`media.rs` 里 `format!("录音段{} · {}", ...)`），待入库的分段在列表单独成行，标题「Mac 录音 某时刻」、详情写「XX.X 秒 · 已保存」（`Recording/MediaWorkspaceRecording.swift` 的 `recordingLabel`）。根因是 `SegmentedRecordingWriter` 按时长切段（文件名带「第N段.wav」）。语音会话（单文件录音）。
  - 转写失败只给一句「本机模型离线或超时，请重试」，按钮却是「重新转写」——重试不会成功，因为外挂语音服务（127.0.0.1:8767）没在跑；没有「打开转写 / 下载语音模型」的出路。`Recording/RecordingProcessing.swift` 的 `RecordingProcessingView`。作业账：`speech.recording` 失败 3 次，其中 2 次就是这个原因。语音会话。
  - 灰掉的「AI 重命名」「总结」在卡上占位但点不了，用户不知道为什么灰。`RecordingProcessingView` 的 `aiAction`。缺陷（不能操作的按钮不上屏）。
  - 「编辑标题与备注」「在时间线中查看」「删除这条资料…」三种不同样式的按钮散在不同位置；蓝色实心「导入」和全局中性色主题不一致。设计（样张）。
  - 播放键旁要等预览转码完才显示时长；转写成功的录音才有逐句文字（截图里选中的是失败的那段）。
  - 图片详情：标题是带时间戳的文件名「框选截图 日期 时间.png」，下面一张图和删除。可接受，但名字同样没有整理。

### 9. 首次引导

截图：`shots/onboarding-capture.png`、`onboarding-ai.png`、`onboarding-history.png`

- **第一眼**：蒙在今天页上的三步弹窗：「记录什么」（档位 + 屏幕录制 / 辅助功能授权 + 允许读取文字和截图的应用）→「接上模型」（一个服务商下拉 + API 密钥 + 连接，或「暂时只记录」）→「让 Candid 认识你」（AI 会话、邮件、日历、项目文件夹 + 不想被记录的应用 + 开始记录）。
- **用户想要**（[第 5 节](../archive/experience-reset.md#cold-start)）：从最近几天的数据开始，一次处理完，看到进度和预计用量，很快看到第一版「关于我」。
- **问题**：
  - 同一组应用标签出现两次，含义相反：第 1 步是「允许读取的应用」，第 3 步是「不想被记录的应用」。`Views/Onboarding/OnboardingView.swift`。缺陷（用户不知道该在哪一步选）。
  - 第 2 步只给云端服务商加密钥，本机模型和自带语音下载都不在引导里。设计（语音会话、冷启动会话）。
  - 第 2 步写「可在『隐私与访问』接入 Codex / Claude Code」，这两项早已搬到「连接」页。缺陷（过期文案）。
  - 第 3 步叫「让 Candid 认识你」，但按下「开始记录」后没有进度、没有「先处理最近几天」、没有用量估计。冷启动会话。
  - 应用标签被截断（「Adobe Content…」），列表被裁掉一半且没有滚动提示。缺陷。

### 10. 设置

截图：`shots/settings-*.png`（子路由为 `settings-sub-*.png`）

| 页 | 第一眼 | 问题 | 原因 | 类型 |
|---|---|---|---|---|
| 通用 | 明暗、语言、风格三张卡、底色；7 个快捷键；悬浮球开关和唤起键；高级 | 每个快捷键旁一个「运行」按钮（在设置里运行截图、搜索没有意义）；7 个里 6 个是「关闭」；「截取允许的窗口」没有键位选择、「运行」常灰；悬浮球默认关 | `SettingsDetailPages.swift` 的 `GeneralSettingsPage`（`SecondaryButton(title: 运行)`） | 缺陷（不能有意义操作的按钮） |
| 记录 | 状态 + 开始记录；档位轻量 / 标准 / 全面；来源（屏幕开关、录音）；排除的应用；高级 | 档位「标准」写「并自动截图」，同一页的屏幕开关却是「截图已关闭」，两处说法矛盾 | 档位说明是固定文案，不跟随截图开关（`RecordSettingsPage`） | 缺陷 |
| 连接 | 数据来源 5 行；外部 AI 工具（本机地址加端口、命令行示例带参数）；一键接入；已授权；已撤销；令牌说明；高级 | 「http://127.0.0.1:端口」「candid search --q … --start -3d」是控制台文字；「已撤销 (2)」对普通用户无用 | `ConnectionsSettingsPage` | 设计（放高级） |
| AI | 本机 4 个服务（地址:端口、模型数、连不上 / 需要时启动）、在线 4 个；「用在哪」5 行下拉；整理与花费；后台处理 | 本机服务卡片显示 IP 和端口；「本机语音服务 127.0.0.1:8767」就是那个没在跑的外挂服务，「转写」行仍写「在这台电脑上运行」、不提示服务不在；子路由（模型、识别、人物、技能）都停在页顶，目标在折叠区或屏外 | `AIFunctionSettingsView`；路由只选页不滚动 | 缺陷 + 语音会话 |
| 隐私与访问 | 资料处理（按服务商「已授权 N 项」）；时间线与技能（8 个来源开关，全关）「各功能仍需单独允许」 | 两层授权并列在首屏，release-recovery [3.2](../records/release-recovery.md) 已定「选了云端模型就等于允许」、逐来源批准挪进高级，未落地；本机服务也出现在「授权」列表里 | `PrivacySettingsPage`、`AIDataPermissionsView` | 设计已定未落地 |
| 数据 | 时间线库状态（两条黄色警告）、事件 179,820、核对「1521 张截图的文件 hash 一致」、位置；备份与迁移；保存位置（临时目录长路径）；清理 | 「资料：数据根目录已被另一个服务占用」（即 B2 的锁冲突）和「AI 会话：部分文件格式不可读」只报不给出路；「AI +0 修订 1」「文件 hash」「采集设置与待写队列」是工程字段 | `StorageSettings` | 缺陷（警告无动作）+ 设计（工程字段进诊断） |
| 诊断 | 7 个折叠区 + 日志 | 健康检查列芯片型号、内存、逻辑核心数、显示器分辨率；计数「原始记录 143,336 / 截图 34,240」与数据页「事件 179,820 / 1521 张截图」对不上；链路账「缺口 100 处」，库里今天是 194 条；「组件与语音服务」里嵌着旧设备控制台的「设备」一节（服务地址 127.0.0.1:8766、合成样例开关、应用连接） | `DiagnosticsSettingsPage`；设备一节是 `ConsoleConnectionSettings`（旧 Hub 设备服务） | 旧路径 + 缺陷（数字不一致） |
| 关于 | 版本、许可证、源代码、首次使用引导、隐私说明、第三方许可 | 无明显问题 | — | — |

### 11. 还接着线的旧路径

| 旧路径 | 在哪 | 用户能不能碰到 |
|---|---|---|
| 旧今天栏 `AITodayColumn` 作后备 | `HomeRootView.todayContext` 的 `currentDayFallback`、`AIHomeView` 无 `todayContext` 时的分支 | 能：核心没发布 today 或通道没连上时 |
| 设备控制台 `ConsoleView` + `DeviceControlView` + 第二个录音库 `RecordingLibraryView` / `RecordingDetailView` | `HomePage.device`（`page device`，截图 `shots/old-device-page.png`：「设备服务未连接 http://127.0.0.1:8766」） | 主导航进不去；设置 → 诊断里嵌着它的连接设置 |
| `HomePage.connections`、`.library` | `HomeRootView.content` | 只有 QA 和内部跳转能进（`connections` 画的就是设置里的连接页） |
| 关于我占位页 `AboutMePlaceholder` | `HomeRootView.aboutMe` | 能：通道未就绪时整页转圈 |
| 悬浮球自己的语音引擎选择 | `FloatingSettings.swift` | 能，和 AI 页的「转写」是两处 |
| 分段录音与「待入库分段」 | `SegmentedRecordingWriter`、`MediaWorkspaceView` 的「本机已保存 · 待入库」区和 `SavedRecordingView` | 能 |
| 记录开关四处 | 顶栏 `CaptureControls`、悬浮球顶行、菜单栏面板、设置 → 记录 | 能；[3.2](../archive/experience-reset.md#ball) 定了只留菜单栏 |

### 12. 跨界面的问题

- **一个底层错误变成全局报错条**：B3 时，「资料搜索暂不可用，可重试」挂在今天、回看、关于我、设置每一页的顶部，点「重试」不会好。
- **同一个数多处各算**：在电脑前时长（今天 vs 回看）、截图张数（数据 vs 诊断）、缺口数（链路账 vs 库）。
- **加载中当空状态**：回看「还没有记录」、关于我「还没有认识条目」都在数据没到或没跑时出现，不区分「没有」和「还没算」。
- **工程字段上屏**：IP 和端口（AI、连接、诊断）、命令行参数、文件 hash、临时目录路径、`.wav` 扩展名、「录音段N」说话人标签。

## 结论

1. 先修 B1（补提交 `today_glance.rs`）和 B2 / B3（副本里改写或清掉 `media_migrations.origin`；迁移失败不该拦住整个资料库）。否则所有会话在副本上的截图都带着假报错。
2. 主人提的问题全部复现，并找到了代码出处：悬浮球的转圈、记录开关、空「提示」行；菜单栏只剩两颗按钮；会议建议是独立窗口；录音被切段且名字写死；关于我空白是因为记忆和整理从没在这个库上跑过，页面却只说「尚未配置模型」。
3. 「今天」现在不是主人选定的横向时间线；它的段名在 Swift 里用来源种类兜底，出现「屏幕」「AI 会话」这类机制标题。段名、主线、状态句应由核心整理好提供（[第 1 节第 3 条](../archive/experience-reset.md#standard)）。
4. 给样张会话：悬浮球（球即状态、去掉记录开关和空提示行、会议建议并入球旁）、菜单栏（状态句 + 四个动作 + 接下来一件事）、资料卡（名字 / 时长 / 人数 / 摘要 / 转写状态，去掉灰按钮）。
5. 给实现会话：删第 11 节的旧路径；修第 12 节的跨页问题；设置里的「运行」按钮、矛盾文案、子路由不滚动、过期文案。
6. 等主人决定：悬浮球默认显示还是隐藏；会议提醒是否包括浏览器、要不要「这个应用别再问」；「今天」改成时间线后「回看」还留不留、两者怎么分工；诊断页是否保留硬件信息；隐私页两层授权何时按 release-recovery 收进高级。

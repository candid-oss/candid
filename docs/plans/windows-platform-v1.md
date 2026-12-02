# Windows 界面与系统接入 v1

**状态**：设计中。A 部分（在 Mac 上清理 Mac 专属的设定、补契约、搭界面骨架）可以开工；B 部分（Windows 系统接入）等有 Windows 电脑再做。

**目标**：Windows 版能装、能用：托盘常驻，管住核心进程，采集前台应用、截图、窗口文字和录音，界面能看时间线、回看和设置。核心与 Mac 版共用，平台端只做界面和系统接入。
**不做**：Windows 上的本机语音推理（见 [Windows 本机语音 v1](windows-voice-v1.md)）；手机；不带界面的服务器版；系统「邮件」App、MailKit、小组件在 Windows 上的对应物；微软应用商店上架。
**完成后**：结论并入[架构总图](../architecture.md#platforms)、[查询接口](../specs/local-channel.md#local-channel)、[连接器与入库协议](../specs/connectors.md)、[数据位置与迁移](../data-migration.md)和[契约清单](../contracts/README.md)；新增 `apps/windows/README.md`；本文件删除。

依据：[ADR-024](../decisions/024-rust-core.md)（Rust 核心加各平台原生壳）、[架构总图的欠账](../architecture.md#debts)、[Voxt、VoxtMini 与 opencode 调研](../research/voice-and-platform-survey.md)；2026-12-02 主人定 Windows 界面优先考虑 Flutter，Avalonia 作为对照（[决定流水](../decisions/log.md)）。

<a id="summary"></a>

## 给主人看的一页

- **界面优先考虑 Flutter，Avalonia 作对照。** 两者都能在 Mac 上编译、运行和测试，agent 平时在 Mac 上就能开发 Windows 界面。Flutter 排在前面，是因为它一套界面能覆盖 Mac、Windows 和以后的手机，生态也大得多。如果以后决定全平台只写一套界面，它是唯一连手机也能覆盖的选项。
- **用对照来定，不靠猜。** 第一批三个页面用 Flutter 和 Avalonia 各做一遍，都在 Mac 上跑，和现在的 SwiftUI 版并排比较：主人看手感，再看内存、CPU 和功耗的数字。顺带回答另一个问题：Mac 版要不要也改用 Flutter（见[等主人决定](#decisions)）。
- **先在 Mac 上把地基打好。** 核心里有几处只能在 Mac 上跑的代码和设定（通信方式、目录、文件锁、线程优先级、代理、录音压缩、应用标识、敏感应用的默认清单）。App 里还有一些本该属于核心的设定和判断（截图的保留天数和空间上限、采样频率、应用黑白名单）。这些先清理，Windows 版就不用把它们再写一遍，Mac 版也更干净。
- **两端的约定写成带样例的契约。** App 和核心之间的每个接口都有样例文件，Mac 和 Windows 的测试解码同一批样例。谁改了接口没跟上，测试就失败。
- **Windows 系统接入留到有 Windows 电脑时做。** 那部分需要真机调试：截屏、读窗口文字、录系统声音、托盘、通知、开机启动、打包签名。

<a id="layers"></a>

## Windows 端的分层

放在 `apps/windows/`。以 Flutter 为准写，分四块；如果对照后选了 Avalonia，四块不变，只换语言（C#）：

| 块 | 内容 | 能否在 Mac 上测试 |
|---|---|---|
| `client` | 本地通道客户端（Windows 用命名管道，Mac 上开发时用 Unix 套接字）、核心进程管理、请求和回复的类型。纯 Dart 包 | 能。用 A6 的契约样例测试 |
| `state` | 页面的状态和交互逻辑，不引用界面框架。纯 Dart 包 | 能 |
| `platform` | 系统接入：采集、权限、托盘、通知、凭据、电源状态。只在 Windows 上编译，Mac 上用假实现 | 只能测假实现 |
| `app` | Flutter 页面和窗口 | 能。Flutter 的界面测试不开窗口，Mac 和 Linux 上都能跑 |

**系统接入用什么语言写（待定）：**

| 做法 | 好处 | 问题 |
|---|---|---|
| **Rust，经 FFI 给 Dart 调用（建议）** | 和核心同一种语言，仓库的工具和规则都现成；微软官方的 `windows` crate 覆盖 Windows 的全部系统接口 | 多一层 Dart 与 Rust 之间的绑定；这个 crate 必须不依赖核心的任何 crate，防止平台端绕过核心直接碰数据，用测试守住 |
| Flutter 官方插件方式，用 C++ 写 | Flutter 的标准做法 | C++ 的内存安全和构建成本高 |
| Dart 直接调系统库（`win32` 包） | 不用另一种语言 | 截屏、文字识别这类较新的系统接口用起来别扭 |

**共用而不是各写一份：**

- 文案沿用「中文作 key、补英文」的规则，Windows 端直接读 Mac 端那份 `Localizable.en.json`，不另起一套翻译文件（可行性未验证）。
- 颜色、间距、字号这类设计常量抽成一份数据文件，两端都从它生成，样式不会各自走样（未实现）。

规则和 Mac 版相同：页面和系统接入里不写业务逻辑，不碰数据库，不直接调模型，判断标准是「这段代码换个平台要不要重写」。

<a id="cleanup"></a>

## A 部分：在 Mac 上做的清理与准备

### A1. 核心在 Windows 上编译并通过测试

核心里只能在 Mac 上跑的地方，2026-12-02 盘点如下。统一收进一个平台模块，按操作系统分别实现：

| 现在 | 位置 | Windows 上 |
|---|---|---|
| App 与核心之间的 Unix 套接字，按用户 ID 校验对端 | `candid-service/src/local.rs` | 命名管道，只允许当前用户访问 |
| 运行目录、默认数据根目录写成 `~/Library/Application Support/Candid` | `endpoint.rs`、`candid-cli` 的帮助文字和 `migrate.rs` | `%LOCALAPPDATA%\Candid\`（资料库大，不放会漫游同步的 `%APPDATA%`） |
| 同一资料库只允许一个核心：`flock` | `candid-store/src/store.rs`、`migrate.rs` | Windows 的文件锁 |
| 文件权限 0600 | `endpoint.rs`、`ai_conversations.rs` 等 | 文件访问控制只给当前用户 |
| 后台线程低优先级（macOS QoS） | `candid-service/src/scheduling.rs` | 线程后台模式加效率模式（EcoQoS） |
| 读系统代理（CoreFoundation） | `candid-service/src/proxy.rs` | 读 Windows 的代理设置 |
| 监听文件变化、信号处理（kqueue） | `candid-cli/src/main.rs` | Windows 的对应接口 |
| 读 App 的偏好设置：调用 `/usr/bin/defaults` | `candid-cli/src/migrate.rs` | 迁移时由 Windows App 提供，或改成读核心自己的设置 |
| 录音压缩和切片：调用 `afconvert`；读时长：调用 `afinfo` | `audio_compaction.rs`、`audio_chunks.rs`、`media_projection.rs` | 见下 |
| 浏览器历史的路径只写了 Mac 的 | `candid-connectors/src/browser.rs` | 补 Windows 路径 |

**录音编码**是这里唯一要做技术选择的一项。建议：

- 格式不变，仍是 AAC（[数据模型](../specs/data-model.md)选 AAC 的理由就是两个系统都自带编码器）。
- 编码按系统分别调用：Mac 用系统编码器（现在是 `afconvert`），Windows 用 Media Foundation。
- 读时长、解码、重采样改用纯 Rust 的库（如 symphonia），两个平台一份代码，Mac 上也不用再调外部命令。
- 风险：Windows 的 N 版默认没有 Media Foundation，要装媒体功能包，引导页要提示。

**完成标准**：CI 在 Windows 机器上跑 `cargo test --workspace` 全部通过，ARM64 至少能编译。这一步在 Mac 上就能做，靠 CI 验证。

### A2. 应用标识与敏感应用清单

- 表里的 `app_bundle_id` 和查询里的 `bundle_id` 存的是 Mac 的应用标识（如 `com.google.Chrome`）。Windows 没有这个，对应的是可执行文件名或系统给应用的标识（AUMID）。
- 建议：列名和字段名不变，避免升表结构版本。规格里把它定义成「平台应用标识」，并规定 Windows 上的写法。
- 核心加一张跨平台的应用别名表，让「Chrome」在两个平台上被认成同一个应用。活动块、人物判断和查询都按别名归并。
- 默认不采集的敏感应用现在写死成 Mac 的钥匙串访问（`candid-store/src/types.rs` 的 `ScopeApps`）。改成按平台的默认清单，放在核心里。Windows 清单包括凭据管理器、常见的密码管理器等。
- 同步改[存储](../specs/storage.md)和[查询接口](../specs/query.md)。

### A3. 采集设定和判断从 App 搬进核心

App 的 `preferences.json`（`DesktopCore/DesktopModels.swift` 的 `DesktopPreferences`）里有一批不属于平台的设定，现在由 Swift 读写和校验。截图空间超限时删旧截图的逻辑也在 Swift 里（`Candid/DesktopSession.swift`）。

| 搬进核心 | 留在平台端 |
|---|---|
| 截图开关、保留天数、空间上限与超限清理、最短间隔、采样模式与参数、定时截图、交互触发、应用黑白名单、读文字的应用名单、图片参数 | 窗口兼容名单（与系统截屏的实现方式有关）、快捷键、悬浮球位置、外观、设置页停在哪个标签 |

- 核心经本地通道提供「读设定 / 改设定」，App 只显示和提交。旧的 `preferences.json` 一次性导入核心。
- 核心本身的保留规则（`retention.rs`、`screen_cleanup.rs`）和 Swift 的超限清理是否重复，搬的时候核对（未验证）。
- 这一项和[架构总图的欠账](../architecture.md#debts)第 7 项相邻，一起处理。

### A4. 还清其余欠账

[架构总图的欠账表](../architecture.md#debts)按顺序逐项搬进核心，每项一个改动。具体清单以那张表为准，这里不重复。其中第 3 项（云端语音由 Swift 直连服务商）和[自带语音 v1](bundled-voice-v1.md) 相关，先做。

### A5. 平台能力上报，代替写死 Mac

- App 连上核心时，报告本平台有哪些能力：截屏、读窗口文字、麦克风、系统声音、系统日历、系统邮件数据、菜单栏或托盘、通知。
- 核心和界面按上报结果决定显示哪些设置、启用哪些连接器，不再假设平台是 Mac。
- 例子：AI 页「今天」一栏现在由 App 经 EventKit 读日历（`candid-store/src/query/agenda.rs` 的说明）。Windows 上没有系统日历接口，这一栏要在没有日历时也能正常显示。Windows 的日历来源（Outlook、在线日历或 ICS 订阅）以后作为核心的网络连接器设计，不在本计划内。
- 密钥：现在是 App 从钥匙串读出，经本地通道交给核心（`candid-connectors` 的 `secret_ref`）。Windows 照同样的方式，用凭据管理器。这和 ADR-024 写的「核心统一读写密钥」不一致，以现在的做法为准，并在 ADR-024 的后续决定里记一行（待定）。

### A6. 本地通道与入库协议的契约

- 本地通道的接口清单现在是手写的，在[查询接口的附录](../specs/local-channel.md#local-channel)里，增减接口不会让任何测试失败。
- 做法照 Voxt 的协议样例：每个接口一组 JSON 样例文件（请求、正常回复、错误），放在 `core/fixtures/` 下。核心的测试检查这些样例和实际行为一致，Swift 和 Windows 端客户端的测试解码同一批样例。
- 入库协议（`IngestBatch`）的字段同样补上快照。
- 补齐后更新[契约清单](../contracts/README.md)的缺口。

### A7. 界面对照与骨架（在 Mac 上做）

**对照试做：**

- 同样三个页面：时间线（今天）、回看一个时刻、设置首页。用 Flutter 和 Avalonia 各做一遍，连上 Mac 上运行的核心，显示合成数据。
- 两个版本都在 Mac 上跑，和现在的 SwiftUI 版并排比较：
  - 主人看手感：滚动、字体渲染、中文输入法、窗口和菜单的行为；
  - 数字：空闲内存和 CPU、启动时间、安装包大小、滚动时间线时的 CPU；
  - 开发：界面测试能不能在 Mac 和 CI 上跑通，agent 写同一个页面花了多少轮修改。
- Flutter 先做，Avalonia 后做。如果 Flutter 的结果已经明显够好，Avalonia 可以只做时间线一页作参照。
- 结果写成研究记录，主人据此定 Windows 用哪个，以及 Mac 是否也改用它。定了在决定流水记一行；如果 Mac 也改，就写一份决策记录，修订 ADR-024 里「各平台原生界面」那一条。

**定下来之后的骨架：**

- 按[分层](#layers)建 `apps/windows/` 的四块。`platform` 先只有假实现。
- 界面文字的规则照[界面规范](../specs/design-system.md)：中文为 key，补英文。Windows 版的样式规范另写一份规格，开工时再定（未实现）。
- `scripts/check.sh` 加上 `apps/windows/` 的构建和测试。CI 的 Linux 或 Mac 机器跑 `client`、`state`、`app` 的测试。

<a id="windows"></a>

## B 部分：在 Windows 电脑上做的系统接入

先记下要做什么，具体做法到时在真机上定：

| # | 内容 | 要点 |
|---|---|---|
| B1 | 环境 | 一台 Windows 11 x64 真机，加一台 ARM64 机器或虚拟机；agent 能远程编译和跑测试；代码签名证书 |
| B2 | 核心进程 | App 启动、看护、重启核心；只允许一个 App 实例；开机登录后启动；退出时一起退出 |
| B3 | 前台应用与窗口 | 用系统的窗口切换事件，不轮询；空闲检测怎么做才不违反「不轮询」，到时定 |
| B4 | 截图 | Windows.Graphics.Capture；截图边框和授权提示怎么处理；文字识别用系统自带的 Windows.Media.Ocr（中文要装语言包）；WebP 编码沿用核心的 `candid encode-webp` |
| B5 | 窗口文字 | UI Automation，对应 Mac 的辅助功能读取；浏览器网址怎么拿，到时定 |
| B6 | 录音 | 麦克风和系统声音（WASAPI）；通话提醒对应 Mac 的录音提醒 |
| B7 | 系统能力 | 托盘、通知、全局快捷键、悬浮球（置顶的透明窗口）、插电或电池以及省电模式上报给核心（核心已有上报入口）、睡眠与唤醒 |
| B8 | 隐私与引导 | Windows 的麦克风隐私开关、截屏授权；引导页的文字 |
| B9 | 打包与更新 | 安装包形式（MSIX 或普通安装程序）、签名、自动更新、x64 和 ARM64 两个版本 |
| B10 | 验收 | 见下 |

<a id="steps"></a>

## 步骤

| # | 步骤 | 状态 | 备注 |
|---|---|---|---|
| A1 | 核心的平台模块与录音编码，Windows CI 通过 | 未开始 | 可以先做 |
| A2 | 应用标识、别名表、按平台的敏感应用清单 | 未开始 | 改规格 |
| A3 | 采集设定和超限清理搬进核心 | 未开始 | 和欠账第 7 项一起 |
| A4 | 还清欠账表其余各项 | 未开始 | 每项一个改动；属于代码瘦身，主人另派 Codex 做，本计划只跟进结果 |
| A5 | 平台能力上报；日历缺席时界面正常 | 未开始 | |
| A6 | 本地通道和入库协议的样例与快照 | 未开始 | A7 的前提 |
| A7 | 界面对照（Flutter 先、Avalonia 后），主人定框架后搭骨架 | 未开始 | 对照只依赖现有本地通道；骨架依赖 A6 |
| B1–B10 | Windows 系统接入 | 未开始 | 等 Windows 电脑 |

A1、A2、A3、A6 互不依赖，可以并行；A2 涉及规格，A3 可能动表结构，升表结构版本的改动一次只能有一个在进行。

<a id="acceptance"></a>

## 验收

- **A 部分**：Windows CI 上核心测试全过；Mac 版行为不变（`scripts/check.sh` 全过，界面自检通过）；对照的研究记录经主人过目并定下框架；Windows 界面骨架在 Mac 上连着核心能显示合成数据，测试在 CI 上跑。
- **B 部分**：一台干净的 Windows 11 笔记本，装 App → 授权 → 用一天，时间线里有前台应用、截图、窗口文字和录音；搜索和 MCP 能查到；退出 App 后核心也退出。
- **功耗与内存**：空闲时 App 和核心合计的内存、CPU 唤醒次数有基线，和 Mac 版对比；后台作业只在电源闸门允许时跑。

<a id="decisions"></a>

## 等主人决定

| 问题 | 选项 | 建议 |
|---|---|---|
| Windows 界面框架 | Flutter；Avalonia | 优先 Flutter，A7 对照后定 |
| Mac 版是否也改用同一套界面 | 保留 SwiftUI，Windows 另写薄壳；Mac 也换成 Flutter，Swift 只留采集、菜单栏、悬浮球、小组件这类系统接入 | A7 对照后定。Mac 规格还在重定，对照之前不动 Mac 界面 |
| 系统接入用什么语言 | Rust 经 FFI；C++ 插件；Dart 直接调系统库 | Rust 经 FFI |
| 最低系统版本 | 只支持 Windows 11；也支持 Windows 10 | 只支持 Windows 11：Windows 10 已在 2025 年 10 月停止常规支持 |
| 芯片 | 只发 x64；x64 和 ARM64 都发 | 都发，ARM64 笔记本越来越多 |
| 分发方式 | 官网下载；微软应用商店 | 先官网下载 |
| 代码签名证书 | 买证书；用微软的云端签名服务 | 到 B1 时比较价格再定 |
| Mac 独有的功能在 Windows 第一版怎么办 | 日历、邮件第一版都不做；邮件先接 IMAP；再加 Thunderbird | 第一版不做日历；邮件用核心已有的 IMAP 连接器。Thunderbird 连接器还没实现（见[连接器](../specs/connectors.md)），另排 |

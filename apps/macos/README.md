# Candid for macOS

**English** · [中文](#中文)

The SwiftUI app: menu bar status, Today, Review, About Me, Settings, recording, screenshots with OCR, and connectors. It bundles and runs the [Rust core](../../core/README.md) as a helper process; all data lives in the core's timeline library. UI rules: [design system](../../docs/specs/design-system.en.md).

## Requirements

- macOS 14 or later (developed on recent macOS; 14 is not yet verified on hardware)
- Xcode 26 or later (Swift 6.2+; CI builds with Xcode 26.3), Rust 1.88+
- Python 3 and OpenSSL, used only by the build/signing scripts
- Node.js, only for the agent tests (users install Node and Pi from Settings → Components)

## Build and run

Run from the repository root.

```bash
apps/macos/script/build_and_run.sh
```

| Option | Effect |
|---|---|
| *(none)* | Build a Release app into `apps/macos/dist/Candid.app` and open it. Capture starts paused. |
| `--mock` | Isolated synthetic timeline with a temporary core; no real capture, no permission prompts |
| `--mock --dark` | Synthetic timeline in dark mode, without changing the system appearance |
| `--build-only` | Build and package without launching |
| `--debug` | Debug build under LLDB |
| `--logs` | Stream this app's system log |

For QA, launch with `--mock --qa-snapshot-dir DIR --floating-ball`. Write commands to `DIR/request`, one per line. Use `page today`, `page review`, `page review-media` or `page about-me` to navigate. Use `shot NAME`, `menushot NAME` or `ballshot NAME` to save a PNG. `size minimum` sizes the main window to its minimum in any QA instance; in mock mode `key tab` and `key return` also send keys to it. `ball summon` exercises the floating shortcut’s action without registering a global key in the demo instance. With `--floating-ball`, use `ball dock left` or `ball dock right` to exercise placement and `ball escape` to dismiss. Mock voice states use `ball voice listening <text>`, `ball voice recognizing`, `ball voice failed`, and `ball voice result <text>`.

For context QA, `context scenario cold|preliminary|normal|gap|error|no-model` selects a synthetic scenario. Use `window minimum` to check the minimum window size. Use `context waiting evidence`, `context waiting review` and `context review back` to follow a commitment into Review and back. Complete it with `context waiting complete`. Open About Me with `context about entry`, then use `context about evidence`, `context about rewrite TEXT` or `context about scope self`. In the floating panel use `ball open`, `ball question` and `ball answer yes`. Use `context status` to export synthetic acceptance counts to `DIR/context-status.json`.

Add `--onboarding` to open the guide from the first step. Run `onboarding next` twice to continue with recording only, then `onboarding start` and `page review`. The demo uses the isolated recording session and its seeded timeline. These commands are available in the mock app. To verify the organization setting, use `page settings`, `settings ai` and `organization on` or `organization off`. The `context status` output reports the last confirmed value.


Production-path QA uses a separate app bundle identifier and a temporary `CANDID_RUN_DIR` and `--media-profile` with `--qa-snapshot-dir DIR`. Seed that isolated core with synthetic records. Use `context day YYYY-MM-DD`, `context open block ID` and `context open reference ID` to open the same evidence action used by Review. `context status` reports counts and availability. `ball open` and `ball question` open the production prompts panel. `scripts/smoke_real_copy.sh` runs this setup against a copy of the real library: it starts a core on the copy first, and the QA instance attaches to it through the shared `CANDID_RUN_DIR`. The copy of the app gets its own bundle identifier and a temporary home (`CFFIXED_USER_HOME`), so the real preferences, AI configuration and capture settings stay untouched.

## Components

Node and Pi for chat are **not bundled** (they would triple the app's size). Settings → Components installs them on demand into `~/Library/Application Support/Candid/components/`: a Node 22.19+ already on the system is reused, otherwise the pinned Node is downloaded from nodejs.org and checked against its SHA-256; Pi is installed from the extension's lockfile with `npm ci --ignore-scripts`. A Pi you installed yourself is detected and its compatibility shown, but chat always launches the pinned copy, so its isolation flags and the extension match. The same page shows whether the optional [voice service](../../services/voice/README.md) is running.

## Signing

There is no Developer ID signing or notarization yet. The build script signs with a **stable local certificate** (`script/local_signing.py`) created on first build in `~/Library/Application Support/Candid/Signing/` (directory 0700, files 0600, never committed). Because the certificate stays the same, macOS keeps Screen Recording and Accessibility permissions across rebuilds. If you download an unsigned build instead, open it via System Settings → Privacy & Security → Open Anyway, and expect to grant permissions again after each update.

## Data and privacy

- Timeline library: `~/Library/Application Support/Candid/timeline/` (screenshots under `blobs/sha256/`, verified by hash on ingest).
- Capture settings and the write-ahead queue: `~/Library/Application Support/Candid/capture/`.
- Every launch starts paused. Automatic screenshots are off until you enable them and choose apps. Password fields, private windows and excluded apps are skipped.
- No telemetry. Nothing leaves the machine unless you configure a remote model provider for a feature.
- Background processing (AI settings → Background Processing: Anytime / Power Saver / Manual) decides when screenshot recognition and every other automatic job may spend power. The app reports the Mac's power state to the core and asks the core's gate before its own OCR and vision runs; there are no per-feature power options ([power v1](../../docs/specs/models.en.md#power)).

## Power

The app does not poll. Views refresh when the core's change feed says data or jobs changed
(`.refresh(on: TimelineService.shared.dataVersion)` / `.jobsVersion`); the consented agent transcript folders are
watched with FSEvents and only changed files are sent to the core; health checks run on activation and wake; the call
reminder sleeps on Core Audio listeners until some app starts using the microphone. Short timers are kept only for
something on screen and active (a recording waveform, playback). `cargo test --workspace` in `core/` fails on a new
fixed-period loop; see [CONTRIBUTING](../../CONTRIBUTING.md#background-work-and-timers).

## Tests

```bash
apps/macos/script/test.sh
```

Runs the style check, a recording-recovery check, builds the core and runs all Swift tests against an isolated run directory. The agent tests need `npm ci` in [agents/pi-extension](../../agents/README.md) first.

---

## 中文

SwiftUI 客户端：菜单栏状态、今天、回看、关于我、设置、录音、截图与文字识别及连接器。App 内置并以辅助进程运行 [Rust 核心](../../core/README.md)，所有数据保存在核心的时间线库中。界面规则见[设计系统](../../docs/specs/design-system.md)。

**环境**：macOS 14+（14 尚未实机验证）、Xcode 26 或更新版本（Swift 6.2+）、Rust 1.88+；Python 3 与 OpenSSL 只在构建签名脚本中使用；Node.js 只用于 对话的 agent 测试。

**构建与启动**（在仓库根目录执行）：`apps/macos/script/build_and_run.sh`，产物在 `apps/macos/dist/Candid.app`，启动后默认暂停采集。`--mock` 使用隔离的合成时间线，不做真实采集也不请求权限；`--mock --dark` 为深色合成界面；`--build-only` 只构建打包；`--debug` 用 Debug 构建进入 LLDB；`--logs` 查看本 App 日志。

**界面验收**：用 `--mock --qa-snapshot-dir DIR --floating-ball` 启动。往 `DIR/request` 写入命令，每行一条。`page today`、`page review`、`page review-media` 和 `page about-me` 切换页面。`shot NAME`、`menushot NAME` 和 `ballshot NAME` 保存 PNG。任何 QA 实例都可以用 `size minimum` 将主窗口缩到最小尺寸；演示模式下还可以用 `key tab` 和 `key return` 向主窗口送入按键。`ball summon` 在演示实例里直接执行唤起动作，无需注册全局按键。使用 `--floating-ball` 后，可用 `ball dock left` 或 `ball dock right` 验证停靠，用 `ball escape` 验证收起。合成听写状态用 `ball voice listening <text>`、`ball voice recognizing`、`ball voice failed` 和 `ball voice result <text>`。

**组件**：对话需要的 Node 和 Pi **不随 App 打包**，在「设置 → 组件」里按需安装到 `~/Library/Application Support/Candid/components/`：系统已有 Node 22.19+ 时直接使用，否则从 nodejs.org 下载固定版本并校验 SHA-256；Pi 按扩展的锁文件用 `npm ci --ignore-scripts` 安装。你自己装的 Pi 会被识别并显示是否兼容，但 对话始终启动固定版本的副本，保证隔离参数与扩展一致。同一页面还显示可选的[语音服务](../../services/voice/README.md)是否在运行。

**签名**：目前没有 Developer ID 签名和公证。构建脚本用**固定的本地证书**签名（`script/local_signing.py`），首次构建时生成在 `~/Library/Application Support/Candid/Signing/`（目录 0700、文件 0600，不进 Git）。证书不变，重新构建后屏幕录制和辅助功能权限会保留。如果使用未签名的下载包，需要在「系统设置 → 隐私与安全性」里点「仍要打开」，并且每次更新后可能要重新授权。

**数据与隐私**：时间线库在 `~/Library/Application Support/Candid/timeline/`（截图在 `blobs/sha256/`，入库时校验 hash）；采集设置与待写队列在 `Candid/capture/`。每次启动默认暂停；自动截图需要你主动开启并选择应用；密码框、隐私窗口和排除的应用不会记录。没有遥测；除非你为某个功能配置了远程模型，否则数据不会离开本机。「AI 功能 → 后台处理」（随时 / 省电 / 手动）决定截图识别和其他自动作业何时可以花电：App 向核心上报电源状态，自己的 OCR 与视觉识别开跑前也问核心的闸门，没有各功能各自的电源选项（见[功耗 v1](../../docs/specs/models.md#power)）。

**功耗**：App 不轮询。视图在核心的变更推送说数据或作业变了时刷新（`.refresh(on: TimelineService.shared.dataVersion)` / `.jobsVersion`）；
已授权的 agent 会话目录用 FSEvents 监听，只把变化的文件交给核心；健康检查在切回 App 和唤醒时运行；通话录音提醒靠 Core Audio 监听睡着，
直到有应用开始用麦克风。短周期只留给正在屏幕上且在进行中的东西（录音波形、播放）。新增固定周期循环会让 `core/` 下的 `cargo test --workspace`
失败，见 [CONTRIBUTING](../../CONTRIBUTING.md#中文)。

**测试**：`apps/macos/script/test.sh` 运行样式检查、录音恢复检查，构建核心并在隔离的运行目录下运行全部 Swift 测试。agent 相关测试需要先在 [agents/pi-extension](../../agents/README.md) 执行 `npm ci`。

**上下文界面验收**。以 `--mock --qa-snapshot-dir DIR --floating-ball` 启动，把命令每行一条写入 `DIR/request`。`context scenario cold|preliminary|normal|gap|error|no-model` 选择合成情境，`window minimum` 调到最小窗口。用 `context waiting evidence`、`context waiting review` 和 `context review back` 核对承诺的依据并返回，再用 `context waiting complete` 完成承诺。用 `context about entry`、`context about evidence`、`context about rewrite TEXT` 和 `context about scope self` 验证关于我。用 `ball open`、`ball question` 和 `ball answer yes` 验证悬浮球选择题。`context status` 把合成验收的计数写到 `DIR/context-status.json`。

验证跳过模型时加 `--onboarding`。先两次 `onboarding next`，再用 `onboarding start` 开始隔离记录，最后 `page review` 打开带合成记录的原始时间线。这些命令由演示 App 提供。 验证整理总开关时依次执行 `page settings`、`settings ai` 和 `organization on` 或 `organization off`。用 `context status` 查看上一次确认的值。

生产接线验收使用不同的 App bundle ID，配合临时 `CANDID_RUN_DIR`、`--media-profile` 和 `--qa-snapshot-dir DIR`，只给隔离核心写入合成记录。用 `context day YYYY-MM-DD`、`context open block ID`、`context open reference ID` 打开依据并进入回看。用 `context status` 查看计数和可用性，用 `ball open`、`ball question` 打开生产提示区。`scripts/smoke_real_copy.sh` 在真实资料库的副本上照此运行：先在副本上起核心，QA 实例经同一个 `CANDID_RUN_DIR` 连上它；App 副本用单独的 bundle ID 和临时用户目录（`CFFIXED_USER_HOME`），不碰真实的偏好、AI 配置和采集设置。

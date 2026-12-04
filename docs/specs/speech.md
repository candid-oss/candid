# 语音

**中文** · [English](speech.en.md)

**状态**：部分实现。内置模型的下载、校验、进程监管、录音分窗转写、悬浮球语音输入和外部转写服务已实现；声纹仍在外部 Python 服务；窗口长度未在真模型上实测。

本文规定录音转写和悬浮球语音输入由谁来做、怎么做：内置语音模型的获取与运行、外部转写服务、录音怎样分窗并拼回一份转写、语音输入怎样实时出字。依据是 [ADR-026](../decisions/026-builtin-speech.md)。不规定模型调用的通用规则（见[模型调用](models.md)），不规定说话人认人和声纹（见[人物与条目](people-items.md#speaker-labeling)）。

<a id="engines"></a>

## 1. 两种引擎

| 引擎 | 是什么 | 出不出说话人 |
|---|---|---|
| 内置模型 | 核心下载并在本机运行的语音模型，三选一 | MOSS 出；SenseVoice、Qwen3-ASR（三个量化版本）只出文字 |
| 外部转写服务 | 设置 → AI 里连上的一个服务的 OpenAI 兼容 `/audio/transcriptions` 接口 | 只出文字 |

- 选择存在资料库的 `speech.settings/1`：`{"use":"builtin"|"external","model":<内置模型>,"external":{"provider_id","model_id"}|null}`。新资料库默认内置 MOSS；没下载就不运行。
- 转写方式跟着引擎走：内置 MOSS 是带说话人的 `conversation`，其他都是只出文字的 `quick`。用户不再单独选「转写方式」。
- 语音选择不是模型角色，不占 `ai_roles`。录音的标题、摘要仍走 `summary`（见[模型调用](models.md#roles)）。
- 选外部服务时，核心要求服务已启用。回环以外的地址还需授权对应录音来源（导入、麦克风或系统声音）。核心在发送每个分窗前重验授权和花费上限。金额上限为 0 时暂停远端请求。设有正数上限时，时长计费无法用文本 token 报价预留，作业等到费用可知或取消上限。已处理的分窗通过原有检查点继续保留。

<a id="builtin"></a>

## 2. 内置模型

### 2.1 清单

清单在 `core/crates/candid-service/src/speech/catalog.json`，随 App 更新，不自动升级。每个文件记路径、大小和 SHA-256。

| 项 | 来源 | 下载量 |
|---|---|---|
| 推理程序 | sglang-omni 原生 MLX 程序，上游 GitHub 发布 `voxt-v2.1.4`（Apache-2.0），只按名字解出需要的程序与 `libmlx.dylib`、`mlx.metallib` | 约 66 MB，第一次下载任一模型时一起下 |
| SenseVoice | `mlx-community/SenseVoiceSmall`，固定 revision | 约 0.94 GB |
| Qwen3-ASR 0.6B · 4-bit | `mlx-community/Qwen3-ASR-0.6B-4bit`，固定 revision；最小最快，悬浮球语音输入首选 | 约 0.71 GB |
| Qwen3-ASR 1.7B · 6-bit | `mlx-community/Qwen3-ASR-1.7B-6bit`，固定 revision | 约 2.04 GB |
| Qwen3-ASR 1.7B · 8-bit | `mlx-community/Qwen3-ASR-1.7B-8bit`，固定 revision；更准，口音和人名更稳 | 约 2.47 GB |
| MOSS | `OpenMOSS-Team/MOSS-Transcribe-Diarize`，固定 revision | 约 1.83 GB |

量化版本取 Voxt 同款（Qwen3-ASR 三档）。MOSS 只提供官方版：社区的 4-bit、8-bit 转换版实测推理程序不认（适配层张量名多一层 `layers.`，改正后仍转写失败，原因未查清），不提供。SenseVoice 没有更小的 MLX 版本。

只支持 Apple 芯片的 Mac；其他机器上下载按钮不可用，只能用外部转写服务。

<a id="download"></a>

### 2.2 下载、校验、删除

- **下载源可选**：Hugging Face 或 ModelScope（魔搭），设置页「下载源」里换，用户选过的不会被改；中文系统第一次打开时自动选 ModelScope。实测同一台机器上 ModelScope 约 16 MB/s、hf-mirror 约 1.7 MB/s、Hugging Face 直连常常连不上，2.47 GB 的模型在 ModelScope 上 275 秒下完。两个源的文件内容一样（清单里每个文件的 SHA-256 都核对过），所以不论从哪个源下都按同一份清单校验；换源后已下的部分可以接着用。清单里每个模型写了它在镜像上的仓库名（例如 MOSS 在 ModelScope 上叫 `openmoss/MOSS-Transcribe-Diarize`）。下载请求带通用的客户端标识（`candid-core/版本`），ModelScope 的下载 CDN 拒绝没有它的请求。
- **只在用户点下载时发网络请求**。下载登记为作业种类 `speech.download`（轻），后台线程执行，记 CPU。
- 断点续传使用 HTTP Range，核心核对服务返回的起点和总长度再追加。每个文件再核对大小与 SHA-256，不符会删掉该份文件并提示重试。
- 全部文件通过后写 `.verified` 标记；之后每次只核对标记和文件大小，不重算哈希。
- 进度经变更通道的 `speech` 事件推给 App。取消或连接中断时保留已下载的部分，再点下载可以续传。已经验证的模型可以直接用。
- 等下载、加载或转写结束后再删模型。删除时关闭空闲的推理进程并清除该模型的下载残留；没有模型和下载时可以一并清掉运行框架。
- 文件放在资料库外的语音目录：`CANDID_SPEECH_DIR`，否则 `<资料库上一级>/speech`。可重新下载，备份和搬移资料库都不带（见[数据位置与迁移](../data-migration.md)）。

<a id="supervision"></a>

### 2.3 进程监管

- 第一次用到某个模型才启动它的推理程序，监听回环随机端口；从 stdout 读到 ready 行算启动完成，5 分钟内不报就算失败（`speech_start_failed`）。
- 最多同时驻留两个；满了先停最久没用的空闲进程。闲置 10 分钟停掉（每个进程一个到点等待，不轮询）。
- 后台转写时进程降为低优先级（nice 10）；优先级在进程启动时定：先由后台转写启动的进程会一直保持低优先级直到闲置退出，之后的语音输入沿用它（实机量到；语音输入每次约 50–150 毫秒，影响很小，未做成按请求切换）。
- 启动推理程序时去掉 `DYLD_*` 环境变量。核心退出时先请进程自己退出，5 秒后强制结束。
- 每次请求结束读子进程的 CPU 时间，记进作业的 `cpu_ms`。

<a id="recording"></a>

## 3. 录音转写

- **一个录音一个文件**：App 录音时只写一个文件，录完作为一条资料入库。
- 录音停止后排一个 `speech.recording` 作业（重；本机模型等电源闸门，见[模型调用](models.md#power)）。
- **没下载所选模型时**作业停在 `waiting_speech_model`，界面显示「等待语音模型」和「下载语音模型」按钮，不报错、不重试；下载完成或改了选择，作业自动重新判断。
- **分窗**（`speech/recording.rs`）：
  - 带说话人：10 分钟一窗，相邻窗重叠 1 分钟；模型拒收（`speech_rejected`）就把窗口减半，最小 2 分钟。输出 token 上限按时长估算。
  - 只出文字：按模型的分块长度首尾相接（SenseVoice 30 秒、Qwen3-ASR 60 秒、外部服务 60 秒）；不足 5 秒的尾巴并进上一块。
  - 整窗静音（均方根低于阈值）不调用模型。
  - 每窗完成存一次检查点（`speaker_windows`），中断后从下一窗继续；身份含模式、内容修订、配置修订和模型，任何一项变了就重来。
- **拼接**：每段话取离窗口边缘最远的那一窗；重叠里覆盖同一段话至少 1 秒且占比不低于 60% 的两个标签合并成同一个说话人；带说话人时去掉不足 1 秒且不超过 3 个字的短应答。已有的说话人名字按时间区间转给新说话人。**回声去重**：MOSS 偶尔把同一句话在同一时刻分给两个说话人（单个窗口内就出现，不是拼接造成的；旧的 Python 路径同样有）。与前面另一位说话人的某行时间重叠不少于较短一行的 60%、文字相似度（去掉空格和标点后的字符对 Dice 系数）不低于 0.9 的，视为回声，留下字数多的一行，字数相同留先出现的；同一个人重复说、不同的人说不同的话、先后说同样的话都不动。只在带说话人时做。
- 每窗一次调用记进调用账（`ai_calls`），计入每日上限。结果格式 `recording-speakers/2`，生产者 `candid-speech/1`，由核心按来源哈希校验后入库。
- 转写完成后按[固定流程](workflows.md)自动起标题（`summary` 角色）；用户改过的标题不覆盖。

<a id="voice-input"></a>

## 4. 悬浮球语音输入

- App 把麦克风音频转成 16 kHz WAV，发给 `POST /local/speech/transcribe`；每 0.8 秒左右发一次预览（`?preview=1`），同时最多一个请求在途；松手后发最后一次，结果插入输入框。
- 核心用已下载模型里最快的一个：Qwen3-ASR，其次 SenseVoice，再次 MOSS；正常优先级。
- 只在最后一次请求时把这次语音输入记一笔 `speech.dictate`（只记账，不排队）。
- 没有下载任何模型时返回 409 `waiting_speech_model`，App 提示去设置下载；App 也可以用 macOS 系统识别或用户选的云端来源。
- 选用云端来源时，App 只把 WAV 和所选来源、模型编号经私有通道交给核心。核心核对启用状态、地址和密钥。非回环服务需要在 AI 的数据权限中批准该来源接收麦克风音频，修改来源配置后重新批准。
- 核心在上传前检查每日金额上限，在调用账里记录每次已发起的尝试及服务商提供的费用。现有文本 token 报价无法为时长计费的语音请求预留费用，所以设置金额上限时会暂停无法估价的远端云语音。本机回环服务按[模型预算](models.md#budget)的目的地规则处理。
- 请求体上限 4 MB。

<a id="channel"></a>

## 5. 本地通道

| 请求 | 做什么 |
|---|---|
| `POST /local/speech {"action":"status"}` | 每个模型的大小、下载量、状态（`not_downloaded`、`downloading`、`verifying`、`ready`、`failed`）与进度，当前选择，语音输入用哪个模型，语音目录占用 |
| `{"action":"download","model"}` / `cancel` / `delete` | 下载、取消、删除一个模型 |
| `{"action":"source","source"}` | 换下载源（`status` 里有 `sources` 列表和当前 `source`） |
| `{"action":"select","use","model","external"}` | 保存语音选择（核心校验外部服务存在且已启用） |
| `POST /local/speech/transcribe[?preview=1]` | 内置语音输入，上传 WAV，返回 `{"text"}` |
| `POST /local/speech/transcribe?engine=external&provider_id=…&model_id=…` | 云端语音输入，只用于松手后的最终请求，上传 WAV，返回文字和调用编号 |

每个回应都附完整状态。变更通道事件 `speech`：下载进度或模型就绪。

<a id="settings"></a>

## 6. 设置页

设置 → AI 里「语音」一组只出现一次：五个模型各一行（SenseVoice、三个 Qwen3-ASR 量化版、MOSS），写明擅长什么、下载量、进度、占用、删除；一行「下载源」；一个「用来转写录音」标记；外部转写服务一行（选服务、填模型名）；一句说明悬浮球语音输入现在用哪个模型。原来的「本地语音服务」检测和「转写」「说话人」两个任务行已删除，App 不再自动添加 `candid-local-voice` 来源。旧配置里指向它的 `asr` 角色在 App 启动时清掉一次；这个来源和 `diarization` 角色暂时保留，只给声纹用（见[未实现与待定](#open)），也不出现在外部转写服务的候选里。

<a id="code"></a>

## 7. 实现位置

| 部分 | 代码 | 测试 |
|---|---|---|
| 语音选择与等待判断 | `core/crates/candid-store/src/speech_settings.rs` | `candid-store/tests/workflows.rs` |
| 清单、下载、状态、语音输入 | `core/crates/candid-service/src/speech.rs`、`speech/fetch.rs` | `candid-service/tests/recording_windows.rs` |
| 进程监管与 CPU | `speech/server.rs`、`speech/cpu.rs` | 同上（测试程序自己充当假推理程序，只在回环上） |
| 分窗与拼接 | `speech/recording.rs` | 同上，以及模块内单元测试 |
| 作业登记 | `candid-store/src/job_priority.rs`（`speech.recording`、`speech.download`、`speech.dictate`） | `every_job_kind_is_registered` |
| App | `Views/Home/SpeechSettingsView.swift`、`VoiceInput.swift`（`CoreVoiceEngine`）、`Recording/` | `apps/macos/script/test.sh` |

<a id="open"></a>

## 8. 未实现与待定

| 项 | 状态 | 说明 |
|---|---|---|
| 声纹搬进核心 | 未实现 | 认人仍经 `diarization` 角色调外部 Python 服务；没有它时带说话人的转写只有匿名说话人 |
| 窗口长度、每窗耗时、内存峰值 | 未验证 | 未在真模型上实测；10 分钟窗沿用 Python 服务的设定 |
| 推理程序的下载源 | 未实现 | 推理程序（66 MB）只从 GitHub 下载；模型的源可选 |
| 下载中途自动换源 | 未实现 | 现在要用户自己换；连不上时提示换源 |
| 量化版 MOSS | 未验证 | 社区版推理程序不认，原因没查清 |
| 推理请求令牌 | 未实现 | 推理程序只监听回环，未加每次启动的随机令牌 |
| 外部转写服务出说话人 | 未实现 | 外部服务只当只出文字的引擎用 |

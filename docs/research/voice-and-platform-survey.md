# Voxt、VoxtMini 与 opencode：跨平台、本机语音模型和开发文档

**状态**：已完成（2026-12-02）。未采用：给主人决定是否改 [ADR-024](../decisions/024-rust-core.md) 中 2026-11-12「本体不管模型」那一条。

**问题**：

1. 同类开源项目怎么分前后端、怎么跨平台？Candid 现在的跨平台判断（Rust 核心 + 各平台原生壳）要不要保留？
2. 想让产品自己下载并运行语音模型，要不要引入 Python AI 栈？
3. 这些项目的开发文档怎么组织，有什么值得学的？

**方法**：浅克隆三个仓库读文档和代码结构（不运行）：`sgl-project/sglang-omni` 的 `Voxt/` 与 `sglang_omni_mlx/native/`、`hehehai/VoxtMini`、`anomalyco/opencode`；用 GitHub 提交记录核对 opencode 各代的时间；opencode Rune 读其 README 和公开报道。数字取自各项目自己的文档，没有实测。

## 观察与数据

### 1. Voxt 与 VoxtMini 的来历

同一作者（hehehai）。Voxt 1.x 是纯 Swift 的 macOS 应用。2026-10-18 作者决定用 Go 从头重写，做成两条线：

| | Voxt 2（SGLang Omni Voxt） | VoxtMini |
|---|---|---|
| 位置 | `sgl-project/sglang-omni/Voxt`，在 sglang-omni 发版 | `hehehai/VoxtMini`（原 `hehehai/voxt` 仓库改名，Voxt 历史停在 `voxt-final` 标签） |
| 定位 | 完整版：含会议、文件转写、说话人 | 精简版：转写、翻译、改写、词典 |
| 语音模型 | 本机 | 本机（另可选 Apple Speech） |
| 语言模型 | 2.1 起只用远端（用户填 API Key） | 本机 MLX / GGUF，另可选远端 |

VoxtMini 不是山寨，是原仓库改名。

### 2. 两者共同的结构

```
Go 主进程（界面 + 全部业务逻辑 + SQLite）
 ├─ stdio JSON 行 ─▶ Swift 小助手（录音、全局热键、辅助功能读写文字、粘贴、权限）
 ├─ 回环 HTTP / WebSocket ─▶ 语音推理服务（C++ / MLX，每个模型一个进程）
 └─ （仅 VoxtMini）stdio ─▶ voxtmini-llm（Swift，mlx-swift-lm + llama.cpp）
```

- **界面**：Go 写，用 MyGo（纯 Go、不用 cgo 的桌面框架，自己在 GPU 上画原生界面，也能嵌网页；支持 macOS、Windows、Linux）。
- **平台层**：一个无状态的 Swift 助手进程，只做 Go 做不了的系统调用。助手崩了由 Go 重启，不丢任何东西。和 Candid 的「Swift 只管界面与系统采集」同一思路，只是他们连界面也放进了跨平台语言。
- **可测性**：领域逻辑是纯 Go，平台部分在窄接口之后，全部测试能在 Linux 上跑，CI 只跑 Linux。真机检查另有脚本，通过 ssh 在共享 Mac 上跑。
- **只发 macOS Apple 芯片版**。架构上可移植，但推理只有 MLX 后端，所以现在没有 Windows 版。

### 3. 语音模型怎么下载、怎么运行（不用 Python）

推理用 sglang-omni 的 `sglang_omni_mlx/native`：在 MLX 上用 C++ 实现的推理服务，**不依赖 Python**。约 4.3 万行 C++，每个模型家族一个可执行文件，例如 `qwen3_asr_server`（同时承担 Silero VAD）、`whisper_server`、`parakeet_server`、`sensevoice_server`、`moss_transcribe_diarize_server`、`nemotron_asr_server`；另有 sortformer（说话人分离）和若干 TTS。接口是 OpenAI 风格的 `/v1/audio/transcriptions`（SSE）、`/v1/realtime`（WebSocket，边说边出字）和 VAD 接口。

打包：`scripts/build-omni.sh` 从固定版本的源码编出 MLX 和这些服务，连同 `libmlx.dylib`、`mlx.metallib` 放进 `Voxt.app/Contents/Resources/omni/bin/`，随 App 签名、公证。构建要 uv、CMake、Ninja，中间文件约 1 GB；产物里没有 Python。

运行（`internal/omni`）：

- 第一次用到时启动：`--supervised`、监听 127.0.0.1 的随机端口，模型加载完在 stdout 打印 `{"event":"ready","port":…}`；超时不报就杀掉。
- 每次使用持有一个租约；没有租约超过空闲时长就停进程（卸载模型）；内存紧张时提前卸载。
- 同一时间只驻留一个语音模型（换模型时等旧的用完再停），VAD 单独一个小进程共享。
- 进程死掉或卡住（流式结果停止超过阈值）就在下次使用时重启。退出时先发 `shutdown`，再 SIGTERM、SIGKILL；主进程崩了，服务发现 stdin 关闭会自己退出。
- VoxtMini 给每次启动的服务发一个随机令牌，因为本机任何进程和网页都能连回环端口。

下载（`internal/models` 与作者自己的 `actnowkit` 里的 hfhub）：

- 模型目录写死在代码里：Hugging Face 仓库、**固定 revision**、**每个文件的 SHA-256**。
- 多个镜像同时试、断点续传、走系统代理，可切到 hf-mirror.com。
- 模型库放在作者几款 App 共用的 Hugging Face 缓存里，用文件锁和「认领」防止一个 App 删掉另一个 App 正在用的模型。几款 App 还共用一个运行时文件登记谁占了多少内存，加载前按预算先挤掉别的 App 空闲的模型。
- Voxt 2 从 Voxt 1.x 迁移时，文件逐个比对大小和 SHA-256，一致就硬链接复用，不重新下载。

与 Candid 现有模型的交集：Candid 语音服务用的 `Qwen3-ASR-0.6B-8bit` 和 `MOSS-Transcribe-Diarize-8bit`，在 native 里都有对应服务（Voxt 的目录里是 Qwen3-ASR 0.6B 4bit、1.7B 6/8bit 和 MOSS-Transcribe-Diarize，具体量化版本能否直接用未验证）。声纹用的 CAM++ 只在 native 的 CosyVoice3（TTS）代码里出现，没有独立的声纹服务（未验证）。

本机语言模型的结论：VoxtMini 保留本机 Qwen3.5 4B/2B 等，推荐的「语音 + 语言」两个模型合计下载 5.8 GB、同时加载约占 7 GB 内存，App 本体约 280 MB。Voxt 2 在 2.1 版去掉了本机语言模型，只留远端，测量数据保存在其 `docs/llm-models.md`，没写成一句明确的原因。

### 4. opencode 的四代技术栈

| 代 | 时间（按 GitHub 提交） | 核心 | 客户端 |
|---|---|---|---|
| 1 | 2025 年上半年 | Go 单体（`opencode-ai/opencode`，已归档，后来由 Charm 接手改名 Crush） | Bubble Tea 终端界面，同进程 |
| 2 | 2025-05 至 2025-11 | **TypeScript + Bun 的 HTTP 服务**，由服务的 OpenAPI 生成 SDK | Go Bubble Tea 终端界面，作为 HTTP 客户端 |
| 3 | 2025-11 起 | 同上 | 终端界面改用 OpenTUI（TS/Solid）；桌面端 2025-12 用 Tauri，2026-03 起并行做 Electron，2026-05 改为只用 Electron；另有网页版、VS Code 扩展 |
| 4 | 2026-11 起，开发预览 | 同上 | **Rune**：用 Rust 加自家 GPU 界面框架重写桌面端，不用 DOM，启动时不带 Chromium，浏览器面板用到时才下载 CEF；macOS、Windows、Linux 原生，浏览器里走 WebGPU。同期 `packages/cli-rs` 用 Rust 重写终端界面（尚未发布） |

要点：

- **四代里客户端换了四五次，服务端从第二代起一直是那个 TypeScript 服务**，所有客户端都经 HTTP + SSE 调它。新客户端能并行开发、逐步替换，靠的就是这个稳定的协议层。
- Tauri 用了约 5 个月就换成 Electron。仓库文档没写原因；常见的说法是各平台系统 webview 表现不一致，这一点未验证。Electron 也没坐稳，半年后开始用原生 GPU 界面替代。
- Rust 终端界面替换时，用一整套**对照测试**（parity）防止改坏：同样的输入喂给 TS 版和 Rust 版，逐项比较输出、画面和发出的请求；有意的差异要在 `parity/deviations/` 里写一个文件说明两边行为和理由，没登记的差异直接失败。
- Rune 仓库的 AGENTS.md 规定不写自动化测试，靠离屏截图和元素树检查。这和 Candid 的测试秩序相反，不借鉴。
- Rune 的「快 10–100 倍」是自称，没有公布数据；一份独立测试只核对了安装包体积（Linux AppImage 226 MB 对比 Electron 版 326 MB）。

### 5. 开发文档怎么组织

| 做法 | 出处 | Candid 现状 |
|---|---|---|
| 文档索引**按读者分组**：用户、贡献者、设计说明、历史、审计 | VoxtMini `docs/README.md` | 按文档种类分（规格、决定、计划、研究） |
| 写明冲突时谁为准：「设计文档与代码不一致时，以代码和 AGENTS.md 为准」 | VoxtMini | AGENTS.md 写了「以下列文档为准」，方向相反（文档优先） |
| 每份文档开头一行斜体状态：版本、日期、哪些部分已退役 | Voxt `architecture.md` | 已有状态行，更规范 |
| `history/`：被取代的文档留档，注明「新决定覆盖它们」 | VoxtMini | 决策记录、研究记录只追加，作用相同 |
| `audit/`：带日期的专项审计（包拆分与死代码、CPU/内存/磁盘/能耗/网络/启动） | VoxtMini | 有 `acceptance-2026-11-26.md` 和架构总图里的审计，没有固定位置 |
| `behavior.md`：编号表格，逐条写「旧版怎么做 / 新版怎么做 / 为什么」 | Voxt、VoxtMini | 无；重写或换实现时可用 |
| 每个进程边界一份协议文档，加**两边测试共用的样例文件**（Swift 测试和 Go 测试解码同一批 JSON 行） | Voxt `helper-protocol.md` + `helper/Fixtures/`（15 个文件） | 契约清单里记着「本地通道没有快照」这个缺口 |
| **结构规则写成测试**：文件行数上限（超限的进白名单并只许变小）、包之间的依赖层次、界面文件不许做 I/O、依赖许可证必须登记 | Voxt `internal/archtest` | 「平台端只做界面」靠自觉；文档长度由 `check_docs.py` 检查 |
| 模型测量、评测单独成文，记录据此做的决定 | Voxt `llm-models.md`、`eval.md` | 研究记录承担 |
| 每个包一份 AGENTS.md，规则贴着代码放（共 15 份） | opencode | 只有根目录一份，加各目录 README |
| 下一版的设计放 `specs/v2/` | opencode | 放在 `plans/` |

反面：Voxt 的 `architecture.md` 约 8 万字符，一个文件写尽，难读。Candid 规格两万字符的上限更好。

## 结论

### 跨平台：保留现有判断

三个项目都印证了 ADR-024 的路线：**业务逻辑放在可移植的核心进程里，平台层做薄，进程之间用协议通信**。Voxt 是 Go 主进程加 Swift 助手，opencode 是 TS 服务加可替换的客户端，Candid 是 Rust 核心加 Swift App。

opencode 的经历说明界面层最容易反复推倒（Tauri → Electron → 原生 GPU），真正留下来的是核心和协议。对 Candid 的含义：

- 不改 ADR-024 的核心选择。
- Windows 界面技术继续不定，等真要做时再选；opencode 和 Voxt 都说明到那时可能有更好的选项（MyGo 一类的原生绘制框架、Rune 一类的 Rust GPU 界面），都还年轻。
- 现在最值的投入是让协议层稳固：给 App 与核心之间的本地通道补上两边共用的样例和快照（契约清单里的缺口），做法照 Voxt 的 helper Fixtures。

### Python：不进产品本体

Voxt 和 VoxtMini 都证明了产品级的本机语音推理可以不带 Python：原生推理程序随 App 签名分发，由主进程监管。把 Python 解释器和依赖打进 App，体积、签名公证、启动速度、内存和升级都更差，也和 2026-11-12「本体只用 Swift + Rust」的决定冲突。现有 `services/voice/` 适合降级为开发、评测和对照基准，不当产品依赖。

### 产品自带模型下载与推理：可行，但要改一条已有决定

ADR-024 里 2026-11-12 的决定写的是「模型统一作为外部服务……不管理模型环境」。产品自己下载和运行模型，就推翻了这一条，需要主人确认并写一份新的决策记录。可参照 Voxt 的做法：

| 部分 | 放哪 | 参照 |
|---|---|---|
| 模型目录（仓库、固定 revision、逐文件 SHA-256）、下载（续传、镜像、代理）、校验、删除、磁盘占用 | Rust 核心 | Voxt `internal/models` |
| 推理进程的监管：首次使用启动、ready 握手、空闲卸载、崩溃重启、一次一个模型、随机令牌、低优先级 | Rust 核心（作业种类登记进 `JOB_CLASSES`，电源闸门照旧） | Voxt `internal/omni` |
| 推理程序本身 | Mac 用 sglang-omni native（C++/MLX），随 App 签名；Windows 以后换别的后端，对核心暴露同一个 HTTP 接口 | `qwen3_asr_server`、`moss_transcribe_diarize_server` |
| 分窗、拼接、声纹匹配阈值这类业务判断 | Rust 核心（现在在 Python 服务里） | — |

缺口与风险：

- 声纹（CAM++）在 native 里没有现成服务。
- native 只有 MLX 后端，Windows 要另找推理后端。
- native 构建要从源码编 MLX，跟着上游版本走。
- 模型权重各有许可证，要逐个查。

替换时照 opencode 的对照测试做：同一批合成录音分别跑 Python 服务和 native，比较转写和说话人结果，有意的差异逐条登记。

### 文档秩序：值得借的三件

1. 进程边界的协议样例由两边测试共用（Voxt `helper/Fixtures`）。
2. 结构规则写成测试，超限的文件进白名单且只许变小（Voxt `archtest`）。
3. 换实现时写一份「旧行为 / 新行为 / 为什么」的对照表（`behavior.md`），并配对照测试和差异登记（opencode `parity/deviations`）。

审计报告给一个固定目录也值得考虑。按读者分组的索引和「代码优先」的冲突规则不适合 Candid：主人不读代码，文档必须是准绳。

## 追问（2026-12-02）

### 核心要不要改用 Go

Candid 的 Rust 核心现有约 5.7 万行（其中测试约 1.65 万行）、6 个 crate，ADR-024 的 M1、M2 已完成，全流程和契约测试都建在上面。

改用 Go 能得到的：

- 可以直接搬 Voxt 的代码（Apache-2.0）；
- MyGo 一套界面覆盖三个桌面平台；
- 编译更快、代码更好写。

但值得搬的部分（推理进程监管、模型下载校验）合起来是几千行，用 Rust 重写的成本远低于把 5.7 万行核心改成 Go。Rust 还有两点对 Candid 更重要：

- 没有垃圾回收，空闲内存小（实测约 9 MB），符合功耗优先；
- 安卓以后要在进程内调用核心，Rust 比 Go 合适。

结论：核心保持 Rust。Go 和 MyGo 的吸引力在界面一侧。Windows 壳经命名管道调核心，用什么语言写都行，MyGo 可以列为 Windows 界面的候选之一。

### 语音服务能不能用 sglang-omni

能，用的是其中的 `sglang_omni_mlx/native`（C++/MLX）。sglang-omni 的主体是面向 GPU 的 Python 推理框架，那部分不用。

- `qwen3_asr_server` 对应快速转写；`moss_transcribe_diarize_server` 返回带时间戳的说话人分段，对应对话转写。两个服务都有监管模式和 OpenAI 风格接口。
- Voxt 就在同一个仓库里用它，作者团队自己在用。构建方式照 Voxt：按固定提交从源码编译，随 App 签名。有没有官方预编译包未验证。
- 现在 Python 服务里的分窗、拼接、说话人对齐、声纹阈值，属于业务判断，要搬进 Rust 核心。native 只负责「一段音频进，文字和分段出」。
- 替换前用同一批合成录音对照 Python 服务的结果，有意的差异逐条登记。

### CAM++ 怎么办

现在的声纹模型是 `Wespeaker/wespeaker-voxceleb-campplus-LM` 里的 `voxceleb_CAM++_LM.onnx`：29 MB，Apache-2.0，由 Python 服务用 onnxruntime 加 kaldi-native-fbank 运行。

| 做法 | 好处 | 问题 |
|---|---|---|
| **在 Rust 里跑同一个 ONNX 文件**：特征提取（Kaldi fbank）移植到 Rust，推理用 tract（纯 Rust）或 ort（ONNX Runtime 绑定） | 权重和特征都不变，向量与现有声纹库兼容，0.62 / 0.05 的阈值不用重标；CPU 就够，Windows 和安卓也能用；不依赖 sglang-omni | tract 能否跑通这个模型的全部算子未验证，不行再用 ort（ONNX Runtime 动态库约二三十 MB，要算进 App 体积） |
| 用 native 里的 `CamPlusEncoder`（MLX） | 和语音服务同一套运行时 | 它是给 CosyVoice3 / Ming TTS 用的 CAM++，输出 192 维，和 wespeaker 版是否同构未验证；没有对外接口，要自己加服务；只能在 Mac 上跑 |
| 给 sglang-omni 上游提一个声纹接口 | 长期由上游维护 | 进度不由我们控制 |

推荐第一种。CAM++ 很小，推理在毫秒到百毫秒级（未实测），可以在核心里按需加载、用完释放，作业照常登记成本和闸门。上线前对照 Python 版：同一批合成样本的向量余弦应接近 1，现有声纹库不用重算。

## 来源

- [sgl-project/sglang-omni](https://github.com/sgl-project/sglang-omni)（`Voxt/docs/architecture.md`、`Voxt/docs/plan.md`、`Voxt/internal/omni/doc.go`、`Voxt/scripts/build-omni.sh`、`sglang_omni_mlx/native/CMakeLists.txt`）
- [hehehai/VoxtMini](https://github.com/hehehai/VoxtMini)（`docs/README.md`、`docs/how-it-works.md`、`docs/history/voxt-migration.md`、`docs/behavior.md`）
- [anomalyco/opencode](https://github.com/anomalyco/opencode)（`packages/desktop/README.md`、`packages/cli-rs/README.md`、`packages/cli-rs/docs/testing.md`，以及各目录的提交历史）
- [anomalyco/opencode-rune](https://github.com/anomalyco/opencode-rune)
- [OpenCode Rune, the native desktop app, installed and tested](https://news.sulat.com/2026/11/28/opencode-rune/)（安装包体积的独立测试）

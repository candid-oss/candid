# Docs

**English** · [中文](#中文)

Documents fall into five groups: what the product is now (true today), how it is designed, what comes next, the owner's fix-it list, and the record of what was done and why. How documents are organized and written is defined in [standard.md](standard.md).

| Group | Where | Language |
|---|---|---|
| Product (true today) | [product](product.md), [understanding](understanding.md) (draft), [architecture](architecture.md), [engineering](engineering.md), [glossary](glossary.md), [data locations](data-migration.md), [contracts](contracts/README.md), [specs](specs/README.md) | Specs in English and 中文; the rest 中文 |
| Design | [design/](design/README.md): design documents and HTML mockups | 中文 |
| Planning | [roadmap](roadmap.md), [plans/](#plans) | 中文 |
| Feedback | [feedback.md](feedback.md): small issues the owner reported, fixed in batches | 中文 |
| Record | [decisions](decisions/README.md), [research](research/README.md), [records/](records/README.md) (finished plans, dispatch and review reports), [changelog](changelog.md), [legacy/](legacy/README.md) (redirect pages for old section references) | ADRs in English and 中文; the rest 中文 |

## 中文

文档分五类，每类回答一种问题。不确定一句话算不算数时，以「产品说明」为准。

<a id="product"></a>

### 一、产品说明：现在是什么

这一类只写现在为真的东西。没实现的会标「未实现」，没核对过的标「未验证」。

| 你想知道 | 读 |
|---|---|
| 这个产品要成为什么、不做什么、一个功能该不该做 | [产品定位](product.md) |
| Candid 要认识一个人的哪些方面、看什么证据、给谁看、哪些不问 | [认识框架](understanding.md)（草稿） |
| 系统有哪些进程和模块、数据怎么流、往哪里扩展、欠着什么 | [架构总图](architecture.md) |
| 代码怎么写、测试怎么跑、什么算完成 | [工程规范](engineering.md) |
| 一个词在这个项目里指什么 | [术语表](glossary.md) |
| 数据写在磁盘的哪里、备份带走什么 | [数据位置与迁移](data-migration.md) |
| 哪些东西不能悄悄改 | [契约清单](contracts/README.md) |
| 某一块的具体行为和规则 | [规格索引](specs/README.md) |

<a id="design"></a>

### 二、设计：怎么想的、长什么样

| 你想知道 | 读 |
|---|---|
| 记忆、界面、AI 任务为什么这样设计，完整方案和取舍 | [设计稿](design/README.md#designs) |
| 界面长什么样，你选过哪一版 | [界面样张](design/README.md#mockups)（浏览器打开） |

设计稿不是现状：和规格冲突时以规格为准。

<a id="planning"></a>

### 三、规划：接下来做什么

| 你想知道 | 读 |
|---|---|
| 下一版做什么、之后做什么、什么在等你决定 | [待办](roadmap.md) |
| 正在做的事做到哪了 | 下面的进行中计划 |

<a id="plans"></a>

**进行中的计划**（做完即删，或移到过程记录）：

| 计划 | 内容 |
|---|---|
| [体验重整](plans/experience-reset.md) | 当前主线：每个界面只给人看有用、可信的信息；录音和语音开箱能用；新用户几天数据就能看到第一版认识。分工、验收和清理都在这里 |
| [认识框架 v1](plans/understanding-v1.md) | 定认识框架，做基本盘与「给 AI 的关于我」的实验；收着讨论过、待定的方案 |
| [自带语音 v1](plans/bundled-voice-v1.md) | App 自己下载和运行语音模型：推理程序取上游发布包，核心管下载与进程，声纹进时间线库 |
| [Windows 界面与系统接入 v1](plans/windows-platform-v1.md) | 界面用 Tauri 写第一版，Mac 保持 SwiftUI；先在 Mac 上清理只适用于 Mac 的设定、补本地通道契约、搭界面骨架；系统接入等 Windows 电脑 |
| [Windows 本机语音 v1](plans/windows-voice-v1.md) | 核心的语音部分与 Mac 共用，推理程序换成 CPU 上的 sherpa-onnx；准确率在 Mac 上对照，测速等 Windows 电脑 |
| [手机与多设备同步 v1](plans/mobile-sync-v1.md) | 手机是只在前台工作的第二入口；多台设备同步同一份时间线；先做同步，再做安卓 App；设计中 |
| [安卓 App v1](plans/android-v1.md) | 安卓的功能、界面（首页选定 B）、手机核心、同步协议、录音与权限、工程与验收；设计稿 |

<a id="feedback"></a>

### 四、反馈：你提的要修的点

[细节反馈清单](feedback.md)：你用的时候说的小问题，每条记原话要点、查到的原因、打算怎么改，攒成一批统一改；改完你看过就删掉。清理时发现的工程小问题也记在这里。

<a id="record"></a>

### 五、记录：做过什么、为什么

| 你想知道 | 读 |
|---|---|
| 和你讨论出了哪些决定、为什么这么定 | [决定流水与决策记录](decisions/README.md) |
| 做过哪些调研和实验、看到了什么 | [研究与实验](research/README.md) |
| 一件大事当时怎么推进的：派活、交接、审查、诊断 | [过程记录](records/README.md) |
| 每个版本做了什么 | [版本记录](changelog.md) |
| 代码注释里的旧章节号（如 `timeline-v1 §5.2`）去哪查 | [旧文档搬迁对照](legacy/README.md) |

### 目录

```
docs/
  README.md  standard.md                         本页、文档规范
  product.md understanding.md architecture.md    产品说明
  engineering.md glossary.md data-migration.md
  contracts/  specs/
  design/  design/mockups/                       设计稿与样张
  roadmap.md  plans/                             规划
  feedback.md                                    反馈
  decisions/  research/  records/                记录
  changelog.md  legacy/
  assets/                                        图标等素材
```

### 检查

```bash
python3 scripts/check_docs.py
```

检查的内容见[文档规范](standard.md#upkeep)。CI 上每次推送都跑。

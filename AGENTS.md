# 给 coding agent 的仓库规则

Candid 是本地优先的 Mac 应用。用户用它把自己的资料整理成有出处的认识，再决定交给哪个 AI。[产品意图](docs/product.md)

## 开工前

从[文档首页](docs/README.md)找相关[规格](docs/specs/README.md)、[契约](docs/contracts/README.md)和模块 README。涉及设计时，先查[最新决定](docs/decisions/log.md)与[反馈](docs/feedback.md)。正在并行推进的工作见[待办](docs/roadmap.md#overhaul)。本页是执行摘要，完整规则在[工程规范](docs/engineering.md)和[文档规范](docs/standard.md)。

## 把改动放对地方

- 查现有模块后再写。Rust 核心管存储、整理、权限、作业、模型调用和记账。Mac 管界面、采集和系统能力。平台端经本地通道调用核心，所有入库使用核心接口。读文件、走网络的连接器在核心，调用系统接口的在平台层。[架构总览](docs/architecture.md)
- 新来源走入库协议，新调用方走 MCP 或 CLI，新 AI 行为先走技能。Pi 管对话与技能，核心管固定流程。提示词在 `core/prompts/`，流程目录在 `core/workflows/`。[扩展方式](docs/architecture.md#seams)
- 模型角色只有 `vision`（读截图）、`summary`（整理）、`agent_chat`（对话）。模型通过核心调用。遇到已有的平台端例外，参照[待迁移清单](docs/architecture.md#debts)。界面用 `L("中文")`，英文补到 `apps/macos/Resources/Localizable.en.json`。[界面规范](docs/specs/design-system.md)
- 契约改动同时更新快照和对外说明。表结构改动要升版本并测试升级和失败回滚，一次只做一个迁移。功能改动保持局部格式，临近上限的文档和代码按职责拆分。[兼容规则](docs/contracts/README.md#compat) · [代码规范](docs/engineering.md#code)

## 后台作业

只在需要时启动，耗电由核心统一判断。同一输入只跑一次重模型。新增作业在 `JOB_CLASSES` 登记。App 用 `/local/power`，核心走 `feature_check → power_allows`。本机模型与录音一次一个，远端后台最多 4 路，同一窗口的摘录或同一会话的抽取依序处理。后台用低优先级，记录 CPU 时间。改自动作业时，在提交里写触发事件、允许执行的条件和全流程测试的 CPU 基线。[后台规则](docs/specs/models.md#power)

## 验证和交付

- 测试用标明的合成资料、短临时路径、独立 `CANDID_RUN_DIR` 和本机回环模型桩。保留现有断言和测试。仓库不提交真实资料、媒体、数据库、模型或密钥，也不新增遥测或未配置的联网。
- `scripts/check.sh --list` 显示检查，`scripts/check.sh` 按改动运行。Rust 用 workspace 测试，关键链路单列 lifecycle，外部接口单列 CLI/MCP 契约。Mac 跑构建和 `apps/macos/script/test.sh`。Markdown 跑文档检查。失败或缺环境要写清。[测试清单](docs/engineering.md#tests)
- 真实资料库只用副本，测试任务用自己的临时路径。界面或数据层合入前，副本冒烟出截图与计数；数据层另跑标准日成绩单。汇报只给路径、计数和差异。[真实数据](docs/engineering.md#real-data) · [冒烟](docs/engineering.md#smoke)
- 改行为同步规格，改对外契约同步清单和快照，改结构同步架构与决定。规格中英文一起改。决定当天记进流水；未合入的行为留在待办。只在自己的分支提交，交集成后再更新主分支版本记录。
- 汇报说清用户会看到什么、跑了哪些检查、还剩什么。仓库技能在 `.claude/skills/`。

<div align="center">

<img src="docs/assets/candid-mark.svg" width="112" alt="Candid logo">

# Candid

**看懂自己的一天，把有出处的认识交给你选的 AI。**

Candid 在 Mac 上整理你选择记录的资料。你可以查看一条认识的依据、改正它，并决定哪些 AI 能读。

[![CI](https://github.com/candid-oss/candid/actions/workflows/ci.yml/badge.svg)](https://github.com/candid-oss/candid/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
![macOS 14+](https://img.shields.io/badge/macOS-14%2B-black?logo=apple)
![Rust](https://img.shields.io/badge/core-Rust-orange?logo=rust)
![Swift](https://img.shields.io/badge/app-SwiftUI-F05138?logo=swift&logoColor=white)

[English](README.md) · **中文**

</div>

> [!NOTE]
> Candid 处于早期开发阶段（0.1），安装包尚未使用 Developer ID 签名。难免有粗糙之处，欢迎[反馈问题](https://github.com/candid-oss/candid/issues)。

## 现在能做什么

- 选择要记录的内容。「今天」显示最近活动、日程、待办和问过的 AI。点开活动后，可在时间线看窗口、截图和 AI 提问。「资料」可以找文件、回放录音。
- 接入以前的 AI 会话、项目文件夹、邮件或日历。配好模型后，「关于我」会随整理进度显示有出处的初步认识。
- 通过 MCP 接入 Codex 或 Claude Code 等 AI。各访问方单独授权，有访问记录，随时可以撤销。

[首次使用](docs/specs/fresh-start.md) · [现行功能](docs/specs/README.md) · [产品意图](docs/product.md)

## 快速开始

### 安装发布版

从 [Releases](https://github.com/candid-oss/candid/releases) 下载 `Candid-<版本>-arm64.dmg`（Apple Silicon，macOS 14+），把 Candid 拖进「应用程序」。发布版没有 Apple 开发者签名，第一次打开会被拦下：到「系统设置 → 隐私与安全性」点「仍要打开」。每次更新后 macOS 会重新询问录制权限。校验值见 `SHA256SUMS.txt`。

想先看看又不碰真实数据：

```bash
open -n /Applications/Candid.app --args --mock
```

### 从源码构建

**环境**：macOS 14+，推荐 Apple Silicon，Rust 1.88+，Xcode 26 或更新版本（Swift 6.2+；CI 使用 Xcode 26.3 构建）。

```bash
git clone https://github.com/candid-oss/candid.git
cd candid
```

```bash
apps/macos/script/build_and_run.sh
```

也可以先用合成样例体验：

```bash
apps/macos/script/build_and_run.sh --mock
```

第一次用时，选择记录权限和历史来源，再点「开始记录」。可以先跳过模型设置，之后再开整理。要转写录音，到「设置 → AI → 语音」下载本机模型。接入自己的 AI，到「设置 → 连接 → 外部 AI 工具」。

## 隐私与安全

Candid 的核心承诺只有一句：**没有你的知情，就不记录、不发送。** 保护了什么、怎么保护、已知的边界，见[安全说明](SECURITY.md)。发现漏洞请通过 **Security → Report a vulnerability** 私下报告。

## 参与贡献

欢迎贡献。硬规则（不做意外采集、本地优先、测试只用合成数据）、各部分的构建测试方式和 DCO 签署，见 [CONTRIBUTING.md](CONTRIBUTING.md)。

| 部分 | 测试命令 |
|---|---|
| Rust 核心 | `cd core && cargo test --workspace` |
| Mac App | `apps/macos/script/test.sh` |
| 语音服务 | `.venv-asr-mlx/bin/python -m pytest -q services/voice/tests` |

也可以用一条命令按改动自动选择要跑的检查：`scripts/check.sh`（`--list` 先看会跑什么）。产品定位、架构总图和工程规范见 [docs/](docs/README.md)。

## 许可证

Candid 采用 [Apache License 2.0](LICENSE)。第三方声明见 [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt)。

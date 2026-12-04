<div align="center">

<img src="docs/assets/candid-mark.svg" width="112" alt="Candid logo">

# Candid

**Understand your day. Give the AI you choose useful context.**

Candid organizes the material you choose to record on your Mac. You can see what an insight is based on, correct it, and control which AI can read it.

[![CI](https://github.com/candid-oss/candid/actions/workflows/ci.yml/badge.svg)](https://github.com/candid-oss/candid/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
![macOS 14+](https://img.shields.io/badge/macOS-14%2B-black?logo=apple)
![Rust](https://img.shields.io/badge/core-Rust-orange?logo=rust)
![Swift](https://img.shields.io/badge/app-SwiftUI-F05138?logo=swift&logoColor=white)

**English** · [中文](README.zh-CN.md)

</div>

> [!NOTE]
> Candid is in early development (0.1). Builds are not yet signed with a Developer ID. Expect rough edges, and please [report them](https://github.com/candid-oss/candid/issues).

## What you can do

- Choose what to record. Today shows recent activity, the calendar, to-dos, and earlier conversations with AI. Open an activity to see its windows, screenshots, and prompts on the timeline. Library lets you find and replay recordings and open files.
- Connect earlier AI sessions, project folders, mail, or calendar data. With models set up, About Me shows the first insights and their sources as organizing progresses.
- Give a client such as Codex or Claude Code access through MCP. Each client has its own scope and access log. You can revoke access.

See [first use](docs/specs/fresh-start.en.md), the [current feature specs](docs/specs/README.md), and the [product intent](docs/product.md).

## Quick start

### Install a release

Download `Candid-<version>-arm64.dmg` from [Releases](https://github.com/candid-oss/candid/releases) (Apple Silicon, macOS 14+) and drag Candid into Applications. Builds are not signed with an Apple Developer ID, so the first launch is blocked: open **System Settings → Privacy & Security** and click **Open Anyway**. macOS asks for capture permissions again after each update. `SHA256SUMS.txt` lists the checksums.

To look around without touching real data:

```bash
open -n /Applications/Candid.app --args --mock
```

### Build from source

**Requirements:** macOS 14+, Apple Silicon recommended, Rust 1.88+, Xcode 26 or later (Swift 6.2+; CI builds with Xcode 26.3).

```bash
git clone https://github.com/candid-oss/candid.git
cd candid
```

```bash
apps/macos/script/build_and_run.sh
```

To try a demo with synthetic data:

```bash
apps/macos/script/build_and_run.sh --mock
```

On a fresh install, choose your capture permissions and history sources, then click Start Recording. You can skip model setup and turn on organizing later. Download an on-device transcription model under **Settings → AI → Speech**. For your own AI clients, open **Settings → Connections → External AI Tools**.

## Privacy and security

Candid is built around one promise: **nothing is recorded or sent without you knowing.** Read the [security model](SECURITY.md) for what is protected and how, and the known limits. Found a vulnerability? Please report it privately via **Security → Report a vulnerability**.

## Contributing

Contributions are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md) for the ground rules (no surprise capture, local first, synthetic test data only), how to build and test each part, and how to sign off commits.

| Part | Test command |
|---|---|
| Rust core | `cd core && cargo test --workspace` |
| macOS app | `apps/macos/script/test.sh` |
| Voice service | `.venv-asr-mlx/bin/python -m pytest -q services/voice/tests` |

Or let one command pick the checks your change needs: `scripts/check.sh` (`--list` to preview). The project's
direction, architecture and engineering rules are in [docs/](docs/README.md).

## License

Candid is licensed under the [Apache License 2.0](LICENSE). Third-party notices are in [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt).

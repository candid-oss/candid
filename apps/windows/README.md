# Candid for Windows

**English** · [中文](#中文)

A Tauri 2 prototype. The browser and the desktop shell load the same React and TypeScript frontend. The view layer uses the [shared App channel examples](../../core/fixtures/context-tools/app-wire.json).

## Browser preview

From the repository root, install the locked dependencies and start the fixture mode.

```sh
npm ci --prefix apps/windows/ui
npm --prefix apps/windows/ui run dev
```

Open [the browser preview](http://127.0.0.1:1420). Its recording and question interactions use synthetic examples.

On macOS, an isolated core can serve the same views with actual App channel replies.

```sh
cargo build --manifest-path core/Cargo.toml -p candid-cli
node apps/windows/script/preview.mjs
```

Open [the isolated-core preview](http://127.0.0.1:1420/?core=1). The script starts a new temporary library, seeds a synthetic focus event, and forwards browser requests through the core's private Unix socket. Ctrl-C stops both processes and removes the temporary library. Use `--port 1421` if the fixture server is already open.

## Tauri shell

From `apps/windows` on macOS, run `./ui/node_modules/.bin/tauri dev`. Set `CANDID_WINDOWS_CORE_BIN` to the absolute path of a built `candid` executable to try process supervision and local requests in the native shell. The shell starts its own temporary library.

The prototype covers the frontend and Unix development transport. The Windows named pipe, capture, tray integration, and installer belong to the [Windows system integration phase](../../docs/plans/windows-platform-v1.md#windows).

Run the host tests with `cargo test --manifest-path apps/windows/src-tauri/Cargo.toml --locked` from the repository root. The host checks the shared core replies, including their HTTP status and JSON errors. `scripts/check.sh` selects the frontend build and host tests when Windows code or those fixtures change. CI runs them on a Windows runner.

---

## 中文

Windows 版的 Tauri 2 原型。浏览器和桌面壳加载同一个 React 和 TypeScript 前端。界面按[共用本地接口样例](../../core/fixtures/context-tools/app-wire.json)解析结果。

### 浏览器预览

在仓库根目录安装锁定的依赖，再启动合成样例。

```sh
npm ci --prefix apps/windows/ui
npm --prefix apps/windows/ui run dev
```

打开[浏览器预览](http://127.0.0.1:1420)。录制和问答交互使用合成样例。

在 macOS 上可以用同一套界面读取一个独立核心的实际回复。

```sh
cargo build --manifest-path core/Cargo.toml -p candid-cli
node apps/windows/script/preview.mjs
```

打开[隔离核心预览](http://127.0.0.1:1420/?core=1)。脚本建立新的临时资料库，写入一条合成活动，通过私有 Unix 套接字转发浏览器请求。按 Ctrl-C 停止两个进程并清理临时资料库。合成样例服务已占用端口时，可加 `--port 1421`。

### Tauri 桌面壳

在 macOS 的 `apps/windows` 目录运行 `./ui/node_modules/.bin/tauri dev`。把 `CANDID_WINDOWS_CORE_BIN` 设为已构建 `candid` 的绝对路径，可体验桌面壳启动核心和转发请求。桌面壳有自己的临时资料库。

原型覆盖界面与 Unix 开发通道。Windows 的命名管道、系统采集、托盘和安装包属于[系统接入阶段](../../docs/plans/windows-platform-v1.md#windows)。

在仓库根目录运行 `cargo test --manifest-path apps/windows/src-tauri/Cargo.toml --locked` 可检查桌面壳。宿主用核心生成的样例核对 HTTP 状态和 JSON 错误。Windows 代码或这些样例有变动时，`scripts/check.sh` 会运行前端构建和宿主测试。CI 在 Windows 运行器执行这两项检查。

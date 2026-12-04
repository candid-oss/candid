#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MODE="${1:-run}"
if [[ $# -gt 0 ]]; then shift; fi
APP_NAME="Candid"
APP_BUNDLE="$ROOT_DIR/dist/$APP_NAME.app"
case "$MODE" in
  run|--mock|--verify|--build-only|--logs|--debug) ;;
  *) echo "usage: $0 [run|--mock|--verify|--build-only|--logs|--debug] [app arguments]" >&2; exit 2 ;;
esac
if [[ "$MODE" == "--build-only" ]] && /usr/bin/pgrep -f "^$APP_BUNDLE/Contents/MacOS/$APP_NAME([[:space:]]|$)" >/dev/null; then
  echo "Quit Candid before replacing its signed bundle." >&2
  exit 1
fi
CONFIGURATION="release"
if [[ "$MODE" == "--debug" ]]; then CONFIGURATION="debug"; fi
# App Intents (Sources/Candid/System/CandidIntents.swift): the compiler records the intents' literal titles and
# parameters as const values, and appintentsmetadataprocessor (below) turns them into Contents/Resources/Metadata.appintents,
# which Shortcuts, Spotlight and Focus filters read. Xcode does both steps itself; SwiftPM needs them spelled out.
INTENT_FLAGS=(-Xswiftc -emit-const-values
  -Xswiftc -Xfrontend -Xswiftc -const-gather-protocols-file -Xswiftc -Xfrontend -Xswiftc "$ROOT_DIR/script/appintents-protocols.json")
swift build --package-path "$ROOT_DIR" --configuration "$CONFIGURATION" "${INTENT_FLAGS[@]}"
BUILD_DIR="$(swift build --package-path "$ROOT_DIR" --configuration "$CONFIGURATION" "${INTENT_FLAGS[@]}" --show-bin-path)"
# Only this app is stopped, never device/Hub/ASR services.
if [[ "$MODE" != "--build-only" ]]; then
  /usr/bin/pkill -f "^$APP_BUNDLE/Contents/MacOS/$APP_NAME([[:space:]]|$)" >/dev/null 2>&1 || true
fi
# Validate the new signed bundle before replacing the working build.
STAGING_ROOT="$(mktemp -d "$ROOT_DIR/.build/app-stage.XXXXXX")"
STAGED_APP="$STAGING_ROOT/$APP_NAME.app"
cleanup_stage() {
  if [[ -d "$STAGING_ROOT/Previous.app" && ! -e "$APP_BUNDLE" ]]; then
    mv "$STAGING_ROOT/Previous.app" "$APP_BUNDLE"
  fi
  rm -rf "$STAGING_ROOT"
}
trap cleanup_stage EXIT
mkdir -p "$STAGED_APP/Contents/MacOS" "$STAGED_APP/Contents/Resources"
cp "$BUILD_DIR/$APP_NAME" "$STAGED_APP/Contents/MacOS/$APP_NAME"
# SwiftPM Bundle.module resolves its resource bundle in Contents/Resources.
RESOURCE_BUNDLE=""
for CANDIDATE in "$BUILD_DIR"/*ConsoleCore.bundle; do
  if [[ -d "$CANDIDATE" ]]; then RESOURCE_BUNDLE="$CANDIDATE"; break; fi
done
if [[ -z "$RESOURCE_BUNDLE" ]]; then echo "Missing ConsoleCore resource bundle" >&2; exit 1; fi
cp -R "$RESOURCE_BUNDLE" "$STAGED_APP/Contents/Resources/"
# The Rust core (core): the App's helper `candid serve`, also the `candid` command and MCP server.
# Universal binary from release builds for both architectures; signed with the app's certificate below.
CORE_DIR="$(cd "$ROOT_DIR/../../core" && pwd)"
CORE_SLICES=()
for CORE_TARGET in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release --locked -q --manifest-path "$CORE_DIR/Cargo.toml" -p candid-cli --target "$CORE_TARGET"
  CORE_SLICES+=("${CARGO_TARGET_DIR:-$CORE_DIR/target}/$CORE_TARGET/release/candid")
done
mkdir -p "$STAGED_APP/Contents/Helpers"
/usr/bin/lipo -create -output "$STAGED_APP/Contents/Helpers/candid" "${CORE_SLICES[@]}"
CORE_VERSION="$("$STAGED_APP/Contents/Helpers/candid" --version)"
APP_VERSION="${CORE_VERSION#candid }"
if [[ ! "$APP_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Invalid app version from the bundled core: $CORE_VERSION" >&2
  exit 1
fi
# The attached Pi agent (agent-platform-v1 §4.1): only the extension skeleton (lockfile, extension, prompt, skills).
# Node and Pi are not bundled; the user installs them from Settings → 组件 (see Sources/Candid/Components.swift).
# License and third-party notices, shown in Settings → 关于.
cp "$ROOT_DIR/../../LICENSE" "$ROOT_DIR/../../THIRD_PARTY_LICENSES.txt" "$STAGED_APP/Contents/Resources/"
# English UI text (Sources/CandidLocalization); Chinese is the source language.
cp "$ROOT_DIR/Resources/Localizable.en.json" "$STAGED_APP/Contents/Resources/"
# App Intents metadata. The processor ships with Xcode, not the Command Line Tools; without it the app still builds,
# but Shortcuts, Spotlight and Focus filters won't list Candid's actions.
INTENT_DEVELOPER_DIR="${DEVELOPER_DIR:-$(/usr/bin/xcode-select -p)}"
if ! DEVELOPER_DIR="$INTENT_DEVELOPER_DIR" /usr/bin/xcrun --find appintentsmetadataprocessor >/dev/null 2>&1; then
  INTENT_DEVELOPER_DIR="/Applications/Xcode.app/Contents/Developer"
fi
# The Candid module's const values: Swift Build puts them under Candid-p.build/<Release|Debug>, the native build
# system under <release|debug>/Candid.build.
CONFIG_TITLE="$(echo "${CONFIGURATION:0:1}" | tr a-z A-Z)${CONFIGURATION:1}"
CONST_VALUES="$(find "$ROOT_DIR/.build" -name "*.swiftconstvalues" \( -path "*/$CONFIG_TITLE/Candid-p.build/*" -o -path "*/$CONFIGURATION/Candid.build/*" \) 2>/dev/null || true)"
if DEVELOPER_DIR="$INTENT_DEVELOPER_DIR" /usr/bin/xcrun --find appintentsmetadataprocessor >/dev/null 2>&1 && [[ -n "$CONST_VALUES" ]]; then
  INTENT_WORK="$STAGING_ROOT/appintents"
  mkdir -p "$INTENT_WORK/out"
  echo "$CONST_VALUES" > "$INTENT_WORK/constvalues.list"
  find "$ROOT_DIR/Sources/Candid" -name "*.swift" > "$INTENT_WORK/sources.list"
  XCODE_BUILD="$(DEVELOPER_DIR="$INTENT_DEVELOPER_DIR" /usr/bin/xcodebuild -version 2>/dev/null | awk '/Build version/ {print $3}')"
  DEVELOPER_DIR="$INTENT_DEVELOPER_DIR" /usr/bin/xcrun appintentsmetadataprocessor --quiet-warnings \
    --output "$INTENT_WORK/out" --toolchain-dir "$INTENT_DEVELOPER_DIR/Toolchains/XcodeDefault.xctoolchain" \
    --module-name Candid --sdk-root "$(/usr/bin/xcrun --sdk macosx --show-sdk-path)" --xcode-version "${XCODE_BUILD:-0}" \
    --platform-family macOS --deployment-target 14.0 --target-triple "$(uname -m)-apple-macos14.0" \
    --binary-file "$BUILD_DIR/$APP_NAME" --source-file-list "$INTENT_WORK/sources.list" \
    --swift-const-vals-list "$INTENT_WORK/constvalues.list" --no-app-shortcuts-localization >/dev/null
  cp -R "$INTENT_WORK/out/Metadata.appintents" "$STAGED_APP/Contents/Resources/"
  # Intent titles are looked up by the system in Localizable.strings: English from the same table, Chinese is the key.
  mkdir -p "$STAGED_APP/Contents/Resources/en.lproj" "$STAGED_APP/Contents/Resources/zh-Hans.lproj"
  python3 "$ROOT_DIR/script/localize_sources.py" --intent-strings > "$INTENT_WORK/intents.en.json"
  /usr/bin/plutil -convert binary1 -o "$STAGED_APP/Contents/Resources/en.lproj/Localizable.strings" "$INTENT_WORK/intents.en.json"
  echo '{}' > "$INTENT_WORK/empty.json"
  /usr/bin/plutil -convert binary1 -o "$STAGED_APP/Contents/Resources/zh-Hans.lproj/Localizable.strings" "$INTENT_WORK/empty.json"
else
  echo "warning: appintentsmetadataprocessor (Xcode) or const values not found; Shortcuts actions are not packaged." >&2
fi
PI_SKELETON="$STAGED_APP/Contents/Resources/Pi"
EXTENSION_DIR="$ROOT_DIR/../../agents/pi-extension"
mkdir -p "$PI_SKELETON"
cp "$EXTENSION_DIR/package.json" "$EXTENSION_DIR/package-lock.json" "$EXTENSION_DIR/index.ts" "$EXTENSION_DIR/system-prompt.md" "$PI_SKELETON/"
cp -R "$EXTENSION_DIR/../skills" "$PI_SKELETON/skills"
# WidgetKit extension: sandboxed, reads only the aggregates the app writes for it.
WIDGET="$STAGED_APP/Contents/PlugIns/CandidWidget.appex"
mkdir -p "$WIDGET/Contents/MacOS"
cp "$BUILD_DIR/CandidWidget" "$WIDGET/Contents/MacOS/CandidWidget"
mkdir -p "$WIDGET/Contents/Resources" && cp "$ROOT_DIR/Resources/Localizable.en.json" "$WIDGET/Contents/Resources/"
cat > "$WIDGET/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundlePackageType</key><string>XPC!</string>
<key>CFBundleExecutable</key><string>CandidWidget</string>
<key>CFBundleIdentifier</key><string>io.github.candid-oss.candid.widget</string>
<key>CFBundleName</key><string>Candid</string>
<key>CFBundleDisplayName</key><string>Candid</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>$APP_VERSION</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key><string>com.apple.widgetkit-extension</string></dict>
</dict></plist>
PLIST
ICONSET="$STAGING_ROOT/ConsoleIcon.iconset"
mkdir -p "$ICONSET"
/usr/bin/xcrun swift "$ROOT_DIR/script/create_icon.swift" "$ICONSET/icon_512x512@2x.png"
for ICON_SIZE in 16 32 128 256 512; do
  /usr/bin/sips -z "$ICON_SIZE" "$ICON_SIZE" "$ICONSET/icon_512x512@2x.png" --out "$ICONSET/icon_${ICON_SIZE}x${ICON_SIZE}.png" >/dev/null
  RETINA_SIZE=$((ICON_SIZE * 2))
  if [[ "$ICON_SIZE" != 512 ]]; then
    /usr/bin/sips -z "$RETINA_SIZE" "$RETINA_SIZE" "$ICONSET/icon_512x512@2x.png" --out "$ICONSET/icon_${ICON_SIZE}x${ICON_SIZE}@2x.png" >/dev/null
  fi
done
/usr/bin/iconutil -c icns "$ICONSET" -o "$STAGED_APP/Contents/Resources/ConsoleIcon.icns"
cat > "$STAGED_APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleExecutable</key><string>Candid</string>
<key>CFBundleIdentifier</key><string>io.github.candid-oss.candid</string>
<key>CFBundleIconFile</key><string>ConsoleIcon</string>
<key>CFBundleName</key><string>Candid</string>
<key>CFBundleDisplayName</key><string>Candid</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>$APP_VERSION</string>
<key>CFBundleDevelopmentRegion</key><string>zh-Hans</string>
<key>CFBundleLocalizations</key><array><string>zh-Hans</string><string>en</string></array>
<key>NSScreenCaptureUsageDescription</key><string>在你开启截图时保存画面；在你开始系统内录时获取播放声音，内录不保存屏幕画面。</string>
<key>NSMicrophoneUsageDescription</key><string>在你点击录音或通话提醒的开始内录后使用麦克风，与系统声音混合按段保存，可随时停止；按住悬浮球说话时也用麦克风，松开即关闭，录音片段不保存。</string>
<key>NSSpeechRecognitionUsageDescription</key><string>按住悬浮球说话时，把你的话转成文字放进输入框。只在其他识别引擎不可用时使用。</string>
<key>NSCalendarsFullAccessUsageDescription</key><string>用于显示今天的日程，并按你的操作写入系统日历。你开启同步后，Candid 会把日程存入本机时间线。</string>
<key>NSRemindersFullAccessUsageDescription</key><string>用于显示到期的提醒，并按你的操作写入系统提醒事项。你开启同步后，Candid 会把提醒存入本机时间线。</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>NSPrincipalClass</key><string>NSApplication</string>
<key>NSHighResolutionCapable</key><true/>
<key>CFBundleURLTypes</key><array><dict>
  <key>CFBundleURLName</key><string>io.github.candid-oss.candid</string>
  <key>CFBundleURLSchemes</key><array><string>candid</string></array>
</dict></array>
<key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict>
</dict></plist>
PLIST
if [[ "${CANDID_SIGNING:-local}" == "adhoc" ]]; then
  # Release builds: ad-hoc signatures. A CI runner cannot use the local keychain identity without a prompt, and a
  # per-run certificate would give users no more stable permissions than ad-hoc does.
  for nested in "$STAGED_APP"/Contents/PlugIns/*.appex; do
    [[ -d "$nested" ]] || continue
    nested_id="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$nested/Contents/Info.plist")"
    /usr/bin/codesign --force --sign - --identifier "$nested_id" \
      --entitlements "$ROOT_DIR/script/$(basename "$nested" .appex).entitlements" --timestamp=none "$nested"
  done
  for tool in "$STAGED_APP"/Contents/Helpers/*; do
    [[ -f "$tool" && -x "$tool" ]] || continue
    /usr/bin/codesign --force --sign - --identifier "io.github.candid-oss.candid.$(basename "$tool")" \
      --options runtime --timestamp=none "$tool"
  done
  /usr/bin/codesign --force --sign - --identifier io.github.candid-oss.candid --timestamp=none "$STAGED_APP"
  /usr/bin/codesign --verify --deep --strict --verbose=2 "$STAGED_APP"
else
  python3 "$ROOT_DIR/script/local_signing.py" "$STAGED_APP"
fi
mkdir -p "$ROOT_DIR/dist"
if [[ -d "$APP_BUNDLE" ]]; then mv "$APP_BUNDLE" "$STAGING_ROOT/Previous.app"; fi
mv "$STAGED_APP" "$APP_BUNDLE"
if [[ "$MODE" == "--build-only" ]]; then echo "$APP_BUNDLE"; exit 0; fi
if [[ "$MODE" == "--mock" ]]; then set -- --mock "$@"; fi
if [[ "$MODE" == "--debug" ]]; then
  exec /usr/bin/lldb "$APP_BUNDLE/Contents/MacOS/$APP_NAME" -- "$@"
fi
/usr/bin/open -n "$APP_BUNDLE" --args "$@"
if [[ "$MODE" == "--verify" ]]; then
  sleep 2
  /usr/bin/pgrep -f "^$APP_BUNDLE/Contents/MacOS/$APP_NAME([[:space:]]|$)" >/dev/null
  echo "GUI process started: $APP_BUNDLE"
elif [[ "$MODE" == "--logs" ]]; then
  /usr/bin/log stream --info --style compact --predicate 'process == "Candid"'
fi

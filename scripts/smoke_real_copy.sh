#!/usr/bin/env bash
# 实机冒烟：把真实资料库拷成副本，在副本上起独立核心和 App，截今天、回看、关于我、设置四页（外加最小窗口的今天），
# 以及悬浮球、菜单栏和球上会议提问的各个状态（ball-*、menu-*、icon-*、call），出主链计数，写 report.md。真实资料库只被读（SQLite 只读备份 + APFS 写时复制）；App 用单独的 bundle ID、
# 临时用户目录（CFFIXED_USER_HOME）和自己的 CANDID_RUN_DIR，不碰用户的运行目录、偏好、AI 配置和采集设置。
# 规则见 AGENTS.md「真实数据」与 docs/engineering.md#real-data。
#
# 用法：scripts/smoke_real_copy.sh [--out 目录] [--work 目录] [--app Candid.app] [--keep] [--keep-pace] [--timeout 秒]
#   --out        截图与 report.md 的输出目录（默认 $TMPDIR/candid-smoke-<时间>），不得在仓库里
#   --work       放副本和临时运行目录的目录（默认 $TMPDIR 下新建）；结束时删除，--keep 保留
#   --app        用已构建的 App（默认先用 apps/macos/script/build_and_run.sh --build-only 构建本分支）
#   --core       用指定的 candid 核心（默认 App 里的 Contents/Helpers/candid）
#   --source     资料库来源（默认真实资料库，只读）
#   --keep-pace  保留副本原来的后台处理档位（默认改成「手动」，副本核心不跑后台作业、不调模型）
#   --timeout    每页等加载的上限秒数（默认 30）
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
HELPER="$REPO/scripts/smoke_real_copy.py"
REAL_SUPPORT="$HOME/Library/Application Support/Candid"
SOURCE="$REAL_SUPPORT/timeline"
TMP="${TMPDIR:-/tmp}"; TMP="${TMP%/}"
OUT=""; WORK=""; APP=""; CORE=""; KEEP=0; KEEP_PACE=0; TIMEOUT=30
QA_BUNDLE_ID="io.github.candid-oss.candid.qa-smoke"

die() { echo "smoke: $*" >&2; exit 2; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --out) OUT="$2"; shift 2 ;;
    --work) WORK="$2"; shift 2 ;;
    --app) APP="$2"; shift 2 ;;
    --core) CORE="$2"; shift 2 ;;
    --source) SOURCE="$2"; shift 2 ;;
    --keep) KEEP=1; shift ;;
    --keep-pace) KEEP_PACE=1; shift ;;
    --timeout) TIMEOUT="$2"; shift 2 ;;
    -h|--help) sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) die "未知参数 $1（--help 看用法）" ;;
  esac
done

STAMP="$(date +%Y%m%d-%H%M%S)"
[[ -n "$OUT" ]] || OUT="$TMP/candid-smoke-$STAMP"
[[ -n "$WORK" ]] || WORK="$TMP/csmoke-$STAMP"  # 短名：套接字路径不能超过 100 字节
# 先解析成绝对路径再自查，自查通过前不建任何目录。
abspath() { python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$1"; }
OUT="$(abspath "$OUT")"; WORK="$(abspath "$WORK")"; REAL_SUPPORT="$(abspath "$REAL_SUPPORT")"
ROOT="$WORK/timeline"
export CANDID_RUN_DIR="$WORK/run"
SOCK="$CANDID_RUN_DIR/core.sock"
QA="$OUT/qa"

# ---- 自查：任何一条不满足就退出，什么都不做 ----
case "$ROOT" in *"Application Support/Candid/timeline"*) die "--root 指向真实资料库：$ROOT" ;; esac
case "$CANDID_RUN_DIR" in ""|*"Application Support/Candid/run"*) die "必须用自己的 CANDID_RUN_DIR，而不是 $CANDID_RUN_DIR" ;; esac
case "$WORK/" in "$REAL_SUPPORT/"*|"$REPO/"*) die "--work 不能在真实支持目录或仓库里：$WORK" ;; esac
case "$OUT/" in "$REAL_SUPPORT/"*|"$REPO/"*) die "--out 不能在真实支持目录或仓库里（输出含真实数据）：$OUT" ;; esac
[[ ${#SOCK} -le 100 ]] || die "运行目录路径太长，套接字超过 100 字节：$SOCK（换个短的 --work）"
[[ -f "$SOURCE/timeline.sqlite" ]] || die "找不到资料库：$SOURCE/timeline.sqlite"
[[ -z "$(ls -A "$WORK" 2>/dev/null)" ]] || die "--work 必须是空目录或不存在：$WORK"
command -v sqlite3 >/dev/null || die "需要 sqlite3"
mkdir -p "$OUT" "$WORK"; chmod 700 "$OUT" "$WORK"

CORE_PID=""; APP_PID=""; DEMO_BEFORE="$WORK/.demo-before"
STARTED="$(date '+%Y-%m-%d %H:%M:%S')"; TODAY="$(date +%Y-%m-%d)"
NOTES=()
note() { NOTES+=("$1"); echo "smoke: $1"; }

stop_pid() {  # pid seconds
  local pid="$1" wait="$2"
  [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null || return 0
  kill -TERM "$pid" 2>/dev/null || true
  for _ in $(seq $((wait * 10))); do kill -0 "$pid" 2>/dev/null || return 0; sleep 0.1; done
  kill -KILL "$pid" 2>/dev/null || true
}
cleanup() {
  local code=$?
  set +e
  if [[ -n "$APP_PID" ]]; then
    pkill -TERM -P "$APP_PID" 2>/dev/null
    stop_pid "$APP_PID" 5
  fi
  stop_pid "$CORE_PID" 10
  # App 在隔离模式下可能在 $TMPDIR 建 candid-timeline-demo-*，只删这次新出现的。
  if [[ -f "$DEMO_BEFORE" ]]; then
    for d in "$TMP"/candid-timeline-demo-*; do
      [[ -d "$d" ]] && ! grep -qxF "$d" "$DEMO_BEFORE" && rm -rf "$d"
    done
  fi
  defaults delete "$QA_BUNDLE_ID" >/dev/null 2>&1
  if [[ $KEEP -eq 0 ]]; then rm -rf "$WORK"; echo "smoke: 已删除副本 $WORK"; else echo "smoke: 副本保留在 $WORK"; fi
  echo "smoke: 输出在 $OUT"
  exit $code
}
trap cleanup EXIT
trap 'exit 130' INT TERM

write_meta() {
  python3 - "$OUT/meta.json" "${NOTES[@]+"${NOTES[@]}"}" <<PY
import json, sys
meta = {"started": "$STARTED", "today": "$TODAY", "commit": "$(git -C "$REPO" rev-parse --short HEAD 2>/dev/null)",
        "副本大小": "$(du -sh "$ROOT" 2>/dev/null | cut -f1)", "备份耗时秒": "${COPY_SECONDS:-}",
        "后台处理档位": "${PACE_NOTE:-}", "核心启动秒": "${CORE_SECONDS:-}", "App 连上副本核心": "${APP_ATTACHED:-否}",
        "结束": "$(date '+%Y-%m-%d %H:%M:%S')", "notes": sys.argv[2:]}
json.dump(meta, open(sys.argv[1], "w"), ensure_ascii=False, indent=1)
PY
}

# ---- 1. 拷副本 ----
mkdir -p "$ROOT" "$CANDID_RUN_DIR" "$QA"; chmod 700 "$CANDID_RUN_DIR"
avail_kb="$(df -k "$WORK" | awk 'NR==2 {print $4}')"
db_kb="$(du -k "$SOURCE/timeline.sqlite" | cut -f1)"
[[ "$avail_kb" -gt $((db_kb * 2)) ]] || die "磁盘空间不够放数据库副本"
SRC_URI="$(python3 -c 'import sys, urllib.parse; print("file:" + urllib.parse.quote(sys.argv[1]) + "?mode=ro")' "$SOURCE/timeline.sqlite")"
echo "smoke: 一致性备份数据库（只读）→ $ROOT"
t0=$SECONDS
sqlite3 "$SRC_URI" ".backup \"$ROOT/timeline.sqlite\""
for item in blobs media memory store.json; do
  [[ -e "$SOURCE/$item" ]] && cp -c -R "$SOURCE/$item" "$ROOT/"
done
COPY_SECONDS=$((SECONDS - t0))
# The copy must never reach back into the real library: finished legacy media migrations record the real Hub's
# absolute path, and the core takes a write lock on that Hub's media database at start. Drop those records in the
# copy only (its media are already native), so the copy core touches nothing outside $ROOT.
sqlite3 "$ROOT/timeline.sqlite" "DELETE FROM media_migrations; DELETE FROM store_meta WHERE key='media.migration.pending';"

# ---- 2. 主链计数（副本，起核心之前） ----
python3 "$HELPER" counts --db "$ROOT/timeline.sqlite" --date "$TODAY" --out "$OUT/counts.json"
if [[ $KEEP_PACE -eq 0 ]]; then
  PACE_NOTE="副本原为 $(python3 "$HELPER" pace --db "$ROOT/timeline.sqlite" --set manual)，冒烟时改为 manual（不跑后台作业）"
else
  PACE_NOTE="保留副本原档位"
fi

# ---- 3. App 与核心 ----
if [[ -z "$APP" ]]; then
  echo "smoke: 构建本分支的 App"
  APP="$("$REPO/apps/macos/script/build_and_run.sh" --build-only | tail -1)"
fi
[[ -x "$APP/Contents/MacOS/Candid" ]] || die "App 不可用：$APP"
[[ -n "$CORE" ]] || CORE="$APP/Contents/Helpers/candid"
[[ -x "$CORE" ]] || die "核心不可用：$CORE"

echo "smoke: 起副本核心"
t0=$SECONDS
CANDID_REMOTE_PARALLEL="${CANDID_REMOTE_PARALLEL:-16}" nice -n 10 "$CORE" serve --root "$ROOT" --run-dir "$CANDID_RUN_DIR" --socket "$SOCK" --power battery \
  >"$CANDID_RUN_DIR/core.out" 2>"$CANDID_RUN_DIR/core.log" &
CORE_PID=$!
if ! python3 "$HELPER" health --socket "$SOCK" --wait 300 >/dev/null; then
  note "副本核心 300 秒内没有应答（日志只留在副本运行目录）"
  write_meta; python3 "$HELPER" report --out "$OUT"; exit 1
fi
CORE_SECONDS=$((SECONDS - t0))
python3 "$HELPER" queries --socket "$SOCK" --date "$TODAY" --out "$OUT/queries.json"

# App 副本：单独的 bundle ID，去掉 URL 协议和小组件，避免向系统登记成第二个 Candid。
QA_APP="$WORK/CandidSmoke.app"
cp -c -R "$APP" "$QA_APP"
PB=/usr/libexec/PlistBuddy
"$PB" -c "Set :CFBundleIdentifier $QA_BUNDLE_ID" -c "Set :CFBundleName CandidSmoke" "$QA_APP/Contents/Info.plist"
"$PB" -c "Delete :CFBundleURLTypes" "$QA_APP/Contents/Info.plist" 2>/dev/null || true
rm -rf "$QA_APP/Contents/PlugIns"
codesign --force --deep --sign - "$QA_APP" >/dev/null 2>&1

mkdir -p "$WORK/home" "$WORK/media-profile"
# 模型配置（只有服务商与分配，不含密钥）拷一份进临时用户目录，页面才和主人看到的一样显示「已配置模型」。
# 密钥在钥匙串里，App 副本签名不同、读取不弹窗，读不到就不调用。
AI_CONFIG="$REAL_SUPPORT/ai-providers/config.json"
if [[ -f "$AI_CONFIG" ]]; then
  mkdir -p "$WORK/home/Library/Application Support/Candid/ai-providers"
  cp "$AI_CONFIG" "$WORK/home/Library/Application Support/Candid/ai-providers/config.json"
  keyed="$(python3 -c 'import json,sys; c=json.load(open(sys.argv[1])); p=[x for x in c.get("providers",[]) if x.get("enabled")]; print(len(p), "个启用的服务商，其中", sum(1 for x in p if x.get("secret_ref")), "个需要密钥")' "$AI_CONFIG" 2>/dev/null || echo "?")"
  note "模型：${keyed}。App 副本读不到钥匙串，需要密钥的服务商在页面上算「未连接」，所以「尚未配置模型」提示可能与主人实际看到的不同"
fi
ls -d "$TMP"/candid-timeline-demo-* 2>/dev/null >"$DEMO_BEFORE" || true
echo "smoke: 起 App（QA 实例，不采集）"
env CFFIXED_USER_HOME="$WORK/home" CANDID_RUN_DIR="$CANDID_RUN_DIR" CANDID_CORE_BIN="$CORE" \
  "$QA_APP/Contents/MacOS/Candid" --qa-snapshot-dir "$QA" --media-profile "$WORK/media-profile" --floating-ball \
  >"$WORK/app.log" 2>&1 &
APP_PID=$!

if python3 "$HELPER" status --qa "$QA" --timeout 90 --out "$OUT/context-status-start.json" >/dev/null; then
  if pgrep -P "$APP_PID" -f "candid serve" >/dev/null; then
    note "App 自己起了核心，没有连上副本核心；截图不可信"
  else
    APP_ATTACHED="是（核心 pid $(python3 "$HELPER" health --socket "$SOCK")）"
  fi
else
  note "App 90 秒内没有回报状态"
fi

# ---- 4. 截图 ----
shoot() { python3 "$HELPER" shoot --qa "$QA" --timeout "$TIMEOUT" --log "$OUT/shots.json" "$@" || true; }
shoot --name today --command "page today"
shoot --name today-1440x900 --command "size 1440x900" --command "page today"
# 整理过的一段：播放头放到当天最长的已整理段中间，详情显示段名和主线。
shoot --name today-block-1440x900 --command "size 1440x900" --command "page today" --command "block"
shoot --name review --command "page review"
shoot --name about-me --command "page about-me"
shoot --name settings --command "page settings"
for page in general capture connections ai privacy data; do
  shoot --name "settings-$page" --command "size tall" --command "page settings" --command "settings $page"
done
shoot --name today-minimum --command "size minimum" --command "page today"
shoot --name today-block-minimum --command "size minimum" --command "page today" --command "block"
# 悬浮球、菜单栏和会议提问：「state …」只在 QA 实例里画出这个状态，不真的录音、不碰麦克风。
shoot_kind() { local kind="$1"; shift; python3 "$HELPER" shoot --qa "$QA" --timeout "$TIMEOUT" --min 1.5 --interval 0.8 --kind "$kind" --log "$OUT/shots.json" "$@" || true; }
for state in recording audio paused problem; do
  shoot_kind menushot --name "menu-$state" --command "menu state $state"
  shoot_kind iconshot --name "icon-$state" --command "menu state $state"
done
shoot_kind ballshot --name ball-idle --command "ball state clear" --command "ball close"
shoot_kind ballshot --name ball-audio --command "ball state audio"
shoot_kind ballshot --name ball-problem --command "ball state problem"
shoot_kind ballshot --name ball-voice --command "ball state clear" --command "ball voice listening 帮我把刚才会上定的三档价格整理成一段话，发给周夏"
shoot_kind ballshot --name ball-voice-failed --command "ball voice failed"
shoot_kind callshot --name call --command "ball voice clear"
shoot_kind ballshot --name ball-open --command "ball call clear" --command "ball voice clear" --command "ball open"
shoot_kind ballshot --name ball-open-audio --command "ball state audio"
shoot_kind ballshot --name ball-open-note --command "ball state clear" --command "ball close" --command "ball note"
shoot_kind ballshot --name ball-voice-result --command "ball close" --command "ball voice result 帮我把刚才会上定的三档价格整理成一段话，发给周夏"
shoot_kind ballshot --name ball-dock-left --command "ball close" --command "ball dock left" --command "ball state audio"
send_line() { python3 - "$QA" "$1" <<'PY'
import os, sys, time
from pathlib import Path
qa, line = Path(sys.argv[1]), sys.argv[2]
r = qa / "request"
for _ in range(100):
    if not r.exists(): break
    time.sleep(0.1)
(qa / ".request.tmp").write_text(line + "\n"); os.replace(qa / ".request.tmp", r)
PY
}
send_line "ball state clear"; send_line "ball dock right"; send_line "menu state clear"
# 资料页：列表与几种详情（最新的录音、带会议结论的录音、还没转写的录音、文件）。
shoot --name library --command "page library"
for kind in audio facts pending image; do
  shoot --name "library-$kind" --command "page library" --command "media $kind"
done
for f in "$QA"/*.png; do [[ "$(basename "$f")" == _probe.png ]] || mv "$f" "$OUT/"; done
python3 - "$OUT/shots.json" "$QA" "$OUT" <<'PY'
import json, sys
p = sys.argv[1]
items = json.load(open(p))
for s in items:
    if s.get("file"): s["file"] = s["file"].replace(sys.argv[2], sys.argv[3])
json.dump(items, open(p, "w"), ensure_ascii=False, indent=1)
PY
python3 "$HELPER" status --qa "$QA" --timeout 15 --out "$OUT/context-status.json" >/dev/null || note "结束时 App 没有回报状态"
if python3 -c 'import json,sys; sys.exit(0 if json.load(open(sys.argv[1])).get("recording") is False else 1)' "$OUT/context-status.json" 2>/dev/null; then
  :
else
  note "App 报告的记录状态不是「暂停」，请检查"
fi
rm -rf "$QA"

# ---- 5. 报告 ----
write_meta
python3 "$HELPER" report --out "$OUT"
echo "smoke: 报告 $OUT/report.md"

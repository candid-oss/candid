#!/usr/bin/env python3
"""实机冒烟的辅助：计数、查询副本核心、等页面稳定后截图、写报告。

由 scripts/smoke_real_copy.sh 调用，不单独使用。只读副本或副本核心；输出只含计数、状态码、字节数、耗时，
不含任何内容文字、人名或窗口名。
"""

import argparse
import datetime as dt
import hashlib
import http.client
import json
import os
import socket
import sqlite3
import sys
import time
from pathlib import Path

REAL_TIMELINE = "Application Support/Candid/timeline"
REPO = Path(__file__).resolve().parent.parent


def refuse_real(path: str) -> None:
    if REAL_TIMELINE in str(Path(path).resolve()):
        sys.exit(f"拒绝：{path} 指向真实资料库，只能用副本。")


def day_bounds(date: str) -> tuple[int, int]:
    start = dt.datetime.strptime(date, "%Y-%m-%d").astimezone()
    end = start + dt.timedelta(days=1)
    return int(start.timestamp() * 1000), int(end.timestamp() * 1000)


def ms_text(ms) -> str | None:
    if ms is None:
        return None
    return dt.datetime.fromtimestamp(ms / 1000).astimezone().strftime("%Y-%m-%d %H:%M")


# ---------- 计数（副本库，只读） ----------

def counts(db_path: str, date: str) -> dict:
    refuse_real(db_path)
    db = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    q = lambda sql, *a: db.execute(sql, a).fetchall()
    start, end = day_bounds(date)
    out: dict = {"date": date, "schema_version": q("PRAGMA user_version")[0][0]}

    jobs: dict = {}
    for kind, state, n in q("SELECT kind, state, COUNT(*) FROM jobs GROUP BY kind, state"):
        jobs.setdefault(kind, {"all": {}, "today": {}, "last_done": None, "errors": {}})["all"][state] = n
    for kind, state, n in q("SELECT kind, state, COUNT(*) FROM jobs WHERE created_ms >= ? AND created_ms < ? GROUP BY kind, state", start, end):
        jobs.setdefault(kind, {"all": {}, "today": {}, "last_done": None, "errors": {}})["today"][state] = n
    for kind, last in q("SELECT kind, MAX(updated_ms) FROM jobs WHERE state='done' GROUP BY kind"):
        jobs[kind]["last_done"] = ms_text(last)
    # error_code 是核心写的代号或固定提示（如 feature_disabled），不是用户内容。
    for kind, code, n in q("SELECT kind, COALESCE(error_code,'-'), COUNT(*) FROM jobs WHERE state IN ('failed','cancelled') GROUP BY kind, error_code"):
        jobs[kind]["errors"][code] = n
    out["jobs"] = jobs

    meta = dict(q("SELECT key, value FROM store_meta WHERE key IN ('features.settings/1','workflows.organization/1','power.pace/1')"))
    catalog = json.loads((REPO / "core/workflows/catalog.json").read_text())
    saved = json.loads(meta.get("features.settings/1") or '{"items":{}}').get("items", {})
    features = {}
    for f in catalog["features"]:
        if f.get("implemented") and f.get("mode") != "agent":
            fid = f["id"]
            if fid in saved:
                features[fid] = {"enabled": bool(saved[fid].get("enabled")), "from": "已存"}
            else:
                features[fid] = {"enabled": bool(f.get("default_enabled")), "from": "默认"}
    out["features"] = features
    org = meta.get("workflows.organization/1")
    out["organization_enabled"] = json.loads(org) is not False if org else True
    out["power_pace"] = meta.get("power.pace/1") or "saver（未设置，默认）"

    tables = [r[0] for r in q("SELECT name FROM sqlite_master WHERE type='table' AND (name='memories' OR name LIKE 'memory\\_%' ESCAPE '\\') ORDER BY name")]
    out["memory_tables"] = {t: q(f'SELECT COUNT(*) FROM "{t}"')[0][0] for t in tables}

    main_tables = ["events", "blobs", "text_chunks", "excerpts", "blocks", "episodes", "conversations", "messages",
                   "items", "entities", "entity_mentions", "ai_calls"]
    present = {r[0] for r in q("SELECT name FROM sqlite_master WHERE type='table'")}
    out["tables"] = {t: q(f'SELECT COUNT(*) FROM "{t}"')[0][0] for t in main_tables if t in present}

    out["events_today"] = dict(q("SELECT kind, COUNT(*) FROM events WHERE start_ms >= ? AND start_ms < ? GROUP BY kind ORDER BY 2 DESC", start, end))
    gap = "kind='coverage.gap'"
    out["coverage_gap"] = {
        "today": q(f"SELECT COUNT(*) FROM events WHERE {gap} AND start_ms >= ? AND start_ms < ?", start, end)[0][0],
        "today_open_ended": q(f"SELECT COUNT(*) FROM events WHERE {gap} AND start_ms >= ? AND start_ms < ? AND end_ms IS NULL", start, end)[0][0],
        "all": q(f"SELECT COUNT(*) FROM events WHERE {gap}")[0][0],
        "all_open_ended": q(f"SELECT COUNT(*) FROM events WHERE {gap} AND end_ms IS NULL")[0][0],
    }
    return out


def set_pace(db_path: str, pace: str) -> str:
    refuse_real(db_path)
    db = sqlite3.connect(db_path)
    row = db.execute("SELECT value FROM store_meta WHERE key='power.pace/1'").fetchone()
    db.execute("INSERT OR REPLACE INTO store_meta VALUES('power.pace/1', ?)", (pace,))
    db.commit()
    return row[0] if row else "saver（未设置，默认）"


# ---------- 副本核心（本地通道，Unix 套接字） ----------

class UnixHTTP(http.client.HTTPConnection):
    def __init__(self, path: str, timeout: float):
        super().__init__("localhost", timeout=timeout)
        self.path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(self.timeout)
        self.sock.connect(self.path)


def call(sock: str, method: str, path: str, body: dict | None = None, timeout: float = 60) -> tuple[int, bytes, float]:
    conn = UnixHTTP(sock, timeout)
    data = json.dumps(body).encode() if body is not None else None
    t0 = time.monotonic()
    conn.request(method, path, body=data, headers={"Content-Type": "application/json"} if data else {})
    resp = conn.getresponse()
    payload = resp.read()
    ms = (time.monotonic() - t0) * 1000
    conn.close()
    return resp.status, payload, ms


def health(sock: str) -> int | None:
    try:
        status, payload, _ = call(sock, "GET", "/health", timeout=2)
        v = json.loads(payload)
        return v.get("pid") if status == 200 and v.get("ok") else None
    except (OSError, ValueError, http.client.HTTPException):
        return None


def shape(value) -> dict:
    """数组只给长度，带 items 的对象给条数；只保留状态码、错误代号这类枚举值。"""
    out: dict = {}
    if not isinstance(value, dict):
        return out
    for k, v in value.items():
        if isinstance(v, list):
            out[k] = len(v)
        elif isinstance(v, dict) and isinstance(v.get("items"), list):
            out[k] = len(v["items"])
        elif k in ("state", "code") and isinstance(v, str) and len(v) <= 40:
            out[k] = v
        elif k == "error" and isinstance(v, dict) and isinstance(v.get("code"), str):
            out["error.code"] = v["code"]
        elif k == "error" and isinstance(v, str) and len(v) <= 40 and v.isascii():
            out["error"] = v
    return out


def queries(sock: str, date: str) -> dict:
    out = {}
    for name, body in [("today", {"action": "today", "date": date}),
                       ("day_blocks", {"action": "day_blocks", "date": date}),
                       ("about_me", {"action": "about_me", "level": "line"}),
                       ("coldstart", {"action": "coldstart"})]:
        try:
            status, payload, ms = call(sock, "POST", "/local/context", body)
            try:
                summary = shape(json.loads(payload))
            except ValueError:
                summary = {}
            out[name] = {"status": status, "bytes": len(payload), "ms": round(ms), "shape": summary}
        except (OSError, http.client.HTTPException) as e:
            out[name] = {"status": None, "bytes": 0, "ms": None, "shape": {"error": type(e).__name__}}
    return out


# ---------- App 截图（--qa-snapshot-dir 命令文件） ----------

def send(qa: Path, line: str, wait: float = 10) -> None:
    request = qa / "request"
    deadline = time.monotonic() + wait
    while request.exists() and time.monotonic() < deadline:
        time.sleep(0.1)
    tmp = qa / ".request.tmp"
    tmp.write_text(line + "\n")
    os.replace(tmp, request)


def probe(qa: Path, name: str, wait: float = 10, kind: str = "shot") -> bytes | None:
    target = qa / f"{name}.png"
    target.unlink(missing_ok=True)
    send(qa, f"{kind} {name}")
    deadline = time.monotonic() + wait
    last = -1
    while time.monotonic() < deadline:
        if target.exists():
            size = target.stat().st_size
            if size > 0 and size == last:
                return target.read_bytes()
            last = size
        time.sleep(0.2)
    return None


def shoot(qa: Path, name: str, commands: list[str], minimum: float, timeout: float, interval: float,
          kind: str = "shot", animated: bool = False) -> dict:
    """发命令后反复截图，连续两张完全相同（且已过最短等待）算页面加载完；超过时限按「超时」记，保留最后一张。
    kind 选截哪个：shot 主窗口，ballshot 悬浮球与面板，menushot 菜单栏面板，iconshot 菜单栏图标，callshot 球上的会议提问。"""
    for line in commands:
        send(qa, line)
    t0 = time.monotonic()
    prev = None
    shots = 0
    state = "超时"
    while True:
        data = probe(qa, "_probe", kind=kind)
        elapsed = time.monotonic() - t0
        if data is None:
            state = "没截到"
            break
        shots += 1
        if animated and elapsed >= minimum:
            state = "动画单帧"
            break
        digest = hashlib.sha256(data).hexdigest()
        if digest == prev and elapsed >= minimum:
            state = "稳定"
            break
        prev = digest
        if elapsed >= timeout:
            break
        time.sleep(interval)
    final = qa / f"{name}.png"
    if (qa / "_probe.png").exists():
        os.replace(qa / "_probe.png", final)
    return {"name": name, "file": str(final) if final.exists() else None, "state": state,
            "seconds": round(time.monotonic() - t0, 1), "probes": shots}


def context_status(qa: Path, timeout: float) -> dict | None:
    target = qa / "context-status.json"
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        target.unlink(missing_ok=True)
        send(qa, "context status")
        inner = time.monotonic() + 3
        while time.monotonic() < inner:
            if target.exists():
                try:
                    v = json.loads(target.read_text())
                except ValueError:
                    v = None
                if v and v.get("qa_source") == "core":
                    # 只留状态与计数。
                    return {k: v.get(k) for k in ("page", "qa_source", "recording", "model_configured", "blocks", "entries", "prompts_available", "events", "load_error")}
            time.sleep(0.2)
    return None


# ---------- 报告 ----------

def table(rows: list[list], head: list[str]) -> str:
    lines = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    lines += ["| " + " | ".join("" if c is None else str(c) for c in r) + " |" for r in rows]
    return "\n".join(lines)


def states(d: dict) -> str:
    order = ["queued", "running", "done", "failed", "cancelled"]
    return " ".join(f"{s}:{d[s]}" for s in order if d.get(s)) or "—"


def report(out: Path) -> str:
    meta = json.loads((out / "meta.json").read_text())
    c = json.loads((out / "counts.json").read_text()) if (out / "counts.json").exists() else None
    qs = json.loads((out / "queries.json").read_text()) if (out / "queries.json").exists() else {}
    shots = json.loads((out / "shots.json").read_text()) if (out / "shots.json").exists() else []
    md = [f"# 实机冒烟报告 {meta.get('started')}", "",
          "独立资料库副本上的核心与 App。本报告只含计数、状态码、字节数和耗时。真实资料库的截图只留在本机。", ""]
    md += ["## 运行", "", table([[k, v] for k, v in meta.items() if k != "notes"], ["项", "值"]), ""]
    for note in meta.get("notes", []):
        md.append(f"- {note}")
    md.append("")

    md += ["## 截图", "", "静态页面连续两张相同算加载完，超时保留最后一张。持续滚动的语音输入截取一帧，标记为「动画单帧」。", ""]
    md += [table([[s["name"], s["state"], s["seconds"], s["probes"], s["file"]] for s in shots], ["页面", "结果", "秒", "截图次数", "文件"]), ""]
    status = json.loads((out / "context-status.json").read_text()) if (out / "context-status.json").exists() else None
    if status:
        md += ["App 自报（`context status`，结束时）：" + "，".join(f"{k}={v}" for k, v in status.items()), ""]

    md += ["## 副本核心查询（本地通道 POST /local/context）", ""]
    md += [table([[n, q["status"], q["bytes"], q["ms"], ", ".join(f"{k}={v}" for k, v in q["shape"].items()) or "—"]
                  for n, q in qs.items()], ["查询", "状态码", "字节", "毫秒", "结构（条数或枚举）"]), ""]

    if c:
        md += [f"## 主链计数（副本，起核心之前；表结构版本 {c['schema_version']}，今天 = {c['date']}）", ""]
        md += ["### 整理功能开关", "", f"整理总开关：{'开' if c['organization_enabled'] else '关'}；后台处理档位：{c['power_pace']}", ""]
        md += [table([[k, "开" if v["enabled"] else "关", v["from"]] for k, v in c["features"].items()], ["功能", "状态", "来源"]), ""]
        md += ["### 作业（按种类、状态）", ""]
        rows = [[k, states(v["today"]), states(v["all"]), v["last_done"] or "—",
                 " ".join(f"{e}:{n}" for e, n in sorted(v["errors"].items(), key=lambda x: -x[1])[:3]) or "—"]
                for k, v in sorted(c["jobs"].items())]
        md += [table(rows, ["种类", "今天", "全部", "最后完成", "失败/取消原因（前三）"]), ""]
        g = c["coverage_gap"]
        md += ["### 缺口 coverage.gap", "",
               table([["今天", g["today"], g["today_open_ended"]], ["全部", g["all"], g["all_open_ended"]]], ["范围", "条数", "其中没有结束时间"]), ""]
        md += ["### 记忆相关表行数", "", table([[k, v] for k, v in c["memory_tables"].items()], ["表", "行数"]), ""]
        md += ["### 其他主表行数", "", table([[k, v] for k, v in c["tables"].items()], ["表", "行数"]), ""]
        md += ["### 今天的事件（按种类）", "", table([[k, v] for k, v in c["events_today"].items()], ["种类", "条数"]), ""]
    text = "\n".join(md)
    (out / "report.md").write_text(text)
    return text


def main() -> None:
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest="cmd", required=True)
    a = sub.add_parser("counts"); a.add_argument("--db", required=True); a.add_argument("--date", required=True); a.add_argument("--out", required=True)
    a = sub.add_parser("pace"); a.add_argument("--db", required=True); a.add_argument("--set", required=True)
    a = sub.add_parser("health"); a.add_argument("--socket", required=True); a.add_argument("--wait", type=float, default=0)
    a = sub.add_parser("queries"); a.add_argument("--socket", required=True); a.add_argument("--date", required=True); a.add_argument("--out", required=True)
    a = sub.add_parser("shoot"); a.add_argument("--qa", required=True); a.add_argument("--name", required=True)
    a.add_argument("--command", action="append", default=[]); a.add_argument("--min", type=float, default=3)
    a.add_argument("--timeout", type=float, default=30); a.add_argument("--interval", type=float, default=1.5)
    a.add_argument("--log", required=True); a.add_argument("--kind", default="shot", choices=["shot", "ballshot", "menushot", "iconshot", "callshot"])
    a.add_argument("--animated", action="store_true")
    a = sub.add_parser("status"); a.add_argument("--qa", required=True); a.add_argument("--timeout", type=float, default=60); a.add_argument("--out", required=True)
    a = sub.add_parser("report"); a.add_argument("--out", required=True)
    args = p.parse_args()

    if args.cmd == "counts":
        Path(args.out).write_text(json.dumps(counts(args.db, args.date), ensure_ascii=False, indent=1))
    elif args.cmd == "pace":
        print(set_pace(args.db, args.set))
    elif args.cmd == "health":
        deadline = time.monotonic() + args.wait
        while True:
            pid = health(args.socket)
            if pid or time.monotonic() >= deadline:
                break
            time.sleep(0.5)
        if not pid:
            sys.exit(1)
        print(pid)
    elif args.cmd == "queries":
        Path(args.out).write_text(json.dumps(queries(args.socket, args.date), ensure_ascii=False, indent=1))
    elif args.cmd == "shoot":
        result = shoot(Path(args.qa), args.name, args.command, args.min, args.timeout, args.interval, args.kind, args.animated)
        log = Path(args.log)
        items = json.loads(log.read_text()) if log.exists() else []
        log.write_text(json.dumps(items + [result], ensure_ascii=False, indent=1))
        print(f"{result['name']}: {result['state']} {result['seconds']}s")
    elif args.cmd == "status":
        v = context_status(Path(args.qa), args.timeout)
        if v is None:
            sys.exit(1)
        Path(args.out).write_text(json.dumps(v, ensure_ascii=False, indent=1))
        print(json.dumps(v, ensure_ascii=False))
    elif args.cmd == "report":
        report(Path(args.out))


if __name__ == "__main__":
    main()

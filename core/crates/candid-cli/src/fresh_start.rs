//! `candid fresh-start`: archive the library whole and start a new one with only the last few days
//! (docs/data-migration.md#fresh-start). Like restore and move-root it needs the core stopped; the App stops it,
//! runs this with `--json` and starts again.
//!
//! - `--dry-run` reads the library (also while a core serves it) and reports what would be kept and what organizing
//!   it would cost. Nothing changes.
//! - Without it: the library directory is renamed to `<name>-archive-<time>` next to itself (same volume, instant,
//!   nothing copied), its database and identity are made read-only, and a new library is built at the old path
//!   from the archive's last N days. Originals are hard links into the archive. Any failure renames the archive
//!   back, so the library is exactly as before.
//! - `--process` also starts the first processing run in the new library (the user asked for both in one step).
//! - `--undo` swaps back: the new library is set aside as `<name>-fresh-<time>` (kept), the archive becomes the
//!   library again and writable.

use crate::migrate::{created_by, default_support, lock_root, mkdirs, open_source, stamp};
use candid_store::fresh_start::{self, ARCHIVE_MARKER, DEFAULT_DAYS, MAX_DAYS};
use candid_store::{Clock, TimelineStore};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

type Res<T> = std::result::Result<T, String>;

struct Options {
    support: PathBuf,
    days: u32,
    dry_run: bool,
    undo: bool,
    process: bool,
    json: bool,
}

fn parse(args: &[String]) -> Res<Options> {
    let mut o = Options {
        support: default_support().unwrap_or_default(),
        days: DEFAULT_DAYS,
        dry_run: false,
        undo: false,
        process: false,
        json: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--days" => {
                o.days = it.next().and_then(|v| v.parse().ok()).filter(|d| (1..=MAX_DAYS).contains(d))
                    .ok_or(format!("--days 需要 1 到 {MAX_DAYS} 之间的整数"))?;
            }
            "--support" => o.support = candid_store::data_root::standardize(Path::new(it.next().ok_or("--support 需要一个目录")?)),
            "--dry-run" => o.dry_run = true,
            "--undo" => o.undo = true,
            "--process" => o.process = true,
            "--json" => o.json = true,
            other => return Err(format!("fresh-start 没有参数 {other}")),
        }
    }
    if o.support.as_os_str().is_empty() {
        return Err("无法确定数据目录，请用 --support 指定。".into());
    }
    if o.undo && (o.dry_run || o.process) {
        return Err("--undo 不能和 --dry-run、--process 一起用".into());
    }
    Ok(o)
}

/// Progress as one JSON line per phase (`--json`) or a line on stderr.
fn phase(json: bool, name: &str) {
    if json {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", json!({"phase": name, "done": 0, "total": 1}));
        let _ = out.flush();
    } else {
        let label = match name {
            "prepare" => "检查资料库",
            "archive" => "归档原资料库",
            "import" => "导入最近几天",
            "process" => "开始首次整理",
            "undo" => "换回原资料库",
            other => other,
        };
        eprintln!("{label}…");
    }
}

/// The library directory itself: the support folder's `timeline`, or where `move-root` pointed it.
fn library(support: &Path) -> Res<PathBuf> {
    let link = support.join("timeline");
    let meta = fs::symlink_metadata(&link).map_err(|_| format!("没有找到时间线库：{}", link.display()))?;
    let root = if meta.file_type().is_symlink() {
        fs::canonicalize(&link).map_err(|e| format!("{} 指向的位置不可用：{e}", link.display()))?
    } else {
        link
    };
    if !root.join("timeline.sqlite").is_file() || !root.join("store.json").is_file() {
        return Err(format!("{} 里没有时间线库", root.display()));
    }
    Ok(root)
}

fn sibling(root: &Path, label: &str) -> PathBuf {
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "timeline".into());
    root.with_file_name(format!("{name}-{label}-{}", stamp()))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}
#[cfg(not(unix))]
fn set_mode(path: &Path, mode: u32) {
    if let Ok(meta) = fs::metadata(path) {
        let mut p = meta.permissions();
        p.set_readonly(mode & 0o200 == 0);
        let _ = fs::set_permissions(path, p);
    }
}

fn dry_run(o: &Options) -> Res<Value> {
    let root = library(&o.support)?;
    let db = open_source(&root.join("timeline.sqlite"))?;
    let mut plan = fresh_start::plan(&db, o.days, &Clock::default()).map_err(|e| e.message())?;
    plan["library"] = json!(root.display().to_string());
    Ok(plan)
}

fn start(o: &Options) -> Res<Value> {
    let root = library(&o.support)?;
    phase(o.json, "prepare");
    // The App stops its core just before running this: wait for it to let go of the library.
    drop(lock_root(&root)?);
    // Opening it once the normal way upgrades an older schema and folds the WAL into the database, so the archive
    // is one self-contained file at the current version. It also refuses while a core holds the library.
    {
        let mut store = TimelineStore::open(&root, &created_by(), false, Clock::default()).map_err(|e| match e {
            candid_store::TimelineError::Locked => "Candid 的核心正在使用这个库。请先退出 Candid App，或在 App 里操作。".to_string(),
            e => format!("资料库打不开：{}", e.message()),
        })?;
        store.truncate_wal();
        store.close();
    }
    let lock = lock_root(&root)?;
    if let Ok(c) = rusqlite::Connection::open(root.join("timeline.sqlite")) {
        let _ = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    }
    phase(o.json, "archive");
    let archive = sibling(&root, "archive");
    fs::rename(&root, &archive).map_err(|e| format!("无法归档 {}：{e}", root.display()))?;
    let clock = Clock::default();
    let from = fresh_start::window_start(&clock, o.days);
    phase(o.json, "import");
    let built = mkdirs(&root).and_then(|_| {
        fresh_start::import(&archive, &root, from, o.days, &created_by(), clock.clone()).map_err(|e| e.message())
    });
    let summary = match built {
        Ok(summary) => summary,
        Err(error) => {
            let _ = fs::remove_dir_all(&root);
            return match fs::rename(&archive, &root) {
                Ok(()) => Err(format!("{error}\n没有改动，资料库仍在 {}", root.display())),
                Err(e) => Err(format!("{error}\n原资料库在 {}（没能移回：{e}）", archive.display())),
            };
        }
    };
    drop(lock);
    // The archive is kept as it was, read-only: the core refuses to open it as a library by mistake.
    let marker = json!({
        "archived_at": chrono::Local::now().to_rfc3339(),
        "candid_version": candid_service::VERSION,
        "replaced_by": root.display().to_string(),
        "kept_days": o.days,
        "kept_from_ms": from,
    });
    fs::write(archive.join(ARCHIVE_MARKER), candid_store::json::pretty(&marker).as_bytes()).map_err(|e| e.to_string())?;
    for file in ["timeline.sqlite", "store.json", ARCHIVE_MARKER] {
        set_mode(&archive.join(file), 0o400);
    }
    let _ = fs::remove_file(archive.join("timeline.sqlite-wal"));
    let _ = fs::remove_file(archive.join("timeline.sqlite-shm"));
    let mut result = json!({
        "library": root.display().to_string(),
        "archive": archive.display().to_string(),
        "days": o.days,
        "from_ms": from,
        "kept": summary["kept"],
        "files": summary["files"],
        "missing_originals": summary["missing_originals"],
    });
    if o.process {
        phase(o.json, "process");
        let mut store = TimelineStore::open(&root, &created_by(), false, Clock::default()).map_err(|e| e.message())?;
        let run = store.fresh_start_start(None);
        store.close();
        result["process"] = match run {
            Ok(status) => json!({"state": status["state"], "estimate": status["estimate"]}),
            // Without a model the library is still fresh; the App asks for a model and starts the run later.
            Err(e) => json!({"state": "not_started", "reason": e.code(), "detail": e.message()}),
        };
    }
    Ok(result)
}

fn undo(o: &Options) -> Res<Value> {
    let root = library(&o.support)?;
    let archive = fresh_start::recorded_archive(&root).map_err(|e| e.message())?
        .ok_or("这个资料库不是由「重新开始」建的，没有可以换回的归档")?;
    if !archive.join("timeline.sqlite").is_file() {
        return Err(format!("归档不在原处：{}", archive.display()));
    }
    phase(o.json, "undo");
    let lock = lock_root(&root)?;
    let aside = sibling(&root, "fresh");
    fs::rename(&root, &aside).map_err(|e| format!("无法移开 {}：{e}", root.display()))?;
    drop(lock);
    for file in ["timeline.sqlite", "store.json"] {
        set_mode(&archive.join(file), 0o600);
    }
    set_mode(&archive.join(ARCHIVE_MARKER), 0o600);
    if let Err(e) = fs::rename(&archive, &root) {
        let _ = fs::rename(&aside, &root);
        return Err(format!("无法换回归档：{e}；资料库没有变化"));
    }
    let _ = fs::remove_file(root.join(ARCHIVE_MARKER));
    let mut store = TimelineStore::open(&root, &created_by(), false, Clock::default())
        .map_err(|e| format!("换回的资料库打不开：{}；新资料库保留在 {}", e.message(), aside.display()))?;
    store.close();
    Ok(json!({"library": root.display().to_string(), "set_aside": aside.display().to_string()}))
}

pub fn run(args: &[String]) -> i32 {
    let o = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let result = if o.dry_run { dry_run(&o) } else if o.undo { undo(&o) } else { start(&o) };
    match result {
        Ok(mut summary) => {
            if o.json {
                summary["ok"] = json!(true);
                println!("{summary}");
            } else {
                println!("{}", candid_store::json::pretty(&summary));
            }
            0
        }
        Err(e) => {
            if o.json {
                println!("{}", json!({"ok": false, "error": e}));
            }
            let _ = writeln!(std::io::stderr(), "{e}");
            1
        }
    }
}

//! Fresh start: a new library that keeps only the last few days of an existing one (docs/specs/storage.md#fresh-start).
//!
//! The old library is archived whole by the caller (`candid fresh-start` renames the directory and makes it
//! read-only). This module builds the new library from that archive: settings, sources and connector checkpoints
//! are carried over in full, raw records (events with their text, originals, threads, media and AI chats) only from
//! the first kept day on, and nothing derived (conversations, excerpts, blocks, items, people, memory, jobs): the
//! first processing run ([`run`]) rebuilds those from the kept days in one go. Record identifiers and ingest
//! sequence numbers are kept, so the archive can later be backfilled into the new library without collisions.

pub mod run;

use crate::clock::Clock;
use crate::schema::SCHEMA_VERSION;
use crate::{Result, TimelineError, TimelineStore};
use chrono::Days;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Where the new library records its archive and window (`store_meta`).
pub const ARCHIVE_KEY: &str = "fresh_start.archive/1";
/// Written into the archived directory, next to its database.
pub const ARCHIVE_MARKER: &str = "ARCHIVED.json";
pub const DEFAULT_DAYS: u32 = 3;
pub const MAX_DAYS: u32 = 30;

/// Settings and state that belong to the user or to a connector, not to a derived layer. Everything else in
/// `store_meta` (scan cursors, per-window excerpt state, people nodes, curated revisions) is rebuilt.
const KEPT_META: &[&str] = &[
    "models.", "features.settings/", "workflows.organization/", "workflows.settings/", "workflows.approval/",
    "workflows.speakers.", "workflows.drafts.migrated/", "media.recognize/", "voice.", "voiceprints.",
    "power.", "desktop.", "connectors.", "budget.", "automation.config", "access_log_params",
    "rank_weights", "conversion.",
];

/// Tables carried over whole: settings, sources, connector checkpoints, user corrections and deletions.
const WHOLE_TABLES: &[&str] = &[
    "sources", "source_cursors", "ai_providers", "ai_models", "ai_roles", "clients", "tombstones", "corrections",
    "media_deleted", "media_migrations", "record_revisions", "record_selected", "record_audit",
    "agent_session_entries", "agent_file_counts", "agent_chat_summaries",
];

/// The first millisecond kept: the start of the local day `days - 1` days before today.
pub fn window_start(clock: &Clock, days: u32) -> i64 {
    let days = days.clamp(1, MAX_DAYS);
    let today = clock.zone.local(clock.now_ms()).date();
    let first = today.checked_sub_days(Days::new(u64::from(days - 1))).unwrap_or(today);
    clock.zone.day_start(first)
}

fn fail(message: impl Into<String>) -> TimelineError {
    TimelineError::InvalidStore(message.into())
}

fn sql(e: rusqlite::Error) -> TimelineError {
    TimelineError::Database(e.to_string())
}

/// Opens an archived (or otherwise idle) library read-only without creating any file next to it.
pub fn open_archive(root: &Path) -> Result<Connection> {
    let db = root.join("timeline.sqlite");
    if !db.is_file() {
        return Err(fail(format!("{} 里没有时间线库", root.display())));
    }
    let wal = root.join("timeline.sqlite-wal");
    if fs::metadata(&wal).is_ok_and(|m| m.len() > 0) {
        return Err(fail("归档库还有未合并的日志，请先让 Candid 正常退出一次"));
    }
    let uri = format!("file:{}?mode=ro&immutable=1", uri_path(&db));
    Connection::open_with_flags(uri, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(sql)
}

fn uri_path(path: &Path) -> String {
    let mut out = String::new();
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The events kept from `from_ms` on: anything that started, ended or was ingested in the window, plus every event
/// they point to (a screenshot's parent, a transcript's recording, a prompt's work), so no reference dangles.
/// Media objects in the window come with their parts and the events projected from them.
fn select_kept(db: &Connection, schema: &str, from_ms: i64) -> rusqlite::Result<()> {
    db.execute_batch(&format!(
        "CREATE TEMP TABLE IF NOT EXISTS keep_events(event_id TEXT PRIMARY KEY);
         CREATE TEMP TABLE IF NOT EXISTS keep_media(id TEXT PRIMARY KEY);
         DELETE FROM keep_events; DELETE FROM keep_media;
         INSERT INTO keep_events SELECT event_id FROM {schema}.events WHERE COALESCE(end_ms,start_ms,ingested_ms)>={from_ms};
         INSERT OR IGNORE INTO keep_media SELECT id FROM {schema}.media_objects
           WHERE COALESCE(unixepoch(json_extract(metadata,'$.occurred_at')),unixepoch(json_extract(metadata,'$.imported_at')),0)*1000>={from_ms};
         INSERT OR IGNORE INTO keep_media SELECT substr(source_key,7) FROM {schema}.events
           WHERE event_id IN (SELECT event_id FROM keep_events) AND source_key GLOB 'media:*'
             AND substr(source_key,7) IN (SELECT id FROM {schema}.media_objects);"
    ))?;
    loop {
        let before: i64 = db.query_row("SELECT (SELECT COUNT(*) FROM keep_events)+(SELECT COUNT(*) FROM keep_media)", [], |r| r.get(0))?;
        db.execute_batch(&format!(
            "INSERT OR IGNORE INTO keep_media SELECT id FROM {schema}.media_parts WHERE recording_id IN (SELECT id FROM keep_media);
             INSERT OR IGNORE INTO keep_media SELECT recording_id FROM {schema}.media_parts WHERE id IN (SELECT id FROM keep_media)
               AND recording_id IN (SELECT id FROM {schema}.media_objects);
             INSERT OR IGNORE INTO keep_events SELECT event_id FROM {schema}.events WHERE source_key GLOB 'media:*'
               AND substr(source_key,7) IN (SELECT id FROM keep_media);
             INSERT OR IGNORE INTO keep_events SELECT ref FROM (
               SELECT e.parent_event_id AS ref FROM {schema}.events e WHERE e.event_id IN (SELECT event_id FROM keep_events)
               UNION SELECT json_extract(e.payload_json,'$.recording_event_id') FROM {schema}.events e WHERE e.event_id IN (SELECT event_id FROM keep_events)
               UNION SELECT json_extract(e.payload_json,'$.image_event_id') FROM {schema}.events e WHERE e.event_id IN (SELECT event_id FROM keep_events)
               UNION SELECT json_extract(e.payload_json,'$.prompt_event_id') FROM {schema}.events e WHERE e.event_id IN (SELECT event_id FROM keep_events))
             WHERE ref IN (SELECT event_id FROM {schema}.events);"
        ))?;
        let after: i64 = db.query_row("SELECT (SELECT COUNT(*) FROM keep_events)+(SELECT COUNT(*) FROM keep_media)", [], |r| r.get(0))?;
        if after == before {
            return Ok(());
        }
    }
}

/// What a fresh start would keep, read from a library without changing it (`candid fresh-start --dry-run`).
/// `db` is any read connection to the library, also one to a library a core is serving.
pub fn plan(db: &Connection, days: u32, clock: &Clock) -> Result<Value> {
    let from = window_start(clock, days);
    select_kept(db, "main", from).map_err(sql)?;
    let count = |q: &str| db.query_row(q, [], |r| r.get::<_, i64>(0)).map_err(sql);
    let first = db
        .query_row("SELECT MIN(COALESCE(start_ms,ingested_ms)) FROM events WHERE COALESCE(start_ms,ingested_ms)>0", [], |r| r.get::<_, Option<i64>>(0))
        .map_err(sql)?;
    let archived_days = first.map_or(0, |first| {
        let a = clock.zone.local(first).date();
        let b = clock.zone.local(clock.now_ms()).date();
        (b - a).num_days() + 1
    });
    let estimate = run::estimate_on(db, "main", from, clock).map_err(sql)?;
    Ok(json!({
        "days": days.clamp(1, MAX_DAYS),
        "from_ms": from,
        "library_days": archived_days,
        "events": count("SELECT COUNT(*) FROM events")?,
        "kept_events": count("SELECT COUNT(*) FROM keep_events")?,
        "kept_media": count("SELECT COUNT(*) FROM keep_media")?,
        "estimate": estimate,
    }))
}

/// Builds a new library at `root` from the library archived at `archive`, keeping raw records from `from_ms` on.
/// `root` must not exist or be empty. On error nothing is left at `root`.
pub fn import(archive: &Path, root: &Path, from_ms: i64, days: u32, created_by: &str, clock: Clock) -> Result<Value> {
    if root.exists() && fs::read_dir(root).map(|mut d| d.next().is_some()).unwrap_or(true) {
        return Err(fail(format!("{} 不是空目录", root.display())));
    }
    let created_root = !root.exists();
    let result = import_inner(archive, root, from_ms, days, created_by, clock);
    if result.is_err() {
        if created_root {
            let _ = fs::remove_dir_all(root);
        } else if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let path = entry.path();
                let _ = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
            }
        }
    }
    result
}

fn import_inner(archive: &Path, root: &Path, from_ms: i64, days: u32, created_by: &str, clock: Clock) -> Result<Value> {
    let archived_identity: Value = serde_json::from_slice(&fs::read(archive.join("store.json"))?)
        .map_err(|e| fail(format!("归档的 store.json 无效：{e}")))?;
    {
        let old = open_archive(archive)?;
        let version: i64 = old.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(sql)?;
        if version != SCHEMA_VERSION {
            return Err(fail(format!("归档库的版本是 {version}，需要先用这一版 Candid 打开一次（{SCHEMA_VERSION}）")));
        }
    }
    let mut store = TimelineStore::open(root, created_by, true, clock.clone())?;
    let store_id = store.identity.store_id.clone();
    store.close();
    drop(store);

    let db = Connection::open(root.join("timeline.sqlite")).map_err(sql)?;
    db.busy_timeout(std::time::Duration::from_secs(5)).map_err(sql)?;
    db.execute_batch("PRAGMA foreign_keys=OFF;").map_err(sql)?;
    db.execute("ATTACH DATABASE ?1 AS old", [format!("file:{}?mode=ro&immutable=1", uri_path(&archive.join("timeline.sqlite")))])
        .map_err(sql)?;
    let counts = copy_records(&db, from_ms).map_err(sql)?;
    let violations: Vec<String> = {
        let mut stmt = db.prepare("PRAGMA main.foreign_key_check").map_err(sql)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(sql)?;
        rows.flatten().collect()
    };
    if !violations.is_empty() {
        return Err(fail(format!("导入后有 {} 条引用指向不存在的记录（{}）", violations.len(), violations.first().cloned().unwrap_or_default())));
    }
    let files = link_files(&db, archive, root)?;
    db.execute_batch("DETACH DATABASE old;").map_err(sql)?;
    let prompts = archive.join("prompts");
    if prompts.is_dir() {
        fs::create_dir_all(root.join("prompts"))?;
        for entry in fs::read_dir(&prompts)?.flatten() {
            if entry.path().is_file() {
                fs::copy(entry.path(), root.join("prompts").join(entry.file_name()))?;
            }
        }
    }
    let record = json!({
        "path": archive.display().to_string(),
        "store_id": archived_identity["store_id"],
        "archived_ms": clock.now_ms(),
        "from_ms": from_ms,
        "days": days,
        "kept": counts,
        "files": files,
    });
    db.execute("INSERT OR REPLACE INTO store_meta(key,value) VALUES(?1,?2)", [ARCHIVE_KEY, &record.to_string()]).map_err(sql)?;
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").map_err(sql)?;
    drop(db);

    // Opening it the normal way runs the startup recovery: missing originals are reported, never invented.
    let mut store = TimelineStore::open(root, created_by, false, clock)?;
    let missing = store.recovery.missing_blob_files.len();
    store.close();
    Ok(json!({"store_id": store_id, "from_ms": from_ms, "days": days, "kept": counts, "files": files, "missing_originals": missing}))
}

/// Copies `main.table`'s columns from `old.table`, by name, for rows matching `filter`.
fn copy(db: &Connection, table: &str, filter: &str) -> rusqlite::Result<i64> {
    let columns: Vec<String> = {
        let mut stmt = db.prepare(&format!("SELECT name FROM pragma_table_xinfo('{table}','main') WHERE hidden=0"))?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let list = columns.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(",");
    let order = if table == "events" { " ORDER BY ingest_seq" } else { "" };
    db.execute(&format!("INSERT OR REPLACE INTO main.\"{table}\"({list}) SELECT {list} FROM old.\"{table}\" WHERE {filter}{order}"), [])
        .map(|n| n as i64)
}

fn copy_records(db: &Connection, from_ms: i64) -> rusqlite::Result<BTreeMap<String, i64>> {
    let tx = db.unchecked_transaction()?;
    select_kept(db, "old", from_ms)?;
    let mut counts = BTreeMap::new();
    for table in WHOLE_TABLES {
        counts.insert(table.to_string(), copy(db, table, "1")?);
    }
    let kept = "event_id IN (SELECT event_id FROM temp.keep_events)";
    counts.insert("threads".into(), copy(db, "threads", &format!("thread_id IN (SELECT thread_id FROM old.events WHERE {kept})"))?);
    counts.insert("events".into(), copy(db, "events", kept)?);
    counts.insert("blobs".into(), copy(db, "blobs", &format!("sha256 IN (SELECT sha256 FROM old.event_blobs WHERE {kept})"))?);
    counts.insert("event_blobs".into(), copy(db, "event_blobs", kept)?);
    counts.insert("text_chunks".into(), copy(db, "text_chunks", &format!("chunk_id IN (SELECT chunk_id FROM old.event_text WHERE {kept})"))?);
    counts.insert("event_text".into(), copy(db, "event_text", kept)?);
    counts.insert("agent_event_revisions".into(), copy(db, "agent_event_revisions", kept)?);
    let media = "id IN (SELECT id FROM temp.keep_media)";
    for table in ["media_objects", "media_parts", "media_edits", "media_recognitions"] {
        counts.insert(table.into(), copy(db, table, media)?);
    }
    counts.insert("ai_calls".into(), copy(db, "ai_calls", &format!("started_ms>={from_ms}"))?);
    counts.insert("ai_chat_sessions".into(), copy(db, "ai_chat_sessions", &format!("updated_ms>={from_ms}"))?);
    counts.insert("ai_chat_messages".into(), copy(db, "ai_chat_messages", "conversation_id IN (SELECT id FROM main.ai_chat_sessions)")?);
    let meta = KEPT_META.iter().map(|p| format!("key GLOB '{}*'", p.replace('\'', "''"))).collect::<Vec<_>>().join(" OR ");
    counts.insert("settings".into(), copy(db, "store_meta", &format!("({meta})"))?);
    // New records continue the archive's sequence, so a later backfill keeps both sets distinct.
    db.execute(
        "UPDATE main.store_meta SET value=CAST(MAX(CAST(value AS INTEGER),
           COALESCE((SELECT CAST(value AS INTEGER) FROM old.store_meta WHERE key='ingest_seq_next'),1),
           COALESCE((SELECT MAX(ingest_seq)+1 FROM main.events),1)) AS TEXT) WHERE key='ingest_seq_next'",
        [],
    )?;
    db.execute("INSERT INTO main.meta_fts(rowid,title,app_name,url) SELECT rowid,title,app_name,url FROM main.events", [])?;
    db.execute("INSERT INTO main.text_fts(text_fts) VALUES('rebuild')", [])?;
    tx.commit()?;
    Ok(counts)
}

/// Originals of the kept records: hard links into the archive (same volume, no extra space; originals are never
/// rewritten in place), or copies where a link is impossible. Missing files are counted, not fatal.
fn link_files(db: &Connection, archive: &Path, root: &Path) -> Result<Value> {
    let mut paths: Vec<String> = vec![];
    for q in ["SELECT rel_path FROM main.blobs", "SELECT DISTINCT blob_path FROM main.media_objects"] {
        let mut stmt = db.prepare(q).map_err(sql)?;
        paths.extend(stmt.query_map([], |r| r.get::<_, String>(0)).map_err(sql)?.flatten());
    }
    let (mut linked, mut copied, mut missing, mut bytes) = (0i64, 0i64, 0i64, 0u64);
    for rel in paths {
        if rel.is_empty() || !Path::new(&rel).components().all(|c| matches!(c, std::path::Component::Normal(_))) {
            continue;
        }
        let (src, dst) = (archive.join(&rel), root.join(&rel));
        if dst.exists() {
            continue;
        }
        let Ok(meta) = fs::metadata(&src) else {
            missing += 1;
            continue;
        };
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
            crate::data_root::restrict_permissions(parent, true);
        }
        if fs::hard_link(&src, &dst).is_ok() {
            linked += 1;
        } else {
            fs::copy(&src, &dst)?;
            copied += 1;
        }
        bytes += meta.len();
    }
    Ok(json!({"linked": linked, "copied": copied, "missing": missing, "bytes": bytes}))
}

impl TimelineStore {
    /// The archive this library was started from, if any: path, window and what was kept.
    pub fn fresh_start_archive(&self) -> Result<Option<Value>> {
        let raw = self.db.first("SELECT value FROM store_meta WHERE key=?", &[crate::db::text(ARCHIVE_KEY)], |r| crate::db::RowExt::text(r, 0))?;
        Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
    }
}

/// The archive recorded in a library that is not open (for `candid fresh-start --undo`).
pub fn recorded_archive(root: &Path) -> Result<Option<PathBuf>> {
    let db = Connection::open_with_flags(root.join("timeline.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(sql)?;
    let raw: Option<String> = db
        .query_row("SELECT value FROM store_meta WHERE key=?1", [ARCHIVE_KEY], |r| r.get(0))
        .optional()
        .map_err(sql)?;
    Ok(raw
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v["path"].as_str().map(PathBuf::from)))
}

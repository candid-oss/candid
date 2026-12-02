//! Fresh start and the first processing run (docs/specs/fresh-start.md).
//! Synthetic data only.
mod common;

use candid_store::fixtures::{at, temp_root, test_clock, FIXED_NOW_MS};
use candid_store::fresh_start::{self, window_start, ARCHIVE_KEY};
use candid_store::testing::RowExt;
use candid_store::*;
use common::*;
use serde_json::json;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

const DAY: i64 = 86_400_000;

fn txt(s: &str) -> testing::rusqlite::types::Value {
    testing::rusqlite::types::Value::Text(s.into())
}

fn put_meta(store: &TimelineStore, key: &str, value: &str) {
    store.raw_db().execute("INSERT OR REPLACE INTO store_meta(key,value) VALUES(?,?)", &[txt(key), txt(value)]).unwrap();
}

fn meta(store: &TimelineStore, key: &str) -> Option<String> {
    store.raw_db().first("SELECT value FROM store_meta WHERE key=?", &[txt(key)], |r| r.text(0)).unwrap()
}

/// A model configuration with vision and summary on a loopback stub (never called here).
const MODELS: &str = r#"{"version":1,"providers":[{"provider_id":"stub","name":"Stub","api":"openai-chat","base_url":"http://127.0.0.1:9/v1","destination":"on_device","enabled":true}],"models":[{"provider_id":"stub","model_id":"m"}],"roles":[{"role":"vision","model":{"provider_id":"stub","model_id":"m"}},{"role":"summary","model":{"provider_id":"stub","model_id":"m"}}]}"#;

/// An old library: a week-old note, a span that started before the window and ends in it, today's screenshot,
/// settings, and derived state that must not travel.
fn archive(label: &str) -> std::path::PathBuf {
    let root = temp_root(label);
    let mut store = open(&root);
    let source = store.register_source("mac.desktop", "Synthetic Mac", &SourcePolicy::new(true, true)).unwrap();
    let (path, sha) = write_staging(&store, b"synthetic screenshot bytes", "png");
    let mut span = IngestEvent::new("span", "app.focus", Some(at(-30.0)));
    span.end_ms = Some(at(1.0));
    span.app_name = Some("Editor".into());
    store.ingest(&IngestBatch::events(&source, vec![
        text_event("old", at(-24.0 * 6.0), "a week ago"),
        span,
        text_event("today", at(2.0), "this morning"),
        shot("shot", at(2.5), &path, &sha),
    ])).unwrap();
    put_meta(&store, "models.config/1", MODELS);
    put_meta(&store, "excerpt.cursor/1", "999");
    put_meta(&store, "people.cursor/1", "42");
    store.truncate_wal();
    store.close();
    root
}

#[test]
fn a_fresh_start_keeps_the_last_days_settings_and_originals_and_nothing_derived() {
    let old = archive("fresh-archive");
    let new = temp_root("fresh-new");
    let clock = test_clock();
    let from = window_start(&clock, 3);
    assert_eq!(from, clock.zone.day_start(clock.zone.local(FIXED_NOW_MS).date()) - 2 * DAY);

    let summary = fresh_start::import(&old, &new, from, 3, "candid/test", clock.clone()).unwrap();
    assert_eq!(summary["kept"]["events"], 3, "{summary}");
    assert_eq!(summary["files"]["missing"], 0);
    assert_eq!(summary["missing_originals"], 0);

    let store = open(&new);
    let keys = store.raw_db().query("SELECT source_key FROM events ORDER BY source_key", &[], |r| r.text(0)).unwrap();
    assert_eq!(keys, ["shot", "span", "today"], "the week-old note stays in the archive");
    assert_eq!(meta(&store, "models.config/1").as_deref(), Some(MODELS), "settings travel");
    assert_eq!(meta(&store, "excerpt.cursor/1"), None, "scan cursors are rebuilt");
    assert_eq!(meta(&store, "people.cursor/1"), None);
    // New records continue the archive's sequence, and search works on what was kept.
    let next: i64 = meta(&store, "ingest_seq_next").unwrap().parse().unwrap();
    assert!(next > store.raw_db().scalar("SELECT MAX(ingest_seq) FROM events", &[]).unwrap());
    assert_eq!(store.raw_db().scalar("SELECT COUNT(*) FROM text_fts WHERE text_fts MATCH 'morning'", &[]).unwrap(), 1);
    assert_eq!(store.raw_db().scalar("SELECT COUNT(*) FROM text_fts WHERE text_fts MATCH 'week'", &[]).unwrap(), 0);
    // The screenshot original is the archive's file, linked, not a copy that could drift.
    let rel = store.raw_db().first("SELECT rel_path FROM blobs", &[], |r| r.text(0)).unwrap().unwrap();
    assert_eq!(std::fs::read(new.join(&rel)).unwrap(), b"synthetic screenshot bytes");
    // The archive is recorded, so the run knows its window and a later backfill knows where to look.
    let archive = store.fresh_start_archive().unwrap().unwrap();
    assert_eq!(archive["from_ms"], from);
    assert_eq!(archive["path"], old.display().to_string());
    // The archive itself is untouched.
    let archived = fresh_start::open_archive(&old).unwrap();
    assert_eq!(archived.query_row("SELECT COUNT(*) FROM events", [], |r| r.get::<_, i64>(0)).unwrap(), 4);
    drop(store);
    let _ = std::fs::remove_dir_all(&old);
    let _ = std::fs::remove_dir_all(&new);
}

#[test]
fn an_import_into_a_non_empty_directory_is_refused_and_a_failure_leaves_nothing() {
    let old = archive("fresh-refuse");
    let new = temp_root("fresh-refuse-new");
    std::fs::create_dir_all(&new).unwrap();
    std::fs::write(new.join("keep.txt"), b"x").unwrap();
    assert!(fresh_start::import(&old, &new, 0, 3, "candid/test", test_clock()).is_err());
    assert!(new.join("keep.txt").exists(), "an occupied target is never cleared");
    let missing = temp_root("fresh-missing");
    assert!(fresh_start::import(&missing, &new.join("sub"), 0, 3, "candid/test", test_clock()).is_err());
    assert!(!new.join("sub").exists(), "a failed import leaves no half library");
    let _ = std::fs::remove_dir_all(&old);
    let _ = std::fs::remove_dir_all(&new);
}

#[test]
fn connectors_cannot_bring_archived_days_back_but_may_update_what_is_here() {
    let old = archive("fresh-floor");
    let new = temp_root("fresh-floor-new");
    let clock = test_clock();
    let from = window_start(&clock, 3);
    fresh_start::import(&old, &new, from, 3, "candid/test", clock).unwrap();
    let store = open(&new);
    let mail = store.register_source("mail.apple", "Synthetic Mail", &SourcePolicy::new(true, false)).unwrap();
    let message = |key: &str, ms: i64| {
        let mut e = IngestEvent::new(key, "mail.message", Some(ms));
        e.payload = json!({"direction": "in"});
        e
    };
    store.ingest(&IngestBatch::events(&mail, vec![message("archived", from - DAY), message("recent", from + DAY)])).unwrap();
    let keys = store.raw_db().query("SELECT source_key FROM events WHERE source_id=?", &[txt(&mail)], |r| r.text(0)).unwrap();
    assert_eq!(keys, ["recent"]);
    // The user's own captures are never held back, whatever their time.
    let desktop = store.raw_db().first("SELECT source_id FROM sources WHERE kind='mac.desktop'", &[], |r| r.text(0)).unwrap().unwrap();
    store.ingest(&IngestBatch::events(&desktop, vec![text_event("late", from - DAY, "delivered late from the outbox")])).unwrap();
    assert_eq!(store.raw_db().scalar("SELECT COUNT(*) FROM events WHERE source_key='late'", &[]).unwrap(), 1);
    drop(store);
    let _ = std::fs::remove_dir_all(&old);
    let _ = std::fs::remove_dir_all(&new);
}

#[test]
fn the_first_run_turns_the_data_layer_on_admits_its_jobs_pauses_and_finishes() {
    let old = archive("fresh-run");
    let new = temp_root("fresh-run-new");
    let now = Arc::new(AtomicI64::new(FIXED_NOW_MS));
    let tick = now.clone();
    let clock = Clock::with(move || tick.load(Ordering::SeqCst), test_clock().zone);
    let from = window_start(&clock, 3);
    fresh_start::import(&old, &new, from, 3, "candid/test", clock.clone()).unwrap();
    let store = TimelineStore::open(&new, "candid/test", false, clock).unwrap();
    // On battery in 省电, heavy work would wait; the user-started run does not.
    store.power_declare(Some(false)).unwrap();
    store.power_set_pace("saver").unwrap();

    let before = store.fresh_start_status().unwrap();
    assert_eq!(before["state"], "not_started");
    assert_eq!(before["days"], 3);
    assert!(before["estimate"]["calls"].as_i64().unwrap() > 0);

    let status = store.fresh_start_start(None).unwrap();
    assert_eq!(status["state"], "running");
    let features = store.feature_settings().unwrap();
    for id in fresh_start::run::FEATURES {
        assert_eq!(features["items"][*id]["enabled"], true, "{id}");
    }
    assert!(store.organization_enabled().unwrap());
    assert_eq!(meta(&store, "screen.automatic-since/1").unwrap().parse::<i64>().unwrap(), from, "the window is processed, not only new data");
    assert_eq!(meta(&store, "items.floor/1").as_deref(), Some("0"));

    let shot = store.raw_db().first("SELECT event_id FROM events WHERE source_key='shot'", &[], |r| r.text(0)).unwrap().unwrap();
    store.raw_db().execute("DELETE FROM jobs", &[]).unwrap();
    let job = store.job_command(&json!({"action":"enqueue","kind":"screen.excerpt","input_ref":shot,"config_version":"t"})).unwrap();
    let id = job["id"].as_str().unwrap().to_string();
    let queue = store.pending_job_queue().unwrap();
    assert!(queue.iter().any(|(j, ..)| *j == id), "admitted although heavy work waits on battery");
    assert_eq!(store.raw_db().scalar("SELECT manual FROM jobs WHERE job_id=?", &[txt(&id)]).unwrap(), 1);

    let paused = store.fresh_start_command(&json!({"action":"pause"})).unwrap();
    assert_eq!(paused["state"], "paused");
    assert!(!store.pending_job_queue().unwrap().iter().any(|(j, ..)| *j == id), "a paused run holds its jobs");
    assert_eq!(store.fresh_start_command(&json!({"action":"resume"})).unwrap()["state"], "running");
    assert!(store.pending_job_queue().unwrap().iter().any(|(j, ..)| *j == id));

    // Everything recorded before the run is organized: the run ends and hands over to ordinary background work.
    store.raw_db().execute("UPDATE jobs SET state='done'", &[]).unwrap();
    store.raw_db().execute("UPDATE store_meta SET value=(SELECT MAX(ingest_seq) FROM events) WHERE key='excerpt.cursor/1'", &[]).unwrap();
    store.raw_db().execute("DELETE FROM block_dirty", &[]).unwrap();
    store.raw_db().execute("UPDATE block_revisions SET invalidated=1", &[]).unwrap();
    assert_eq!(store.fresh_start_status().unwrap()["state"], "running", "not before the scans had time to look");
    now.fetch_add(10 * 60_000, Ordering::SeqCst);
    let done = store.fresh_start_status().unwrap();
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["days_read"], 3);
    drop(store);
    let _ = std::fs::remove_dir_all(&old);
    let _ = std::fs::remove_dir_all(&new);
}

#[test]
fn the_first_run_needs_a_model_and_an_old_library_runs_on_its_last_days() {
    let fx = Fx::make("fresh-old-library");
    assert_eq!(fx.store.fresh_start_start(Some(3)).unwrap_err().code(), "waiting_model");
    put_meta(&fx.store, "models.config/1", MODELS);
    let status = fx.store.fresh_start_start(Some(2)).unwrap();
    assert_eq!(status["days"], 2);
    assert_eq!(status["from_ms"], window_start(&fx.store.clock, 2));
    assert_eq!(fx.store.fresh_start_archive().unwrap(), None);
    assert!(meta(&fx.store, ARCHIVE_KEY).is_none());
}

fn screen(fx: &Fx, app: &str, key: &str, at: i64, ocr: &str) -> String {
    let mut s = IngestEvent::new(key, "screen.shot", Some(at));
    s.app_name = Some(app.into());
    s.title = Some(app.into());
    let mut o = IngestEvent::new(&format!("{key}-ocr"), "image.text", Some(at));
    o.parent_key = Some(key.into());
    o.app_name = Some(app.into());
    o.payload = json!({"image_event_id": "pending", "method": "ocr"});
    o.text = vec![IngestText::new("ocr", ocr)];
    fx.store.ingest(&IngestBatch::events(&fx.source, vec![s, o])).unwrap();
    fx.texts(&format!("SELECT event_id FROM events WHERE source_key='{key}'"))[0].clone()
}

#[test]
fn history_is_read_by_vision_only_for_chat_clients_and_the_newest_day_goes_first() {
    let fx = Fx::make("fresh-history");
    put_meta(&fx.store, "models.config/1", MODELS);
    let day = 86_400_000;
    let now = fx.store.clock.now_ms();
    let page = |tag: &str| (0..8).map(|i| format!("{tag}合成内容第{i}行")).collect::<Vec<_>>().join("\n");
    let doc = screen(&fx, "合成文档", "doc", now - 2 * 3_600_000, &page("文"));
    let chat = screen(&fx, "微信", "chat", now - 2 * 3_600_000 + 1_000, &page("聊"));
    fx.store.fresh_start_start(Some(3)).unwrap();
    // After the run started, a new screenshot of the same kind of window is read as usual.
    let live = screen(&fx, "合成文档", "live", now + 60_000, &page("新"));
    fx.store.excerpt_scan().unwrap();
    let queued = fx.texts("SELECT input_ref FROM jobs WHERE kind='screen.excerpt'");
    assert!(queued.contains(&chat), "a chat client's history is read");
    assert!(!queued.contains(&doc), "other windows' history is not: their OCR text is already stored");
    assert!(queued.contains(&live), "what comes after the start follows the ordinary rule");

    // The newest day is processed end to end before older days start.
    fx.store.raw_db().execute("DELETE FROM jobs", &[]).unwrap();
    let older = screen(&fx, "微信", "older", now - 2 * day, &page("旧"));
    let newer = screen(&fx, "微信", "newer", now - 3_600_000, &page("近"));
    let enqueue = |shot: &str| fx.store.job_command(&json!({"action":"enqueue","kind":"screen.excerpt","input_ref":shot,"config_version":"t"})).unwrap()["id"].as_str().unwrap().to_string();
    let (a, b) = (enqueue(&older), enqueue(&newer));
    let order: Vec<String> = fx.store.pending_job_queue().unwrap().into_iter().map(|(id, ..)| id).collect();
    assert!(order.iter().position(|j| *j == b) < order.iter().position(|j| *j == a), "newest day first: {order:?}");
}

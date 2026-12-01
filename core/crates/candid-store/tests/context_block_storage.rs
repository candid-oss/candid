//! SYNTHETIC evidence and an isolated SQLite root.
mod common;

use candid_store::{context_blocks::DayBlocksRequest, fixtures, testing::RowExt, *};
use serde_json::{json, Value};

fn query(store: &TimelineStore, client: &str) -> Vec<Value> {
    store
        .day_blocks(
            &DayBlocksRequest {
                date: "2027-01-15".into(),
                ..Default::default()
            },
            client,
        )
        .unwrap()["blocks"]
        .as_array()
        .unwrap()
        .clone()
}
fn ingest(store: &TimelineStore, source: &str, event: IngestEvent) -> String {
    let key = event.source_key.clone();
    assert_eq!(
        store
            .ingest(&IngestBatch {
                source_id: source.into(),
                events: vec![event],
                ..Default::default()
            })
            .unwrap()
            .inserted,
        1
    );
    store.event_id(source, &key).unwrap().unwrap()
}
fn sent(key: &str, at: i64) -> IngestEvent {
    let mut event = IngestEvent::new(key, "mail.message", Some(at));
    event.time_basis = "source".into();
    event.payload = json!({"direction":"sent"});
    event
        .text
        .push(IngestText::new("body", "SYNTHETIC sent report"));
    event
}

#[test]
fn stored_blocks_recut_and_revalidate_on_delete_policy_change_and_every_page() {
    let fx = common::Fx::make("context-storage");
    let store = &fx.store;
    let at = fixtures::at(10.0);
    let day = at - at.rem_euclid(86_400_000);
    let mail = store
        .register_source("mail.imap", "SYNTHETIC mail", &SourcePolicy::default())
        .unwrap();
    let mut focus = IngestEvent::new("desktop", "app.focus", Some(at));
    focus.end_ms = Some(at + 75_000);
    let focus_id = ingest(store, &fx.source, focus);
    let sent_id = ingest(store, &mail, sent("sent", at + 20_000));
    let later_id = ingest(store, &mail, sent("later", at + 900_000));
    let mut unknown = sent("imported-only", at + 25_000);
    unknown.time_basis = "imported".into();
    let unknown_id = ingest(store, &mail, unknown);
    store.curated_sync().unwrap();
    assert_eq!(store.refresh_context_blocks(day).unwrap(), 2);
    assert_eq!(store.refresh_context_blocks(day).unwrap(), 0);
    let old = query(store, &fx.client);
    assert_eq!(old.len(), 2);
    assert_eq!(old[0]["sources"], json!(["mail", "screen"]));
    let id = old[0]["id"].as_str().unwrap();
    let rev = old[0]["revision"].as_i64().unwrap();
    let deps = store
        .context_block_event_ids(id, rev, &fx.client)
        .unwrap()
        .unwrap();
    assert!(deps.contains(&sent_id) && deps.contains(&focus_id));
    assert!(!deps.contains(&unknown_id));

    let first = store
        .day_blocks(
            &DayBlocksRequest {
                date: "2027-01-15".into(),
                limit: Some(1),
                cursor: None,
            },
            &fx.client,
        )
        .unwrap();
    assert_eq!(first["blocks"][0], old[0]);
    let cursor = first["next_cursor"].as_str().unwrap().to_string();
    let scope = ClientScope {
        sources: vec![mail.clone()],
        ..ClientScope::unbounded()
    };
    store.update_scope(&fx.client, &scope).unwrap();
    assert_eq!(query(store, &fx.client), old[1..]);
    assert!(store
        .context_block_event_ids(id, rev, &fx.client)
        .unwrap()
        .is_none());
    let next = store
        .day_blocks(
            &DayBlocksRequest {
                date: "2027-01-15".into(),
                limit: Some(1),
                cursor: Some(cursor),
            },
            &fx.client,
        )
        .unwrap();
    assert_eq!(next["blocks"], json!([old[1].clone()]));

    store
        .update_scope(&fx.client, &ClientScope::unbounded())
        .unwrap();
    store.delete_events(&[sent_id], "user").unwrap();
    assert!(store
        .context_block_event_ids(id, rev, &fx.client)
        .unwrap()
        .is_none());
    assert_eq!(query(store, &fx.client), old[1..]);
    store.refresh_context_blocks(day).unwrap();
    let current = query(store, &fx.client);
    assert_eq!(current[0]["id"], old[0]["id"]);
    assert_eq!(current[0]["sources"], json!(["screen"]));
    assert_eq!(current[1], old[1]);
    let surviving = old[1]["id"].as_str().unwrap();
    let surviving_rev = old[1]["revision"].as_i64().unwrap();
    assert_eq!(
        store
            .context_block_event_ids(surviving, surviving_rev, &fx.client)
            .unwrap(),
        Some(vec![later_id])
    );
    store
        .update_policy(&mail, &SourcePolicy::new(false, false))
        .unwrap();
    assert!(store
        .context_block_event_ids(surviving, surviving_rev, &fx.client)
        .unwrap()
        .is_none());
    assert_eq!(query(store, &fx.client), current[..1]);
    let cleared=store.raw_db().scalar("SELECT COUNT(*) FROM block_revisions WHERE invalidated_ms IS NOT NULL AND (draft_json IS NOT NULL OR reading_json IS NOT NULL)",&[]).unwrap();
    assert_eq!(cleared, 0);

    store
        .update_policy(&mail, &SourcePolicy::default())
        .unwrap();
    store.refresh_context_blocks(day).unwrap();
    let visible = query(store, &fx.client);
    let restored = visible.last().unwrap();
    assert_eq!(restored["sources"], json!(["mail"]));
    store.set_source_status(&mail, "revoked", None).unwrap();
    assert_eq!(query(store, &fx.client), visible[..1]);
    assert!(store
        .context_block_event_ids(
            restored["id"].as_str().unwrap(),
            restored["revision"].as_i64().unwrap(),
            &fx.client
        )
        .unwrap()
        .is_none());
}

#[test]
fn utc_shard_boundary_crops_activity_without_creating_overlapping_blocks() {
    let fx = common::Fx::make("context-midnight");
    let at = fixtures::at(10.0);
    let day = at - at.rem_euclid(86_400_000);
    let mut focus = IngestEvent::new("midnight", "window.focus", Some(day - 30_000));
    focus.end_ms = Some(day + 30_000);
    ingest(&fx.store, &fx.source, focus);
    fx.store.refresh_context_blocks(day - 86_400_000).unwrap();
    fx.store.refresh_context_blocks(day).unwrap();
    let ranges = fx
        .store
        .raw_db()
        .query(
            "SELECT start_ms,end_ms FROM blocks WHERE current_rev IS NOT NULL ORDER BY start_ms",
            &[],
            |r| (r.int(0), r.int(1)),
        )
        .unwrap();
    assert_eq!(ranges, [(day - 30_000, day), (day, day + 30_000)]);
    assert!(fx.store.integrity_check(false).unwrap().ok);
}

#[test]
fn screenshot_downgrade_keeps_text_provenance_and_true_delete_erases_the_revision() {
    use std::sync::{
        atomic::{AtomicI64, Ordering},
        Arc,
    };
    let root = fixtures::temp_root("context-retention");
    let at = fixtures::at(10.0);
    let now = Arc::new(AtomicI64::new(fixtures::FIXED_NOW_MS));
    let clock = {
        let now = now.clone();
        Clock::with(
            move || now.load(Ordering::SeqCst),
            Zone::named("Asia/Shanghai").unwrap(),
        )
    };
    let store = TimelineStore::open(&root, "SYNTHETIC retention", true, clock).unwrap();
    store.mark_desktop_direct(&json!({})).unwrap();
    let desktop = store
        .register_source(
            "mac.desktop",
            "SYNTHETIC desktop",
            &SourcePolicy::new(true, true),
        )
        .unwrap();
    let client = store
        .register_client("SYNTHETIC reader", "mcp", &ClientScope::unbounded(), None)
        .unwrap()
        .client_id;
    let mut focus = IngestEvent::new("focus", "app.focus", Some(at));
    focus.end_ms = Some(at + 45_000);
    ingest(&store, &desktop, focus);
    let img = std::fs::read(fixtures::fixture_path("lifecycle/screenshot.jpg")).unwrap();
    let path = store.staging_directory().join("synthetic.jpg");
    std::fs::write(&path, &img).unwrap();
    let mut shot = IngestEvent::new("shot", "screen.shot", Some(at + 20_000));
    shot.blobs
        .push(IngestBlob::new(path.to_str().unwrap(), &sha256_hex(&img)));
    let shot_id = ingest(&store, &desktop, shot);
    let mut reading = IngestEvent::new("reading", "screen.text", Some(at + 20_000));
    reading.parent_key = Some("shot".into());
    reading
        .text
        .push(IngestText::new("body", "SYNTHETIC retained document body"));
    ingest(&store, &desktop, reading);
    store.curated_sync().unwrap();
    let day = at - at.rem_euclid(86_400_000);
    store.refresh_context_blocks(day).unwrap();
    let old = query(&store, &client);
    let id = old[0]["id"].as_str().unwrap();
    let rev = old[0]["revision"].as_i64().unwrap();
    assert!(store
        .context_block_event_ids(id, rev, &client)
        .unwrap()
        .unwrap()
        .contains(&shot_id));
    now.fetch_add(91 * 86_400_000, Ordering::SeqCst);
    let mut candidates = store.retention_candidates().unwrap();
    assert_eq!(candidates.len(), 1);
    let candidate = candidates.remove(0);
    let preview = candidate.preview().unwrap();
    assert!(store
        .retain_screenshot_preview(&candidate, &preview)
        .unwrap());
    assert_eq!(query(&store, &client), old);
    assert!(store
        .context_block_event_ids(id, rev, &client)
        .unwrap()
        .unwrap()
        .contains(&shot_id));
    assert_eq!(store.refresh_context_blocks(day).unwrap(), 0);
    assert_eq!(query(&store, &client), old);
    store.delete_events(&[shot_id], "user").unwrap();
    assert!(query(&store, &client).is_empty());
    assert!(store
        .context_block_event_ids(id, rev, &client)
        .unwrap()
        .is_none());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn preexisting_legacy_model_result_is_projected_with_full_proof_without_model_work() {
    use candid_store::testing::rusqlite::params;
    let fx = common::Fx::make("context-legacy-projection");
    let s = &fx.store;
    let at = fixtures::at(10.0);
    let day = at - at.rem_euclid(86_400_000);
    let mail = s
        .register_source("mail.imap", "SYNTHETIC mail", &SourcePolicy::default())
        .unwrap();
    let mut focus = IngestEvent::new("focus", "app.focus", Some(at));
    focus.end_ms = Some(at + 45_000);
    let focus = ingest(&s, &fx.source, focus);
    let sent = ingest(&s, &mail, sent("mail", at + 10_000));
    s.curated_sync().unwrap();
    s.refresh_context_blocks(day).unwrap();
    s.raw_db().conn.execute("INSERT INTO episodes(episode_id,rev,start_ms,end_ms,title,summary,kind,status,producer,created_ms)
        VALUES('screen:synthetic',1,?,?,'SYNTHETIC','SYNTHETIC historic result','activity','draft','screen-summary/1',?)",
        params![at+10_000,at+40_000,at+45_000]).unwrap();
    for event in [&focus, &sent] {
        s.raw_db()
            .conn
            .execute(
                "INSERT INTO episode_evidence VALUES('screen:synthetic',1,?,'supporting','{}')",
                [event],
            )
            .unwrap();
    }
    let mut features = s.feature_settings().unwrap();
    features["items"]["screen-episodes"]["enabled"] = json!(true);
    features["items"]["screen-episodes"]["sources"] = json!(["*"]);
    s.save_feature_settings(&features).unwrap();
    let scan = candid_store::background::SCANS
        .iter()
        .find(|s| s.trigger.name == "context_read_scan")
        .unwrap();
    (scan.run)(s).unwrap();
    let blocks = query(s, &fx.client);
    assert_eq!(blocks[0]["main"]["statement"], "SYNTHETIC historic result");
    assert_eq!(blocks[0]["main"]["refs"].as_array().unwrap().len(), 2);
    assert_eq!(blocks[0]["reading_origin"], "legacy_activity");
    assert_eq!(
        s.raw_db()
            .scalar("SELECT count(*) FROM jobs WHERE kind='context.read'", &[])
            .unwrap(),
        0
    );
}

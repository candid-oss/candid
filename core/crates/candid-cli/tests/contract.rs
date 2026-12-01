//! `candid tools` as a person or agent sees it on the command line: one line per tool, name and first sentence.
//! Snapshot in `core/fixtures/contract/candid-tools.txt`; regenerate with `UPDATE_SNAPSHOTS=1` and review the diff.
#[path = "../../candid-service/tests/support/snapshot.rs"]
mod snapshot;

#[test]
fn candid_tools_lists_the_public_tools() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_candid")).arg("tools").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let names: Vec<&str> = text.lines().map(|l| l.split('\t').next().unwrap()).collect();
    assert_eq!(names, candid_store::TOOL_NAMES);
    let mut snaps = snapshot::Snapshots::default();
    snaps.text("contract/candid-tools.txt", &text);
    snaps.finish();
}

#[test]
fn candid_day_blocks_uses_the_running_core_and_keeps_the_cursor() {
    use candid_service::{ServeOptions, Service};
    use candid_store::{ClientScope, Clock, IngestBatch, IngestEvent, IngestText, SourcePolicy};
    use serde_json::Value;

    let root = candid_store::fixtures::temp_root("cli-day-blocks");
    struct RootCleanup(std::path::PathBuf);
    impl Drop for RootCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = RootCleanup(root.clone());
    let run = root.join("run");
    let service = Service::start(&ServeOptions::new(root.join("timeline"), &run), |_| {}).unwrap();
    let clock = Clock::default();
    let date = clock.zone.local(clock.now_ms()).date().pred_opt().unwrap();
    let start = clock.zone.day_start(date);
    let date = date.to_string();
    let client = {
        let store = service.store.lock().unwrap();
        let source = store.register_source("mac.desktop", "Synthetic CLI desktop", &SourcePolicy::new(true, false)).unwrap();
        let events = [1, 3].into_iter().map(|hour| {
            let at = start + hour * 3_600_000;
            let mut event = IngestEvent::new(&format!("synthetic-{hour}"), "app.focus", Some(at));
            event.end_ms = Some(at + 60_000);
            event.app_bundle_id = Some("org.synthetic.editor".into());
            event.text = vec![IngestText::new("body", "SYNTHETIC focus")];
            event
        }).collect();
        store.ingest(&IngestBatch::events(&source, events)).unwrap();
        for time in [start + 3_600_000, start + 10_800_000] {
            store.refresh_context_blocks(time.div_euclid(86_400_000) * 86_400_000).unwrap();
        }
        assert_eq!(store.event_count().unwrap(), 2);
        store.register_client("Synthetic CLI", "cli", &ClientScope::unbounded(), None).unwrap()
    };
    let invoke = |arguments: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_candid"))
            .args(arguments)
            .env("CANDID_ENDPOINT", format!("http://127.0.0.1:{}", service.port()))
            .env("CANDID_TOKEN", client.token.as_deref().unwrap())
            .env("CANDID_RUN_DIR", &run)
            .env("CANDID_PROXY", "direct")
            .output().unwrap()
    };
    let read = |arguments: &[&str]| {
        let output = invoke(arguments);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };

    let first = read(&["day_blocks", "--date", &date, "--limit", "1"]);
    let cursor = first["next_cursor"].as_str().unwrap();
    let next = read(&["day_blocks", "--date", &date, "--limit", "1", "--cursor", cursor]);
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(next["items"].as_array().unwrap().len(), 1);
    assert_ne!(first["items"][0]["id"], next["items"][0]["id"]);
    assert!(next["next_cursor"].is_null());
    let store = service.store.lock().unwrap();
    let args = serde_json::json!({"date":date,"limit":1,"cursor":cursor});
    let direct = store.call_tool("day_blocks", args.to_string().as_bytes(), &client.client_id).unwrap();
    assert_eq!(next, direct);
    drop(store);
    let reference = first["items"][0]["refs"][0].to_string();
    let evidence = read(&["context_reference", "--json", &reference]);
    assert_eq!(evidence["status"], "available");
    assert_eq!(evidence["excerpt"], "SYNTHETIC focus");
    let coldstart = read(&["coldstart"]);
    assert_eq!(coldstart, serde_json::json!({"state":"not_started","sources":[]}));
    let denied = invoke(&["note", "--kind", "statement", "--content", "SYNTHETIC read-only client"]);
    assert!(!denied.status.success());
    service.stop();
}

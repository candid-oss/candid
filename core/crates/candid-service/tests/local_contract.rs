//! The App and external reader follow the same synthetic record through the real service.
//! Regenerate with UPDATE_SNAPSHOTS=1 cargo test -p candid-service --test local_contract.
#![cfg(unix)]

#[path = "support/snapshot.rs"]
mod snapshot;

use candid_service::{local_request, ServeOptions, Service};
use candid_store::{fixtures, uuid_v4, IngestBatch};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

const DATE: &str = "2027-01-15";
const SYNTHETIC_TEXT: &str = "SYNTHETIC release checklist";
const APP_CONTEXT: &str = "/local/context";

struct Fixture {
    directory: PathBuf,
    socket: PathBuf,
    service: Option<Service>,
}

impl Fixture {
    fn new() -> Self {
        let directory = PathBuf::from(format!("/tmp/cc-{}", uuid_v4()));
        fs::create_dir(&directory).unwrap();
        let run = directory.join("run");
        let socket = run.join("core.sock");
        let mut fixture = Self {
            directory,
            socket: socket.clone(),
            service: None,
        };
        let mut opts = ServeOptions::new(fixture.directory.join("timeline"), run);
        opts.socket = Some(socket);
        opts.cli_path = Some("/Applications/Candid.app/Contents/Helpers/candid".into());
        opts.power = Some(false);
        let service = Service::start(&opts, |_| {}).unwrap();
        service.store.lock().unwrap().clock = fixtures::test_clock();
        fixture.service = Some(service);
        fixture
    }

    fn post(&self, path: &str, request: &Value) -> (u16, Value) {
        let (status, data) =
            local_request(&self.socket, "POST", path, request.to_string().as_bytes()).unwrap();
        (status, serde_json::from_slice(&data).unwrap())
    }

    fn external(&self, path: &str, request: &Value, token: &str) -> (u16, Value) {
        let port = self.service.as_ref().unwrap().port();
        let response = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
            .post(format!("http://127.0.0.1:{port}{path}"))
            .bearer_auth(token)
            .header("Content-Type", "application/json")
            .body(request.to_string())
            .send()
            .unwrap();
        let status = response.status().as_u16();
        (
            status,
            serde_json::from_slice(&response.bytes().unwrap()).unwrap(),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(service) = self.service.take() {
            service.stop();
        }
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn example(case: &str, path: &str, request: &Value, reply: (u16, Value), status: u16) -> Value {
    assert_eq!(reply.0, status, "{case}: {}", reply.1);
    json!({
        "case": case, "method": "POST", "path": path, "request": request,
        "status": status, "response": reply.1
    })
}

#[test]
fn capture_read_and_external_client_revocation_match_the_wire_contract() {
    let fixture = Fixture::new();
    let mut cases = Vec::new();
    let mut post = |case, path, request: &Value, status| {
        let reply = fixture.post(path, request);
        let recorded = example(case, path, request, reply, status);
        let response = recorded["response"].clone();
        cases.push(recorded);
        response
    };

    let cutover = fixture.post("/local/desktop/cutover", &json!({}));
    assert_eq!(cutover.0, 200, "{}", cutover.1);
    let capture = post(
        "register_capture",
        "/local/sources",
        &json!({
            "kind": "mac.desktop",
            "display_name": "SYNTHETIC desktop",
            "policy": {"version": 1, "store_text": true, "store_media": false, "agent_visible": true,
                       "exclude": {"apps": [], "threads": [], "patterns": []}}
        }),
        200,
    );
    let at = fixtures::at(1.0);
    let batch = json!({
        "source_id": capture["source_id"],
        "cursor_after": {"stream": "capture", "cursor": "synthetic-cursor"},
        "threads": [],
        "on_missing_parent": "detach",
        "merge_text": false,
        "events": [{
            "source_key": "synthetic-capture",
            "kind": "app.focus",
            "start_ms": at,
            "end_ms": at + 60_000,
            "app_bundle_id": "org.synthetic.editor",
            "app_name": "Synthetic Editor",
            "title": "SYNTHETIC desktop activity",
            "time_basis": "observed",
            "actor": "self",
            "sensitivity": "normal",
            "payload_version": 1,
            "payload": {},
            "text": [{"field": "body", "content": SYNTHETIC_TEXT, "visible": true, "focus_distance": 0}],
            "blobs": []
        }]
    });
    let decoded: IngestBatch = serde_json::from_value(batch.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), batch);
    let inserted = post("ingest_capture", "/local/ingest", &batch, 200);
    assert_eq!(inserted["inserted"], 1);
    assert_eq!(
        post("retry_capture", "/local/ingest", &batch, 200)["duplicates"],
        1
    );
    post(
        "unknown_capture_source",
        "/local/ingest",
        &json!({"source_id": "synthetic-unknown-source"}),
        404,
    );

    // Materialize the rule-based block deterministically without running a model.
    let store = fixture.service.as_ref().unwrap().store.lock().unwrap();
    store
        .refresh_context_blocks(at.div_euclid(86_400_000) * 86_400_000)
        .unwrap();
    drop(store);
    let blocks = post(
        "read_day_blocks",
        APP_CONTEXT,
        &json!({
            "action": "day_blocks", "date": DATE
        }),
        200,
    );
    let reference = &blocks["items"][0]["refs"][0];
    assert_eq!(reference["id"], inserted["event_ids"]["synthetic-capture"]);
    let mut app_request = reference.clone();
    app_request["action"] = json!("context_reference");
    let evidence = post("open_evidence", APP_CONTEXT, &app_request, 200);
    assert_eq!(evidence["excerpt"], SYNTHETIC_TEXT);
    post(
        "today",
        APP_CONTEXT,
        &json!({"action": "today", "date": DATE}),
        200,
    );
    post(
        "about_me",
        APP_CONTEXT,
        &json!({"action": "about_me", "level": "line"}),
        200,
    );
    post(
        "missing_context_action",
        APP_CONTEXT,
        &json!({"date": DATE}),
        400,
    );
    let grant = post(
        "register_reader",
        "/local/clients",
        &json!({
            "name": "SYNTHETIC external reader", "context_writes": []
        }),
        200,
    );
    let token = grant["token"].as_str().unwrap();
    assert_eq!(token.len(), 64);

    let external_path = "/v1/context_reference";
    let shared = example(
        "external_evidence",
        external_path,
        reference,
        fixture.external(external_path, reference, token),
        200,
    );
    assert_eq!(shared["response"], evidence);
    let note = json!({"kind": "statement", "content": "SYNTHETIC denied write"});
    let denied = example(
        "read_only_write",
        "/v1/note",
        &note,
        fixture.external("/v1/note", &note, token),
        403,
    );
    cases.extend([shared, denied]);
    let revoke_request = json!({"client_id": grant["client_id"]});
    let receipt = example(
        "revoke_reader",
        "/local/clients/revoke",
        &revoke_request,
        fixture.post("/local/clients/revoke", &revoke_request),
        200,
    );
    assert_eq!(receipt["response"]["revoked"], grant["client_id"]);
    let revoked = example(
        "revoked_reader",
        external_path,
        reference,
        fixture.external(external_path, reference, token),
        401,
    );
    cases.extend([receipt, revoked]);

    let mut snapshots = snapshot::Snapshots::default();
    snapshots.json("contract/local-capture-and-access.json", &json!(cases));
    snapshots.finish();
}

#[test]
fn project_revocation_matches_the_wire_contract() {
    let fixture = Fixture::new();
    let project = fixture.directory.join("SYNTHETIC-project");
    fs::create_dir(&project).unwrap();
    let file = project.join("notes.md");
    fs::write(&file, "# SYNTHETIC first draft\n").unwrap();
    let path = "/local/connectors";
    let config = json!({"path": project});
    let mut authorize = json!({"action": "authorize", "kind": "project.folder", "config": config});
    let rejection = fixture.post(path, &authorize);
    assert_eq!(rejection.0, 409);
    let (status, preview) = fixture.post(
        path,
        &json!({
            "action": "dry_run", "kind": "project.folder", "config": config
        }),
    );
    assert_eq!(status, 200, "{preview}");
    authorize["confirmation"] = preview["result"]["confirmation"].clone();
    let (status, granted) = fixture.post(path, &authorize);
    assert_eq!(status, 200, "{granted}");
    let id = &granted["source_id"];
    let scan = json!({"action": "project_sync", "source_id": id, "manual": true});
    // The first scan establishes a baseline. The next scan observes a changed file.
    assert_eq!(fixture.post(path, &scan).1["inserted"], 0);
    fs::write(
        &file,
        "# SYNTHETIC updated notes\n\nSYNTHETIC evidence after authorization.\n",
    )
    .unwrap();
    assert_eq!(fixture.post(path, &scan).1["inserted"], 1);
    let service = fixture.service.as_ref().unwrap();
    let store = service.store.lock().unwrap();
    use candid_store::testing::RowExt;
    let event = store
        .raw_db()
        .first(
            "SELECT event_id FROM events WHERE kind='project.file_change'",
            &[],
            |row| row.text(0),
        )
        .unwrap()
        .unwrap();
    drop(store);

    let read = json!({"action": "project_read", "event_id": event});
    let (status, available) = fixture.post(path, &read);
    assert_eq!(status, 200, "{available}");
    assert!(available["content"]
        .as_str()
        .unwrap()
        .contains("SYNTHETIC evidence"));
    let revoke = json!({"action": "revoke", "source_id": id, "delete_stored": false});
    let revoked = example(
        "revoke_project_source",
        path,
        &revoke,
        fixture.post(path, &revoke),
        200,
    );
    assert_eq!(revoked["response"]["deleted_events"], 0);
    assert_eq!(service.store.lock().unwrap().event_count().unwrap(), 1);
    let denied = example(
        "read_revoked_project",
        path,
        &read,
        fixture.post(path, &read),
        409,
    );
    let sync_denied = example(
        "sync_revoked_project",
        path,
        &scan,
        fixture.post(path, &scan),
        409,
    );

    let mut snapshots = snapshot::Snapshots::default();
    // The preview rejection has a transient filesystem path only in its request.
    authorize["config"]["path"] = json!("/tmp/SYNTHETIC-project");
    authorize.as_object_mut().unwrap().remove("confirmation");
    let preview_required = example("project_preview_required", path, &authorize, rejection, 409);
    snapshots.json(
        "contract/local-project-permission.json",
        &json!([preview_required, revoked, denied, sync_denied]),
    );
    snapshots.finish();
}

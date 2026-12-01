//! Synthetic stored blocks through the real App, Pi and MCP read paths.
use candid_service::proxy::Route;
use candid_service::{local_request, McpShell, ServeOptions, Service, ServiceClient};
use candid_store::{
    uuid_v4, ClientScope, Clock, IngestBatch, IngestEvent, IngestText, PayloadRevision,
    SourcePolicy, TimelineStore,
};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

const DAY: i64 = 86_400_000;
const HOUR: i64 = 3_600_000;

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn call(socket: &Path, path: &str, args: Value) -> (u16, Value) {
    let (status, bytes) = local_request(socket, "POST", path, args.to_string().as_bytes()).unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn bearer_call(socket: &Path, token: &str, path: &str, args: &Value) -> (u16, Value) {
    let body = args.to_string();
    let mut stream = UnixStream::connect(socket).unwrap();
    write!(stream, "POST {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).unwrap();
    let end = reply
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .unwrap();
    let head = std::str::from_utf8(&reply[..end]).unwrap();
    (
        head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_slice(&reply[end + 4..]).unwrap(),
    )
}

fn focus(store: &TimelineStore, source: &str, key: &str, at: i64) -> String {
    let mut event = IngestEvent::new(key, "app.focus", Some(at));
    event.end_ms = Some(at + 60_000);
    event.app_bundle_id = Some("org.synthetic.editor".into());
    event.text = vec![IngestText::new("body", &format!("SYNTHETIC {key}"))];
    store
        .ingest(&IngestBatch::events(source, vec![event]))
        .unwrap();
    let changed = store
        .refresh_context_blocks(at.div_euclid(DAY) * DAY)
        .unwrap();
    assert!(
        changed > 0,
        "fixture must publish a block after admitting {key}"
    );
    store.event_id(source, key).unwrap().unwrap()
}

fn mcp(shell: &McpShell, args: Value) -> Value {
    let request = json!({
        "jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"day_blocks","arguments":args}
    });
    serde_json::from_str::<Value>(&shell.handle(&request.to_string()).unwrap()).unwrap()["result"]
        .clone()
}

fn item_ids(page: &Value) -> Vec<&str> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect()
}

fn block_service() -> (Root, PathBuf, Service) {
    let root = Root(PathBuf::from(format!(
        "/tmp/candid-blocks-{}",
        &uuid_v4()[..8]
    )));
    let mut options = ServeOptions::new(root.0.join("timeline"), root.0.join("run"));
    let socket = root.0.join("run/core.sock");
    options.socket = Some(socket.clone());
    let service = Service::start(&options, |_| {}).unwrap();
    (root, socket, service)
}

#[test]
fn day_blocks_projects_the_same_revisions_for_each_authorized_view() {
    let (_root, socket, service) = block_service();
    let clock = Clock::default();
    let date = clock.zone.local(clock.now_ms()).date().pred_opt().unwrap();
    let start = clock.zone.day_start(date);
    let date = date.to_string();

    let (shared, other, mixed_events, last_event, client) = {
        let store = service.store.lock().unwrap();
        let mut private = SourcePolicy::new(true, false);
        private.agent_visible = false;
        let shared = store
            .register_source(
                "mac.desktop",
                "Synthetic shared source",
                &SourcePolicy::new(true, false),
            )
            .unwrap();
        let other = store
            .register_source(
                "mac.desktop",
                "Synthetic other source",
                &SourcePolicy::new(true, false),
            )
            .unwrap();
        let hidden = store
            .register_source("mac.desktop", "Synthetic private source", &private)
            .unwrap();
        focus(&store, &shared, "first", start + HOUR);
        focus(&store, &other, "second", start + 3 * HOUR);
        let private_event = focus(&store, &hidden, "private", start + 5 * HOUR);
        let public_event = focus(
            &store,
            &shared,
            "public inside private block",
            start + 5 * HOUR + 10_000,
        );
        let mut mixed_events = vec![private_event, public_event];
        mixed_events.sort();
        let last_event = focus(&store, &shared, "last", start + 7 * HOUR);
        assert_eq!(store.event_count().unwrap(), 5);
        let blocks: i64 = store
            .raw_db()
            .scalar(
                "SELECT COUNT(*) FROM blocks WHERE current_rev IS NOT NULL",
                &[],
            )
            .unwrap();
        assert_eq!(blocks, 4, "fixture must have stored blocks");

        let scope = ClientScope {
            sources: vec![shared.clone(), other.clone()],
            ..ClientScope::unbounded()
        };
        let client = store
            .register_client("Synthetic MCP", "mcp", &scope, None)
            .unwrap();
        (shared, other, mixed_events, last_event, client)
    };
    let args = json!({"date": date});
    let (status, app) = call(
        &socket,
        "/local/context",
        json!({"action":"day_blocks","date":date}),
    );
    assert_eq!(status, 200);
    let app_ids = item_ids(&app);
    assert_eq!(app_ids.len(), 4, "{app}");
    assert!(app["items"].as_array().unwrap().iter().all(|item| {
        item["id"].as_str().unwrap().starts_with("block:")
            && item["revision"]
                .as_i64()
                .is_some_and(|revision| revision > 0)
            && item["main"].is_null()
            && item["refs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["revision"].as_i64() == Some(1))
    }));

    let endpoint = format!("http://127.0.0.1:{}", service.port());
    let client_api =
        ServiceClient::new(&endpoint, client.token.as_deref().unwrap()).with_route(Route::Direct);
    let shell = McpShell::new(
        "synthetic",
        Box::new(move |tool, bytes| client_api.call(tool, bytes)),
    );
    let external = mcp(&shell, args.clone());
    assert_eq!(external["isError"], false, "{external}");
    let external = &external["structuredContent"];
    assert_eq!(item_ids(external), [app_ids[0], app_ids[1], app_ids[3]]);
    assert_eq!(external["items"][0], app["items"][0]);

    let config = json!({
        "version":1,
        "providers":[{"provider_id":"synthetic","name":"Synthetic","api":"openai-chat",
                      "base_url":"http://127.0.0.1:1/v1","destination":"on_device","enabled":true}],
        "models":[{"provider_id":"synthetic","model_id":"synthetic"}],
        "roles":[{"role":"agent_chat","model":{"provider_id":"synthetic","model_id":"synthetic"}}]
    });
    assert_eq!(
        call(
            &socket,
            "/local/models",
            json!({"action":"save","config":config})
        )
        .0,
        200
    );
    let (status, pi) = call(
        &socket,
        "/local/pi/start",
        json!({"run_id":"synthetic-blocks","sources":[shared]}),
    );
    assert_eq!(status, 200, "{pi}");
    assert!(pi["tools"]
        .as_array()
        .unwrap()
        .contains(&json!("day_blocks")));
    let pi_token = pi["token"].as_str().unwrap();
    let (status, pi_page) = bearer_call(&socket, pi_token, "/v1/day_blocks", &args);
    assert_eq!(status, 200, "{pi_page}");
    assert_eq!(item_ids(&pi_page), [app_ids[0], app_ids[3]]);
    assert_eq!(pi_page["items"][0], app["items"][0]);
    assert_eq!(
        bearer_call(
            &socket,
            pi_token,
            "/local/context",
            &json!({"action":"day_blocks","date":date})
        )
        .0,
        403
    );

    {
        let store = service.store.lock().unwrap();
        let mixed_revision = app["items"][2]["revision"].as_i64().unwrap();
        assert_eq!(
            store
                .context_block_event_ids(app_ids[2], mixed_revision, &client.client_id)
                .unwrap(),
            None
        );
        let owner = store
            .internal_client("Synthetic provenance owner", &ClientScope::unbounded())
            .unwrap();
        assert_eq!(
            store
                .context_block_event_ids(app_ids[2], mixed_revision, &owner)
                .unwrap(),
            Some(mixed_events)
        );
    }

    let first = mcp(&shell, json!({"date":date,"limit":1}));
    let first = &first["structuredContent"];
    assert_eq!(item_ids(first), [app_ids[0]]);
    let cursor = first["next_cursor"].as_str().unwrap();
    let continuation = json!({"date":date,"limit":1,"cursor":cursor});
    assert_eq!(
        bearer_call(&socket, pi_token, "/v1/day_blocks", &continuation).0,
        400
    );
    assert_eq!(
        mcp(&shell, json!({"date":date,"limit":2,"cursor":cursor}))["isError"],
        true
    );
    assert_eq!(
        item_ids(&mcp(&shell, continuation.clone())["structuredContent"]),
        [app_ids[1]]
    );

    {
        let store = service.store.lock().unwrap();
        store.set_source_status(&other, "revoked", None).unwrap();
        focus(&store, &shared, "new after first page", start + 9 * HOUR);
    }
    let remaining = mcp(&shell, continuation.clone());
    let remaining = &remaining["structuredContent"];
    assert_eq!(item_ids(remaining), [app_ids[3]]);
    assert!(remaining["next_cursor"].is_null());
    assert_eq!(
        item_ids(&mcp(&shell, args.clone())["structuredContent"]).len(),
        3
    );

    {
        let store = service.store.lock().unwrap();
        store.delete_events(&[last_event], "user").unwrap();
        assert_eq!(
            store
                .context_block_event_ids(app_ids[3], 1, &client.client_id)
                .unwrap(),
            None
        );
        let logged: i64 = store.raw_db().scalar(
            "SELECT COUNT(DISTINCT client_id) FROM access_log WHERE tool='day_blocks' AND result_count>0",
            &[],
        ).unwrap();
        assert_eq!(logged, 3);
    }
    assert_eq!(
        mcp(&shell, continuation.clone())["structuredContent"],
        json!({"items":[],"next_cursor":null})
    );
    let first_remaining = mcp(&shell, json!({"date":date,"limit":1}));
    let first_remaining = &first_remaining["structuredContent"];
    let budget = serde_json::to_vec(first_remaining).unwrap().len() as i64 + 28;
    let client_scope = ClientScope {
        sources: vec![shared.clone(), other.clone()],
        ..ClientScope::unbounded()
    };
    service
        .store
        .lock()
        .unwrap()
        .update_scope(
            &client.client_id,
            &ClientScope {
                max_result_bytes: budget,
                ..client_scope.clone()
            },
        )
        .unwrap();
    let trimmed = mcp(&shell, args.clone());
    let trimmed = &trimmed["structuredContent"];
    assert_eq!(item_ids(trimmed), [app_ids[0]]);
    assert_eq!(trimmed["truncated_by_size"], true);
    assert!(serde_json::to_vec(trimmed).unwrap().len() as i64 <= budget);
    let next = mcp(
        &shell,
        json!({"date":date, "cursor":trimmed["next_cursor"]}),
    );
    assert_eq!(item_ids(&next["structuredContent"]).len(), 1);
    {
        let store = service.store.lock().unwrap();
        store
            .update_scope(
                &client.client_id,
                &ClientScope {
                    max_result_bytes: 1,
                    ..client_scope
                },
            )
            .unwrap();
    }
    assert_eq!(mcp(&shell, args.clone())["isError"], true);
    service
        .store
        .lock()
        .unwrap()
        .revoke_client(&client.client_id)
        .unwrap();
    assert_eq!(mcp(&shell, continuation)["isError"], true);
    assert_eq!(call(&socket, "/local/pi/stop", json!({})).0, 200);
    service.stop();
}

#[test]
fn published_evidence_distinguishes_revisions_of_the_same_source_record() {
    use candid_store::context_blocks::DayBlocksRequest;

    let (_root, socket, service) = block_service();
    let clock = Clock::default();
    let date = clock.zone.local(clock.now_ms()).date().pred_opt().unwrap();
    let at = clock.zone.day_start(date) + HOUR;
    let date = date.to_string();
    let (source, event_id, owner) = {
        let store = service.store.lock().unwrap();
        let source = store
            .register_source(
                "mac.desktop",
                "Synthetic revised desktop",
                &SourcePolicy::new(true, false),
            )
            .unwrap();
        let id = focus(&store, &source, "revision-source", at);
        assert_eq!(store.event_count().unwrap(), 1);
        let owner = store
            .internal_client("Synthetic provenance owner", &ClientScope::unbounded())
            .unwrap();
        (source, id, owner)
    };
    let read = || {
        let (status, page) = call(
            &socket,
            "/local/context",
            json!({"action":"day_blocks","date":date}),
        );
        assert_eq!(status, 200, "{page}");
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        page["items"][0].clone()
    };
    let before = read();
    let before_ref = &before["refs"][0];
    let before_fingerprint = before_ref["revision_fingerprint"].as_str().unwrap();
    assert_eq!(before_ref["id"], event_id);
    assert_eq!(before_ref["revision"], 1);

    let after_fingerprint = {
        let store = service.store.lock().unwrap();
        let req = DayBlocksRequest {
            date: date.clone(),
            ..Default::default()
        };
        let internal = store.day_blocks(&req, &owner).unwrap();
        assert_eq!(
            internal["blocks"][0]["refs"][0]["revision"],
            before_fingerprint
        );

        for marker in [
            "SYNTHETIC source revision one",
            "SYNTHETIC source revision two",
        ] {
            let mut batch = IngestBatch::events(&source, vec![]);
            batch.payload_revisions.push(PayloadRevision {
                source_key: "revision-source".into(),
                payload: json!({"marker":marker}),
            });
            assert_eq!(store.ingest(&batch).unwrap().revised, 1);
        }
        assert_eq!(
            store
                .event_id(&source, "revision-source")
                .unwrap()
                .as_deref(),
            Some(event_id.as_str())
        );
        assert!(store
            .context_block_event_ids(
                before["id"].as_str().unwrap(),
                before["revision"].as_i64().unwrap(),
                &owner,
            )
            .unwrap()
            .is_none());
        assert!(
            store
                .refresh_context_blocks(at.div_euclid(DAY) * DAY)
                .unwrap()
                > 0
        );
        let internal = store.day_blocks(&req, &owner).unwrap();
        internal["blocks"][0]["refs"][0]["revision"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let after = read();
    let after_ref = &after["refs"][0];
    assert_eq!(after_ref["id"], before_ref["id"]);
    assert_eq!(after_ref["revision"], 2);
    assert_eq!(after_ref["revision_fingerprint"], after_fingerprint);
    assert_ne!(after_fingerprint, before_fingerprint);
    service.stop();
}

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
static PI_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
    let _pi_guard = PI_TEST.lock().unwrap();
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
    let resolve = |citation: &Value| {
        let mut request = citation.clone();
        request["action"] = json!("context_reference");
        let (status, response) = call(&socket, "/local/context", request);
        assert_eq!(status, 200, "{response}");
        response
    };
    assert_eq!(resolve(before_ref)["status"], "available");
    assert_eq!(resolve(before_ref)["excerpt"], "SYNTHETIC revision-source");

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
    assert_eq!(resolve(before_ref), json!({"status":"unavailable","reason":"reference_unavailable"}));
    assert_eq!(resolve(after_ref)["status"], "available");
    let mut forged = before_ref.clone();
    forged["revision"] = after_ref["revision"].clone();
    assert_eq!(resolve(&forged)["status"], "unavailable");
    let mut without_fingerprint = after_ref.clone();
    without_fingerprint.as_object_mut().unwrap().remove("revision_fingerprint");
    assert_eq!(resolve(&without_fingerprint)["status"], "unavailable");

    let external = {
        let store = service.store.lock().unwrap();
        let scope = ClientScope { sources: vec![source], ..ClientScope::unbounded() };
        store.register_client("SYNTHETIC exact reference", "mcp", &scope, None).unwrap()
    };
    let token = external.token.as_deref().unwrap();
    assert_eq!(bearer_call(&socket, token, "/v1/context_reference", after_ref).1, resolve(after_ref));
    service.store.lock().unwrap().update_scope(&external.client_id, &ClientScope {
        sources: vec!["not-a-granted-source".into()], ..ClientScope::unbounded()
    }).unwrap();
    assert_eq!(bearer_call(&socket, token, "/v1/context_reference", after_ref).1["status"], "unavailable");
    service.stop();
}

fn publish_memory(
    store: &TimelineStore, worker: &str, source: &str, date: &str, at: i64,
    entry: &str, audience: candid_store::memory_rules::Audience,
) -> candid_store::memory_store::MemoryReceipt {
    use candid_store::{
        context_blocks::{DayBlocksRequest, EvidenceRef}, memory_rules::*, memory_store::*,
    };
    let event_key = format!("SYNTHETIC-{entry}");
    let mut event = IngestEvent::new(&event_key, "ai.turn", Some(at));
    event.actor = "self".into();
    event.payload = json!({"role":"user"});
    event.text.push(IngestText::new("body", &event_key));
    store.ingest(&IngestBatch::events(source, vec![event])).unwrap();
    let event = store.event_id(source, &event_key).unwrap().unwrap();
    store.refresh_context_blocks(at.div_euclid(DAY) * DAY).unwrap();
    let day = store.day_blocks(&DayBlocksRequest {date: date.into(), ..Default::default()}, worker).unwrap();
    let row = day["blocks"].as_array().unwrap().iter().find(|block| {
        block["refs"].as_array().unwrap().iter().any(|r| r["id"] == event)
    }).unwrap();
    let block: BlockRevision = serde_json::from_value(row.clone()).unwrap();

    let observation = format!("obs:{entry}");
    let thread = format!("thread:{entry}");
    let lease = store.start_memory_run(worker, &MemoryPlan {
        runtime_config: "SYNTHETIC rules".into(), destination: MemoryDestination::OnDevice,
        blocks: vec![block.clone()], inputs: vec![],
        writes: [ObjectKey::Entry(entry.into()), ObjectKey::Observation(observation.clone()),
                 ObjectKey::Thread(thread.clone())].into_iter()
            .map(|object| MemoryWrite {object, revision: None}).collect(),
        progress: Some(MemoryBatchProgress {
            source: source.into(), phase: MemoryPhase::Recent, cursor: at,
            input_keys: vec![event.clone()], total: None, settled: true,
        }),
        other_progress: vec![],
        dispatch_job: None,
        dispatch_more: vec![],
    }, 1_000).unwrap();
    let reference = store.memory_run_references(worker, &lease).unwrap().into_iter()
        .find(|r| r.id == event).unwrap();
    let claim = Assertion { statement: event_key.clone(), refs: vec![reference.clone()] };
    store.stage_memory(worker, &lease, MemoryProposal::Observe { observation: ObservationCandidate {
        id: observation.clone(), kind: ObservationKind::Event,
        claim: ClaimKey { about: "self".into(), predicate: "prepared".into(),
            scene: "synthetic project".into(), value: entry.into() },
        statement: event_key.clone(), entries: vec![entry.into()], valid_from: at, valid_to: None,
        confirmed_at: at, confidence: Confidence::High, refs: vec![reference.clone()], audience,
    }}).unwrap();
    store.stage_memory(worker, &lease, MemoryProposal::ThreadUpsert { thread: ThreadDraft {
        id: thread.clone(), title: event_key.clone(), state: None, line: claim.clone(),
        paragraph: vec![claim], people: vec![], pending: vec![],
    }}).unwrap();
    store.stage_memory(worker, &lease, MemoryProposal::ThreadLink { thread,
        block: BlockLink { block, refs: vec![reference] },
    }).unwrap();
    let cited = Assertion { statement: event_key, refs: vec![EvidenceRef {
        id: observation, kind: "observation".into(), revision: "staged".into(), span: None,
    }] };
    store.stage_memory(worker, &lease, MemoryProposal::EntryUpsert { entry: EntryDraft {
        id: entry.into(), question: "SYNTHETIC What are you doing?".into(),
        line: cited.clone(), paragraph: vec![cited], audience,
    }}).unwrap();
    store.finish_memory_run(worker, &FinishMemoryRun {
        run_id: lease.run_id.clone(), attempt: lease.attempt,
        change_note: Some(format!("SYNTHETIC finished {entry}")),
    }).unwrap()
}

#[test]
fn published_memory_uses_the_same_wire_and_live_authority_in_app_mcp_and_pi() {
    use candid_store::memory_rules::Audience;

    let _pi_guard = PI_TEST.lock().unwrap();
    let (_root, socket, service) = block_service();
    let clock = Clock::default();
    let date = clock.zone.local(clock.now_ms()).date().pred_opt().unwrap();
    let start = clock.zone.day_start(date);
    let date = date.to_string();
    let (worker, shared, alternate, external, initial_change) = {
        let store = service.store.lock().unwrap();
        let source = |label| store.register_source("mac.desktop", label, &SourcePolicy::new(true, false)).unwrap();
        let shared = source("SYNTHETIC shared memory source");
        let alternate = source("SYNTHETIC alternate memory source");
        let worker = store.internal_client("SYNTHETIC memory worker", &ClientScope {
            writes: vec!["memory".into()], ..ClientScope::unbounded()
        }).unwrap();
        let initial = publish_memory(&store, &worker, &shared, &date, start + HOUR, "A1", Audience::External);
        publish_memory(&store, &worker, &alternate, &date, start + 2*HOUR, "A2", Audience::External);
        publish_memory(&store, &worker, &shared, &date, start + 3*HOUR, "A3", Audience::External);
        publish_memory(&store, &worker, &shared, &date, start + 4*HOUR, "A4", Audience::LocalAi);
        let external = store.register_client("SYNTHETIC external", "mcp", &ClientScope {
            sources: vec![shared.clone(), alternate.clone()], ..ClientScope::unbounded()
        }, None).unwrap();
        (worker, shared, alternate, external, initial.change_id.unwrap())
    };
    let home = |action: &str, mut request: Value| {
        request["action"] = json!(action);
        call(&socket, "/local/context", request)
    };
    let endpoint = format!("http://127.0.0.1:{}", service.port());
    let api = ServiceClient::new(&endpoint, external.token.as_deref().unwrap()).with_route(Route::Direct);
    let shell = McpShell::new("synthetic", Box::new(move |tool, bytes| api.call(tool, bytes)));
    let mcp_call = |tool, arguments| {
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":tool,"arguments":arguments}});
        serde_json::from_str::<Value>(&shell.handle(&request.to_string()).unwrap()).unwrap()["result"].clone()
    };
    let owner = home("about_me", json!({"level":"evidence"})).1;
    assert_eq!(item_ids(&owner).len(), 4);
    let external_page = mcp_call("about_me", json!({"level":"evidence"}));
    assert_eq!(external_page["isError"], false, "{external_page}");
    let external_page = &external_page["structuredContent"];
    let external_ids = item_ids(external_page);
    assert_eq!(external_ids.len(), 3);
    assert!(!external_ids.contains(&"A4"));
    let entry = |page: &Value, id| page["items"].as_array().unwrap().iter()
        .find(|item| item["id"] == id).unwrap().clone();
    assert_eq!(entry(&owner, "A1"), entry(external_page, "A1"));
    assert_eq!(home("about_me", json!({"entries":["A1"]})).1["items"][0].get("refs"), None);
    let cite = entry(external_page, "A1")["refs"][0].clone();
    assert_eq!(cite["kind"], "observation");
    let excerpt = home("context_reference", cite.clone()).1;
    assert_eq!(excerpt["excerpt"], "SYNTHETIC-A1");
    assert_eq!(mcp_call("context_reference", cite)["structuredContent"], excerpt);
    assert!(excerpt["refs"][0]["revision_fingerprint"].is_string());
    let alternate_cite = entry(external_page, "A2")["refs"][0].clone();
    let alternate_excerpt = home("context_reference", alternate_cite.clone()).1;
    assert_eq!(alternate_excerpt["excerpt"], "SYNTHETIC-A2");
    let alternate_evidence = alternate_excerpt["refs"][0].clone();
    assert_eq!(mcp_call("context_reference", alternate_cite.clone())["structuredContent"], alternate_excerpt);
    assert_eq!(mcp_call("context_reference", alternate_evidence.clone())["structuredContent"]["status"], "available");
    let thread = home("work_thread", json!({"id":"thread:A1"})).1;
    assert_eq!(thread["blocks"].as_array().unwrap().len(), 1);
    assert_eq!(thread, mcp_call("work_thread", json!({"id":"thread:A1"}))["structuredContent"]);
    assert_eq!(item_ids(&home("work_threads", json!({})).1).len(), 4);
    let coldstart = home("coldstart", json!({})).1;
    assert_eq!(coldstart["state"], "preliminary");
    assert_eq!(coldstart["sources"].as_array().unwrap().len(), 2);

    let config = json!({
        "version":1,
        "providers":[{"provider_id":"synthetic","name":"Synthetic","api":"openai-chat",
            "base_url":"http://127.0.0.1:1/v1","destination":"on_device","enabled":true}],
        "models":[{"provider_id":"synthetic","model_id":"synthetic"}],
        "roles":[{"role":"agent_chat","model":{"provider_id":"synthetic","model_id":"synthetic"}}]
    });
    assert_eq!(call(&socket, "/local/models", json!({"action":"save","config":config})).0, 200);
    let (status, pi) = call(&socket, "/local/pi/start", json!({"run_id":"synthetic-memory","sources":[shared]}));
    assert_eq!(status, 200, "{pi}");
    let token = pi["token"].as_str().unwrap();
    let (status, pi_page) = bearer_call(&socket, token, "/v1/about_me", &json!({"level":"evidence"}));
    assert_eq!(status, 200, "{pi_page}");
    assert_eq!(item_ids(&pi_page).len(), 2);
    assert_eq!(entry(&pi_page, "A1"), entry(external_page, "A1"));
    assert_eq!(bearer_call(&socket, token, "/v1/correct", &json!({"target":"A1","text":"SYNTHETIC"})).0, 403);
    assert_eq!(call(&socket, "/local/pi/stop", json!({})).0, 200);

    let page_one = mcp_call("about_me", json!({"limit":1}));
    let cursor = page_one["structuredContent"]["next_cursor"].clone();
    assert!(cursor.is_string());
    let continuation = json!({"limit":1,"cursor":cursor});
    assert_eq!(home("about_me", continuation.clone()).0, 400);
    let next = mcp_call("about_me", continuation.clone());
    assert_eq!(next["isError"], false, "{next}");
    {
        let store = service.store.lock().unwrap();
        publish_memory(&store, &worker, &shared, &date, start + 5*HOUR, "A5", Audience::External);
        store.update_scope(&external.client_id, &ClientScope {
            sources: vec![shared.clone()], writes: vec!["audience".into()], ..ClientScope::unbounded()
        }).unwrap();
    };
    let first_id = page_one["structuredContent"]["items"][0]["id"].as_str().unwrap();
    let expected = external_ids.iter().copied()
        .skip_while(|id| *id != first_id).skip(1).filter(|id| *id != "A2")
        .take(1).collect::<Vec<_>>();
    let next = mcp_call("about_me", continuation);
    assert_eq!(item_ids(&next["structuredContent"]), expected);
    let unavailable = json!({"status":"unavailable","reason":"reference_unavailable"});
    for reference in [&alternate_cite, &alternate_evidence] {
        assert_eq!(mcp_call("context_reference", reference.clone())["structuredContent"], unavailable);
        assert_eq!(home("context_reference", reference.clone()).1["status"], "available");
    }
    assert_eq!(mcp_call("correct", json!({"target":"A1","text":"SYNTHETIC not authorized"}))["isError"], true);
    assert_eq!(mcp_call("audience", json!({"target":"A1","level":"self"}))["isError"], false);
    assert_eq!(mcp_call("audience", json!({"target":"A1","level":"external"}))["isError"], true);
    assert_eq!(entry(&home("about_me", json!({})).1, "A1")["audience"], "self");
    assert_eq!(mcp_call("about_me", json!({"entries":["A1"]}))["structuredContent"], json!({"items":[],"next_cursor":null}));
    assert_eq!(home("note", json!({"kind":"statement","content":"SYNTHETIC private self note","target":"A1"})).0, 200);
    assert_eq!(call(&socket, "/local/clients", json!({"name":"SYNTHETIC invalid","context_writes":["memory"]})).0, 400);
    let (status, granted) = call(&socket, "/local/clients",
        json!({"name":"SYNTHETIC note writer","context_writes":["note"]}));
    assert_eq!(status, 200, "{granted}");
    let grant_token = granted["token"].as_str().unwrap();
    assert_eq!(bearer_call(&socket, grant_token, "/local/clients",
        &json!({"name":"SYNTHETIC scope escalation","context_writes":["correct"]})).0, 403);
    assert_eq!(bearer_call(&socket, grant_token, "/v1/note",
        &json!({"kind":"statement","content":"SYNTHETIC approved note"})).0, 200);
    assert_eq!(bearer_call(&socket, grant_token, "/v1/note",
        &json!({"kind":"statement","content":"SYNTHETIC hidden note","target":"A1"})).0, 403);
    assert_eq!(call(&socket, "/local/clients/revoke", json!({"client_id":granted["client_id"]})).0, 200);
    assert_eq!(bearer_call(&socket, grant_token, "/v1/note",
        &json!({"kind":"statement","content":"SYNTHETIC revoked note"})).0, 401);
    assert_eq!(home("correct", json!({"target":"A1","text":"SYNTHETIC pinned wording"})).0, 200);
    let (status, reverted) = home("undo", json!({"change_note":initial_change}));
    assert_eq!(status, 200, "{reverted}");
    assert!(!reverted["restored"].as_array().unwrap().iter().any(|row| row["id"] == "A1"));
    let updated = entry(&home("about_me", json!({"level":"evidence"})).1, "A1");
    assert_eq!(updated["status"], "corrected");
    assert_eq!(updated["line"], "SYNTHETIC pinned wording");
    assert_eq!(home("context_reference", updated["refs"][0].clone()).1["excerpt"], updated["line"]);
    assert_eq!(mcp_call("context_reference", updated["refs"][0].clone())["structuredContent"]["status"], "unavailable");
    assert_eq!(home("deny", json!({"target":"A1"})).0, 200);
    assert_eq!(home("about_me", json!({"entries":["A1"]})).1, json!({"items":[],"next_cursor":null}));

    let store = service.store.lock().unwrap();
    let unredacted: i64 = store.raw_db().scalar(
        "SELECT COUNT(*) FROM access_log WHERE tool IN ('note','correct') AND params_json LIKE '%SYNTHETIC%'", &[],
    ).unwrap();
    assert_eq!(unredacted, 0);
    store.set_source_status(&alternate, "revoked", None).unwrap();
    drop(store);
    assert_eq!(home("work_thread", json!({"id":"thread:A2"})).0, 404);
    assert_eq!(home("about_me", json!({"entries":["A2"]})).1, json!({"items":[],"next_cursor":null}));
    assert!(!item_ids(&home("work_threads", json!({})).1).contains(&"thread:A2"));
    for reference in [alternate_cite, alternate_evidence] {
        assert_eq!(home("context_reference", reference).1, unavailable);
    }
    assert_eq!(entry(&home("about_me", json!({"level":"evidence"})).1, "A3"), entry(&owner, "A3"));
    service.stop();
}

#[test]
fn an_owner_can_publish_the_exact_correction_then_withdraw_it() {
    use candid_store::memory_rules::Audience;

    let (_root, socket, service) = block_service();
    let clock = Clock::default();
    let date = clock.zone.local(clock.now_ms()).date().pred_opt().unwrap();
    let start = clock.zone.day_start(date);
    let source = {
        let store = service.store.lock().unwrap();
        let source = store.register_source("mac.desktop", "SYNTHETIC collaboration source", &SourcePolicy::new(true, false)).unwrap();
        let worker = store.internal_client("SYNTHETIC memory worker", &ClientScope {
            writes: vec!["memory".into()], ..ClientScope::unbounded()
        }).unwrap();
        publish_memory(&store, &worker, &source, &date.to_string(), start + HOUR, "B2", Audience::External);
        source
    };
    let external = service.store.lock().unwrap().register_client("SYNTHETIC reader", "mcp", &ClientScope {
        sources: vec![source], writes: vec!["audience".into()], ..ClientScope::unbounded()
    }, None).unwrap();
    let token = external.token.as_deref().unwrap();
    let home = |action: &str, mut request: Value| {
        request["action"] = json!(action);
        call(&socket, "/local/context", request)
    };
    let read = || home("about_me", json!({"entries":["B2"],"level":"evidence"})).1["items"][0].clone();
    let external_items = || bearer_call(&socket, token, "/v1/about_me", &json!({"entries":["B2"]})).1["items"].clone();
    let profile = || home("collaboration_profile", json!({})).1;
    let publish = |candidate: Value| home("publish_collaboration_profile", json!({
        "preview_key":candidate["preview_key"],"expected_version":candidate["version"]
    }));
    let select = |level| home("audience", json!({"target":"B2","level":level}));
    let wording = "SYNTHETIC Check the cited decision first";
    assert_eq!(home("correct", json!({"target":"B2","text":wording})).0, 200);
    let private = read();
    assert_eq!(private["audience"], "self");
    assert_eq!(external_items(), json!([]));
    assert!(!profile()["preview"].as_str().unwrap().contains(wording));
    assert_eq!(bearer_call(&socket, token, "/v1/audience", &json!({"target":"B2","level":"external"})).0, 403);
    assert_eq!(select("external").0, 200);
    assert_eq!(read()["audience"], "external");
    assert_eq!(read()["version"], private["version"]);
    assert_eq!(external_items()[0]["line"], wording);
    let (status, posted) = publish(profile());
    assert_eq!(status, 200, "{posted}");
    assert_eq!(posted["text"], format!("- {wording}"));
    assert_eq!(select("self").0, 200);
    assert_eq!(external_items(), json!([]));
    assert_eq!(profile()["text"], "");
    assert_eq!(select("external").0, 200);
    let revised = "SYNTHETIC Read the newer decision instead";
    assert_eq!(home("correct", json!({"target":"B2","text":revised})).0, 200);
    assert_eq!(read()["audience"], "self");
    assert_eq!(external_items(), json!([]));
    assert_eq!(profile()["text"], "");
    assert_eq!(select("external").0, 200);
    assert_eq!(external_items()[0]["line"], revised);
    assert_eq!(publish(profile()).1["text"], format!("- {revised}"));
    service.stop();
}

use super::*;
use crate::db::RowExt;
use crate::fixtures::{fixture_path, temp_root, test_clock, FIXED_NOW_MS};
use crate::{IngestBatch, IngestEvent, IngestText, SourcePolicy};
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;

fn fixture() -> Value {
    serde_json::from_slice(&std::fs::read(fixture_path("context-tools/synthetic.json")).unwrap())
        .unwrap()
}

#[derive(Clone, Deserialize)]
struct Row {
    id: String,
    audience: ContextAudience,
    framework_ceiling: Option<ContextAudience>,
    refs: Vec<String>,
    position: i64,
    revision: i64,
}

struct World {
    store: TimelineStore,
    root: PathBuf,
    sources: HashMap<String, String>,
    events: HashMap<String, String>,
    rows: Vec<Row>,
    owner: String,
    pi: String,
    external: String,
}

impl World {
    fn new() -> Self {
        let root = temp_root("context-tools");
        let store = TimelineStore::open(&root, "candid/test", true, test_clock()).unwrap();
        let scope = ClientScope::unbounded();
        let owner = store.internal_client("Synthetic App", &scope).unwrap();
        let pi = "synthetic-context-pi".to_owned();
        let pi_token = store
            .attach_agent_client(&pi, "Synthetic Pi", &scope)
            .unwrap();
        assert_eq!(
            store.client_id_for_token(&pi_token).unwrap().as_deref(),
            Some(pi.as_str())
        );
        let external = store
            .register_client("Synthetic MCP", "mcp", &scope, None)
            .unwrap();
        let external = store
            .client_id_for_token(external.token.as_deref().unwrap())
            .unwrap()
            .unwrap();
        let mut sources = HashMap::new();
        let mut events = HashMap::new();
        for kind in ["shared", "alternate"] {
            let source = store
                .register_source(
                    "mac.desktop",
                    &format!("Synthetic {kind}"),
                    &SourcePolicy::new(true, false),
                )
                .unwrap();
            let mut event = IngestEvent::new(kind, "screen.text", Some(FIXED_NOW_MS));
            event.text = vec![IngestText::new("body", &format!("SYNTHETIC {kind}"))];
            store
                .ingest(&IngestBatch::events(&source, vec![event]))
                .unwrap();
            events.insert(kind.into(), store.event_id(&source, kind).unwrap().unwrap());
            sources.insert(kind.into(), source);
        }
        Self {
            store,
            root,
            sources,
            events,
            owner,
            pi,
            external,
            rows: serde_json::from_value(fixture()["rows"].clone()).unwrap(),
        }
    }

    // This is a fixture projection, not an implementation of about_me. Use the store's event
    // scope and text reader so changing a grant or deleting an event changes the very next call.
    fn read(
        &self,
        client: &str,
        reader: ContextAudience,
        action: &str,
        args: Value,
        latest: i64,
    ) -> Result<Value> {
        let request = ContextRequest::from_tool(action, args)?;
        self.store.with_context_access(
            &request, client, reader, |response: &Value| response["entries"].as_array().map(|v| v.len() as i64),
            |access| {
                let mut query = request.args().clone();
                let cursor = query.remove("cursor");
                let page = access.page(&query, cursor.as_ref().and_then(Value::as_str), latest)?;
                let mut visible = Vec::new();
                let mut newer = false;
                for row in &self.rows {
                    let ceiling = row.framework_ceiling.unwrap_or(ContextAudience::External);
                    if !access.allows(row.audience.min(ceiling)) {
                        continue;
                    }
                    let ids: Vec<String> = row.refs.iter().map(|key| self.events[key].clone()).collect();
                    let summaries = self.store.summaries(&ids, access.client)?;
                    let text_rows = self.store.paragraphs(&ids, access.client, None)?;
                    if ids.iter().any(|id| !summaries.contains_key(id) || !text_rows.iter().any(|r| &r.event_id == id)) {
                        continue;
                    }
                    if row.revision > page.snapshot() {
                        newer |= row.revision <= latest;
                        continue;
                    }
                    visible.push(row);
                }
                let remaining: Vec<&Row> = visible.iter().copied().filter(|row| {
                    page.after().is_none_or(|after| (row.position, row.id.as_str()) > after)
                }).collect();
                let limit = query.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
                let candidates = &remaining[..limit.min(remaining.len())];
                let build = |kept: &[&Row], trimmed: bool| {
                    let next = if kept.len() < remaining.len() {
                        kept.last().map(|row| page.cursor_after(row.position, &row.id))
                    } else {
                        None
                    };
                    json!({
                        "entries": kept.iter().map(|row| json!({
                            "id": row.id,
                            "question": format!("SYNTHETIC title for {}", row.id),
                            "line": format!("SYNTHETIC line for {}", row.id),
                            "refs": row.refs.iter().map(|key| &self.events[key]).collect::<Vec<_>>(),
                        })).collect::<Vec<_>>(),
                        "total": visible.len(),
                        "next_cursor": next,
                        "has_new_records": newer,
                        "truncated_by_size": trimmed
                    })
                };
                let (kept, trimmed) = super::super::core::fit(candidates, access.scope().max_result_bytes, |rows| build(rows, rows.len() < candidates.len()))?;
                if kept.is_empty() && !remaining.is_empty() {
                    return Err(TimelineError::Denied("max_result_bytes_too_small".into()));
                }
                Ok(build(&kept, trimmed))
            },
        )
    }

    fn audit(&self) -> Vec<(String, String, Option<String>, Option<i64>, String)> {
        self.store.db.query(
            "SELECT client_id,tool,denied,result_count,params_json FROM access_log ORDER BY rowid",
            &[],
            |row| (row.text(0), row.text(1), row.opt_text(2), row.opt_int(3), row.text(4)),
        ).unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn ids(response: &Value) -> Value {
    json!(response["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| &entry["id"])
        .collect::<Vec<_>>())
}

#[test]
fn local_and_tool_envelopes_select_the_same_operation_and_flat_arguments() {
    let fixture = fixture();
    for (cases, names, writes) in [
        (&fixture["reads"], READ_ACTIONS, false),
        (&fixture["writes"], WRITE_ACTIONS, true),
    ] {
        let cases = cases.as_array().unwrap();
        assert_eq!(
            cases
                .iter()
                .map(|v| v["action"].as_str().unwrap())
                .collect::<Vec<_>>(),
            names
        );
        for body in cases {
            let local = ContextRequest::from_local(body.clone()).unwrap();
            let mut args = body.as_object().unwrap().clone();
            args.remove("action");
            let tool = ContextRequest::from_tool(local.action(), Value::Object(args)).unwrap();
            assert_eq!(local.action(), tool.action());
            assert_eq!(local.args(), tool.args());
            assert_eq!(tool.writes(), writes);
        }
    }
    for name in [
        "day",
        "search",
        "thread",
        "observe",
        "entry_upsert",
        "finish_memory_run",
    ] {
        assert!(matches!(
            ContextRequest::from_tool(name, json!({})),
            Err(TimelineError::NotFound(_))
        ));
    }
    assert!(ContextRequest::from_local(json!({"action": 1})).is_err());
    assert!(ContextRequest::from_tool("about_me", json!({"action": "deny"})).is_err());
}

#[test]
fn one_projection_filters_the_whole_row_and_count_for_each_reader() {
    let w = World::new();
    let expected = fixture()["expected_ids"].clone();
    for (client, reader, key) in [
        (&w.owner, ContextAudience::Owner, "owner"),
        (&w.pi, ContextAudience::LocalAi, "local_ai"),
        (&w.external, ContextAudience::External, "external"),
        (&w.pi, ContextAudience::External, "external"),
    ] {
        let response = w.read(client, reader, "about_me", json!({}), 1).unwrap();
        assert_eq!(ids(&response), expected[key]);
        assert_eq!(response["total"], expected[key].as_array().unwrap().len());
        assert!(response["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| { v["refs"].as_array().is_some_and(|refs| !refs.is_empty()) }));
    }
    assert_eq!(
        w.read(
            &w.external,
            ContextAudience::Owner,
            "about_me",
            json!({}),
            1
        ),
        Err(TimelineError::Denied("out_of_scope".into()))
    );
    assert_eq!(
        w.read(
            &w.owner,
            ContextAudience::External,
            "about_me",
            json!({}),
            1
        ),
        Err(TimelineError::Denied("out_of_scope".into()))
    );
    let audit = w.audit();
    assert_eq!(audit[0].3, Some(6));
    assert_eq!(audit[1].3, Some(5));
    assert_eq!(audit[2].3, Some(3));
    assert_eq!(audit[4].2.as_deref(), Some("out_of_scope"));
}

#[test]
fn pages_keep_their_snapshot_and_recheck_scope_source_and_client() {
    let w = World::new();
    let reader = ContextAudience::External;
    let read = |client: &str, args, seq| w.read(client, reader, "about_me", args, seq);
    let first = read(&w.external, json!({"limit": 1}), 1).unwrap();
    assert_eq!(ids(&first), json!(["A3"]));
    let cursor = first["next_cursor"].as_str().unwrap();
    let args = json!({"limit": 1, "cursor": cursor});
    assert_eq!(
        read(&w.external, json!({"limit": 2, "cursor": cursor}), 2),
        Err(TimelineError::InvalidCursor)
    );
    assert_eq!(
        read(&w.pi, args.clone(), 2),
        Err(TimelineError::InvalidCursor)
    );
    assert_eq!(
        w.read(&w.external, reader, "context_search", args.clone(), 2),
        Err(TimelineError::InvalidCursor)
    );

    let page = read(&w.external, args.clone(), 2).unwrap();
    assert_eq!(ids(&page), json!(["A4"]));
    assert_eq!(page["has_new_records"], true);
    let tied = read(
        &w.external,
        json!({"limit": 1, "cursor": page["next_cursor"]}),
        2,
    )
    .unwrap();
    assert_eq!(ids(&tied), json!(["A5"]));
    assert!(tied["next_cursor"].is_null());

    // Narrow the client's scope, then restore it and revoke the actual source. Both hide
    // the mixed-evidence A4, and the cursor remains usable even though A3 (its anchor) disappeared.
    let narrowed = ClientScope {
        sources: vec![w.sources["shared"].clone()],
        ..ClientScope::unbounded()
    };
    w.store.update_scope(&w.external, &narrowed).unwrap();
    let scoped = read(&w.external, args.clone(), 2).unwrap();
    assert_eq!(ids(&scoped), json!(["A5"]));
    assert_eq!(scoped["total"], 1);
    w.store
        .update_scope(&w.external, &ClientScope::unbounded())
        .unwrap();
    w.store
        .set_source_status(&w.sources["alternate"], "revoked", None)
        .unwrap();
    let revoked = read(&w.external, args.clone(), 2).unwrap();
    assert_eq!(revoked, scoped);

    w.store
        .delete_source_data(&w.sources["shared"], "user")
        .unwrap();
    let deleted = read(&w.external, args.clone(), 2).unwrap();
    assert_eq!(ids(&deleted), json!([]));
    assert_eq!(deleted["total"], 0);
    assert_eq!(deleted["has_new_records"], false);
    assert!(deleted["next_cursor"].is_null());

    w.store.revoke_client(&w.external).unwrap();
    assert_eq!(
        read(&w.external, args, 2),
        Err(TimelineError::Denied("client_revoked".into()))
    );
    let audit = w.audit();
    assert_eq!(audit.last().unwrap().2.as_deref(), Some("client_revoked"));
}

#[test]
fn size_limited_pages_resume_without_silently_skipping_a_row() {
    let w = World::new();
    let args = json!({"limit": 10});
    let first = w
        .read(
            &w.external,
            ContextAudience::External,
            "about_me",
            args.clone(),
            1,
        )
        .unwrap();
    let budget = encoded_len(&first) as i64 - 1;
    let scope = ClientScope {
        max_result_bytes: budget,
        ..ClientScope::unbounded()
    };
    w.store.update_scope(&w.external, &scope).unwrap();
    let mut args = args;
    let mut collected = Vec::new();
    loop {
        let page = w
            .read(
                &w.external,
                ContextAudience::External,
                "about_me",
                args.clone(),
                1,
            )
            .unwrap();
        assert!(encoded_len(&page) as i64 <= budget);
        collected.extend(ids(&page).as_array().unwrap().iter().cloned());
        if page["next_cursor"].is_null() {
            break;
        }
        assert_eq!(page["truncated_by_size"], true);
        assert!(collected.len() < 3);
        args["cursor"] = page["next_cursor"].clone();
    }
    assert_eq!(json!(collected), ids(&first));

    w.store
        .update_scope(
            &w.external,
            &ClientScope {
                max_result_bytes: 1,
                ..scope
            },
        )
        .unwrap();
    assert_eq!(
        w.read(
            &w.external,
            ContextAudience::External,
            "about_me",
            json!({}),
            1
        ),
        Err(TimelineError::Denied("max_result_bytes_too_small".into()))
    );
}

#[test]
fn writes_require_the_exact_grant_and_preserve_audit_without_copying_the_text() {
    let w = World::new();
    let fixture = fixture();
    let writes = fixture["writes"].as_array().unwrap();
    let note = ContextRequest::from_local(writes[0].clone()).unwrap();
    let write = |request: &ContextRequest, client: &str, reader| {
        w.store.with_context_access(
            request,
            client,
            reader,
            |_| Some(1),
            |access| Ok(json!({"client_id": access.client_id()})),
        )
    };
    for request in writes
        .iter()
        .cloned()
        .map(|v| ContextRequest::from_local(v).unwrap())
    {
        let denied = w.store.with_context_access::<Value>(
            &request,
            &w.external,
            ContextAudience::External,
            |_| None,
            |_| panic!("denied operation reached the projection"),
        );
        assert_eq!(
            denied,
            Err(TimelineError::Denied("write_not_permitted".into()))
        );
        assert!(write(&request, &w.owner, ContextAudience::Owner).is_ok());
    }

    w.store
        .update_scope(
            &w.pi,
            &ClientScope {
                writes: vec!["memory".into()],
                ..ClientScope::unbounded()
            },
        )
        .unwrap();
    assert_eq!(
        write(&note, &w.pi, ContextAudience::LocalAi),
        Err(TimelineError::Denied("write_not_permitted".into()))
    );

    let granted = ClientScope {
        writes: vec!["note".into()],
        ..ClientScope::unbounded()
    };
    w.store.update_scope(&w.external, &granted).unwrap();
    assert_eq!(
        write(&note, &w.external, ContextAudience::External).unwrap()["client_id"],
        w.external
    );
    let audit = w.audit();
    let success = audit.last().unwrap();
    assert_eq!(
        (
            &success.0,
            success.1.as_str(),
            success.2.as_deref(),
            success.3
        ),
        (&w.external, "note", None, Some(1))
    );
    assert_eq!(
        serde_json::from_str::<Value>(&success.4).unwrap()["content"],
        "<redacted>"
    );
    for body in &writes[1..] {
        let request = ContextRequest::from_local(body.clone()).unwrap();
        assert_eq!(
            write(&request, &w.external, ContextAudience::External),
            Err(TimelineError::Denied("write_not_permitted".into()))
        );
    }
    w.store
        .update_scope(
            &w.external,
            &ClientScope {
                text: false,
                ..granted
            },
        )
        .unwrap();
    assert_eq!(
        write(&note, &w.external, ContextAudience::External),
        Err(TimelineError::Denied("write_not_permitted".into()))
    );
    assert_eq!(
        w.read(
            &w.external,
            ContextAudience::External,
            "about_me",
            json!({}),
            1
        ),
        Err(TimelineError::Denied("text_scope".into()))
    );
}

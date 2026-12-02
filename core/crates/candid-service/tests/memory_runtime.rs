//! Synthetic checks for the I2 assets and the frozen run boundaries, before private routes are connected.

#[path = "memory_runtime/simulation.rs"]
mod simulation;
mod support;

use candid_store::{fixtures, testing::RowExt, TimelineStore};
use serde::Deserialize;
use serde_json::{json, Value};
use simulation::*;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

const FIXTURE: &str = include_str!("../../../fixtures/memory-runtime/synthetic-batch.json");
const WORKFLOWS: &str = include_str!("../../../workflows/memory-runtime.json");
const RECIPES: &str = include_str!("../../../workflows/read-recipes.json");

struct TemporaryRoot(PathBuf);

impl Drop for TemporaryRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open() -> (TimelineStore, TemporaryRoot) {
    let root = TemporaryRoot(fixtures::temp_root("memory-runtime"));
    let store = TimelineStore::open(
        &root.0,
        "candid/memory-runtime-test",
        true,
        fixtures::test_clock(),
    )
    .unwrap();
    store.power_declare(Some(true)).unwrap();
    (store, root)
}

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

fn workflow() -> Workflow {
    serde_json::from_value(
        serde_json::from_str::<Value>(WORKFLOWS).unwrap()["memory_organize"].clone(),
    )
    .unwrap()
}

fn batch<'a>(fixture: &'a Value, workflow: &'a Workflow, limits: Limits) -> Batch<'a> {
    let data = &fixture["memory"];
    Batch::new(
        data["run_id"].as_str().unwrap(),
        data["input_revision"].as_u64().unwrap(),
        workflow,
        limits,
        &["e1", "e2", "e3"],
    )
}

fn start(store: &TimelineStore, batch: &mut Batch<'_>) -> Credential {
    batch
        .start(
            store,
            Wake::EvidenceCommitted,
            Destination::OnDevice,
            GatewayProof::EnforcedBeforeDispatch,
            0,
        )
        .unwrap()
}

fn stage(batch: &mut Batch<'_>, fixture: &Value, credential: &Credential) {
    batch
        .stage(
            credential,
            1,
            fixture["memory"]["stage_tool"].as_str().unwrap(),
            fixture["memory"]["staged_evidence"].as_str().unwrap(),
        )
        .unwrap();
}

fn reply(completion_tokens: usize) -> ModelResult {
    ModelResult::Reply(Usage {
        completion_tokens,
        cost_micros: Some(10),
    })
}

#[test]
fn new_assets_share_a_disabled_skill_and_one_summary_role() {
    let manifest: Value = serde_json::from_str(WORKFLOWS).unwrap();
    let recipes: Value = serde_json::from_str(RECIPES).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let reading = &manifest["block_reading"];
    let memory = &manifest["memory_organize"];
    assert_eq!(reading["role"], "summary");
    assert_eq!(memory["role"], "summary");
    assert_eq!(memory["write_scope"], "memory");
    assert!(recipes["recipes"][memory["recipe"].as_str().unwrap()].is_object());
    let prompt = std::fs::read_to_string(root.join(reading["prompt"].as_str().unwrap())).unwrap();
    let empty: Value = serde_json::from_str(
        prompt
            .split("```json\n")
            .nth(1)
            .unwrap()
            .split("```")
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        empty,
        json!({"title": null, "main": null, "steps": [], "links": [], "outputs": [], "side": [], "pending": [], "new": []})
    );
    let skill_path = memory["skill"].as_str().unwrap();
    assert!(skill_path.starts_with("agents/memory/"));
    let skill = std::fs::read_to_string(root.join(skill_path)).unwrap();
    assert!(skill
        .split("---\n")
        .nth(1)
        .unwrap()
        .lines()
        .any(|key| key == "enabled: false"));
    let workflow = workflow();
    assert_eq!(
        workflow.stage_tools,
        [
            "observe",
            "invalidate",
            "thread_upsert",
            "thread_link",
            "thread_merge",
            "thread_split",
            "entry_upsert"
        ]
    );
    assert_eq!(workflow.finish_tool, "finish_memory_run");
    for tool in workflow
        .stage_tools
        .iter()
        .chain(std::iter::once(&workflow.finish_tool))
    {
        assert!(
            skill.contains(&format!("`{tool}`")) || skill.contains(&format!("`{tool}(")),
            "missing from skill: {tool}"
        );
    }
}

#[test]
fn read_block_fixture_distinguishes_uncited_evidence_and_validates_support() {
    let fixture = fixture();
    assert_eq!(fixture["fixture"], "synthetic");
    let block = &fixture["block"];
    let evidence = block["evidence"].as_array().unwrap();
    let sent = block["sent_aliases"].as_array().unwrap();
    let reply = &block["reply"];
    let keys: BTreeSet<_> = reply
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from(["main", "steps", "links", "outputs", "side", "pending", "new"])
    );
    let mut cited = BTreeSet::new();
    let mut resolve = |refs: &Value| {
        let refs = refs.as_array().unwrap();
        assert!(!refs.is_empty());
        let mut unique = BTreeSet::new();
        refs.iter()
            .map(|alias| {
                assert!(
                    sent.contains(alias),
                    "reply referenced evidence absent from the request: {alias}"
                );
                let alias = alias.as_str().unwrap();
                assert!(unique.insert(alias), "duplicate reference: {alias}");
                cited.insert(alias.to_owned());
                evidence.iter().find(|row| row["alias"] == alias).unwrap()
            })
            .collect::<Vec<_>>()
    };
    resolve(&reply["main"]["refs"]);
    for group in ["steps", "outputs", "side", "pending", "new"] {
        for row in reply[group].as_array().unwrap() {
            let support = resolve(&row["refs"]);
            if group == "outputs" {
                assert!(support.iter().any(|item| item["action"] == row["kind"]));
            }
            if group == "side" {
                assert_eq!(row["count"], support.len());
            }
        }
    }
    for link in reply["links"].as_array().unwrap() {
        let from = resolve(&link["from"]);
        let to = resolve(&link["to"]);
        assert!(from
            .iter()
            .any(|a| to.iter().any(|b| a["source"] != b["source"])));
    }
    let uncited = evidence
        .iter()
        .filter_map(|row| {
            let alias = row["alias"].as_str().unwrap();
            (!cited.contains(alias)).then_some(alias)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        uncited,
        ["e5", "e6"],
        "count both unreferenced and omitted evidence"
    );
}

#[derive(Deserialize)]
struct Candidate<'a> {
    id: &'a str,
    #[serde(rename = "match")]
    selector: &'a str,
    object: &'a str,
    audience: Audience,
    #[serde(borrow)]
    sources: Vec<&'a str>,
}

#[test]
fn recipe_requires_a_task_match_and_all_support_at_the_actual_destination() {
    let recipes: Value = serde_json::from_str(RECIPES).unwrap();
    let recipes = &recipes["recipes"];
    let fixture = fixture();
    let candidates: Vec<Candidate<'_>> =
        Deserialize::deserialize(&fixture["memory"]["candidates"]).unwrap();
    let scope = Scope {
        sources: vec!["project", "mail"],
        remote_sources: vec!["project"],
    };
    let select = |name: &str, destination: Destination, requested: &[(&str, &str)]| {
        let rules = recipes[name]["entries"].as_array().unwrap();
        candidates
            .iter()
            .filter(|c| {
                requested.contains(&(c.selector, c.object))
                    && rules.iter().any(|entry| {
                        entry["match"] == c.selector
                            && entry["ids"].as_array().unwrap().iter().any(|id| id == c.id)
                    })
                    && scope.model_can_read(destination, c.audience, &c.sources)
            })
            .map(|c| (c.id, c.object))
            .collect::<Vec<_>>()
    };
    let write = [
        ("genre", "handoff"),
        ("recipient", "person:synthetic-1"),
        ("technical_domain", "demo"),
    ];
    assert_eq!(
        select("write-assist", Destination::Cloud, &write),
        [("B2", "handoff"), ("A5", "demo")]
    );
    assert_eq!(
        select("write-assist", Destination::OnDevice, &write),
        [
            ("B2", "handoff"),
            ("D1", "person:synthetic-1"),
            ("A5", "demo")
        ]
    );
    assert!(select("write-assist", Destination::Unknown, &write).is_empty());
    assert!(select("write-assist", Destination::OnDevice, &[]).is_empty());
    let dates = [("local_day", "2026-01-05"), ("local_day", "2026-01-06")];
    assert!(select("daily-review", Destination::Cloud, &dates).is_empty());
    assert_eq!(
        select("daily-review", Destination::OnDevice, &dates),
        [("B1", "2026-01-05")]
    );
    assert!(!scope.model_can_read(Destination::OnDevice, Audience::External, &["calendar"]));
    let stable = &recipes["collaboration-profile"]["entries"][0]["ids"];
    assert_eq!(stable, &json!(["G1", "G2", "G3", "G4", "B2", "B3"]));
    assert_eq!(
        recipes["external-coding"]["entries"][2]["ids"],
        json!(["G1", "G2", "G3", "G4"])
    );
}

#[test]
fn publishes_only_at_finish_and_replays_the_same_receipt_without_another_call() {
    let (store, _dir) = open();
    let fixture = fixture();
    let workflow = workflow();
    let mut batch = batch(&fixture, &workflow, workflow.ceilings);
    let c = start(&store, &mut batch);
    let call = batch.model(&store, &c, 0, 100, 20).unwrap();
    batch.model_result(1, call, reply(8)).unwrap();
    stage(&mut batch, &fixture, &c);
    assert!(batch.publication.is_none());
    assert_eq!(batch.waterline, 0);
    let note = fixture["memory"]["change_note"].as_str();
    assert_eq!(
        batch.finish(&c, 2, &workflow.finish_tool, None),
        Err(Refusal::InvalidFinish)
    );
    let receipt = batch.finish(&c, 3, &workflow.finish_tool, note).unwrap();
    assert_eq!(receipt.change_note.as_deref(), note);
    assert_eq!(receipt.staged, ["e2"]);
    assert_eq!(batch.waterline, 7);
    assert_eq!(
        batch.finish(&c, 4, &workflow.finish_tool, note).unwrap(),
        receipt
    );
    assert_eq!(
        batch.finish(&c, 5, &workflow.finish_tool, Some("different")),
        Err(Refusal::InvalidFinish)
    );
    assert_eq!(
        batch.stage(&c, 5, "observe", "e1"),
        Err(Refusal::AlreadySettled)
    );
    assert_eq!(
        batch.usage(),
        [Some(&Usage {
            completion_tokens: 8,
            cost_micros: Some(10)
        })]
    );
    assert!(matches!(
        batch.start(
            &store,
            Wake::EvidenceCommitted,
            Destination::OnDevice,
            GatewayProof::EnforcedBeforeDispatch,
            6
        ),
        Err(Refusal::AlreadySettled)
    ));
    batch.grant_revision += 1;
    assert_eq!(
        batch.finish(&c, 7, &workflow.finish_tool, note),
        Err(Refusal::AccessChanged)
    );
    assert_eq!(batch.waterline, 7);
}

#[test]
fn same_batch_waits_for_a_real_event_and_finishes_without_changes() {
    let (store, _dir) = open();
    let fixture = fixture();
    let workflow = workflow();
    let mut batch = batch(&fixture, &workflow, workflow.ceilings);
    let gateway = GatewayProof::EnforcedBeforeDispatch;
    store.power_declare(Some(false)).unwrap();
    assert!(matches!(
        batch.start(
            &store,
            Wake::EvidenceCommitted,
            Destination::OnDevice,
            gateway,
            0
        ),
        Err(Refusal::WaitingPower)
    ));
    store.power_declare(Some(true)).unwrap();
    assert!(matches!(
        batch.start(&store, Wake::None, Destination::OnDevice, gateway, 1),
        Err(Refusal::NoEvent)
    ));
    assert!(matches!(
        batch.start(&store, Wake::GateChanged, Destination::Unknown, gateway, 1),
        Err(Refusal::WaitingDestination)
    ));
    assert!(matches!(
        batch.start(
            &store,
            Wake::GateChanged,
            Destination::Cloud,
            GatewayProof::ExitReportOnly,
            1
        ),
        Err(Refusal::WaitingGateway)
    ));
    assert_eq!(batch.waterline, 0);
    assert!(batch.usage().is_empty());
    let c = batch
        .start(&store, Wake::GateChanged, Destination::OnDevice, gateway, 2)
        .unwrap();
    assert!(matches!(
        batch.start(
            &store,
            Wake::EvidenceCommitted,
            Destination::OnDevice,
            gateway,
            2
        ),
        Err(Refusal::AlreadyClaimed)
    ));
    batch.stage(&c, 3, "thread_link", "e2").unwrap();
    store.power_declare(Some(false)).unwrap();
    assert_eq!(
        batch.model(&store, &c, 4, 100, 20),
        Err(Refusal::WaitingPower)
    );
    assert!(batch.usage().is_empty());
    assert_eq!(batch.waterline, 0);
    store.power_declare(Some(true)).unwrap();
    let retry = batch
        .start(&store, Wake::GateChanged, Destination::OnDevice, gateway, 5)
        .unwrap();
    let receipt = batch
        .finish(&retry, 6, &workflow.finish_tool, None)
        .unwrap();
    assert!(receipt.staged.is_empty());
    assert!(receipt.change_note.is_none());
    assert_eq!(batch.waterline, 7);
}

#[test]
fn narrow_write_scope_and_revocation_prevent_publication() {
    let (store, _dir) = open();
    let fixture = fixture();
    let workflow = workflow();
    let mut batch = batch(&fixture, &workflow, workflow.ceilings);
    let c = start(&store, &mut batch);
    let regular_client = Credential {
        token: "ordinary-mcp-token".into(),
        ..c.clone()
    };
    assert_eq!(
        batch.stage(&regular_client, 1, "observe", "e1"),
        Err(Refusal::BadCredential)
    );
    for tool in ["block_update", "ingest", "note", "propose", "bash"] {
        assert_eq!(batch.stage(&c, 1, tool, "e1"), Err(Refusal::ForbiddenTool));
    }
    assert_eq!(
        batch.stage(&c, 1, "observe", "e4"),
        Err(Refusal::ForbiddenEvidence)
    );
    stage(&mut batch, &fixture, &c);
    let call = batch.model(&store, &c, 2, 100, 20).unwrap();
    batch.grant_revision += 1;
    assert_eq!(
        batch.model_result(3, call, reply(8)),
        Err(Refusal::AccessChanged)
    );
    assert_eq!(
        batch.finish(
            &c,
            4,
            &workflow.finish_tool,
            fixture["memory"]["change_note"].as_str()
        ),
        Err(Refusal::AccessChanged)
    );
    assert!(batch.publication.is_none());
    assert_eq!(batch.waterline, 0);
    assert_eq!(batch.usage()[0].unwrap().completion_tokens, 8);
}

#[test]
fn cancellation_timeout_and_failed_model_leave_no_publication() {
    let (store, _dir) = open();
    let fixture = fixture();
    let workflow = workflow();
    for expected in [
        Refusal::Cancelled,
        Refusal::Expired,
        Refusal::ModelFailed,
        Refusal::UsageUnknown,
    ] {
        let mut batch = batch(&fixture, &workflow, workflow.ceilings);
        let c = start(&store, &mut batch);
        stage(&mut batch, &fixture, &c);
        let call = batch.model(&store, &c, 1, 100, 20).unwrap();
        let (time, result) = match expected {
            Refusal::Cancelled => {
                batch.cancel(&c, 2).unwrap();
                (3, reply(7))
            }
            Refusal::Expired => (workflow.ceilings.wall_seconds, reply(7)),
            Refusal::ModelFailed => (2, ModelResult::Failed),
            Refusal::UsageUnknown => (2, ModelResult::MissingUsage),
            _ => unreachable!(),
        };
        assert_eq!(batch.model_result(time, call, result), Err(expected));
        assert_eq!(
            batch.finish(&c, time, &workflow.finish_tool, None),
            Err(expected)
        );
        assert!(batch.publication.is_none());
        assert_eq!(batch.waterline, 0);
        assert_eq!(
            batch.usage()[0].map(|u| u.completion_tokens),
            match expected {
                Refusal::Cancelled | Refusal::Expired => Some(7),
                _ => None,
            }
        );
        let retry = batch
            .start(
                &store,
                Wake::GateChanged,
                Destination::OnDevice,
                GatewayProof::EnforcedBeforeDispatch,
                time + 1,
            )
            .unwrap();
        assert_eq!(retry.attempt, c.attempt + 1);
        assert_ne!(retry.token, c.token);
        assert_eq!(
            batch.stage(&c, time + 1, "observe", "e1"),
            Err(Refusal::BadCredential)
        );
        assert!(batch
            .finish(&retry, time + 1, &workflow.finish_tool, None)
            .unwrap()
            .staged
            .is_empty());
    }
}

#[test]
fn hard_limits_apply_before_dispatch_and_discard_an_overrun() {
    let (store, _dir) = open();
    let fixture = fixture();
    let workflow = workflow();
    let tiny = Limits {
        model_calls: 2,
        tool_calls: 2,
        output_tokens: 10,
        request_bytes: 5,
        wall_seconds: 10,
    };
    let mut run = batch(&fixture, &workflow, tiny);
    let c = start(&store, &mut run);
    let first = run.model(&store, &c, 0, 2, 6).unwrap();
    assert_eq!(first.cap, 6);
    assert_eq!(run.model(&store, &c, 0, 2, 6), Err(Refusal::CallInFlight));
    run.model_result(1, first, reply(5)).unwrap();
    let second = run.model(&store, &c, 1, 3, 100).unwrap();
    assert_eq!(second.cap, 5);
    assert_eq!(run.model_result(2, second, reply(6)), Err(Refusal::Budget));
    assert_eq!(run.usage()[1].unwrap().completion_tokens, 6);
    assert_eq!(
        run.finish(&c, 3, &workflow.finish_tool, None),
        Err(Refusal::Budget)
    );

    for (limits, next_bytes) in [
        (tiny, 4),
        (
            Limits {
                model_calls: 1,
                ..tiny
            },
            1,
        ),
    ] {
        let mut run = batch(&fixture, &workflow, limits);
        let c = start(&store, &mut run);
        let first = run.model(&store, &c, 0, 2, 6).unwrap();
        run.model_result(1, first, reply(5)).unwrap();
        assert_eq!(
            run.model(&store, &c, 1, next_bytes, 1),
            Err(Refusal::Budget)
        );
        assert_eq!(run.usage().len(), 1, "no second provider call");
    }

    let mut run = batch(&fixture, &workflow, tiny);
    let c = start(&store, &mut run);
    stage(&mut run, &fixture, &c);
    assert_eq!(run.stage(&c, 1, "note", "e1"), Err(Refusal::ForbiddenTool));
    assert_eq!(
        run.finish(
            &c,
            2,
            &workflow.finish_tool,
            fixture["memory"]["change_note"].as_str()
        ),
        Err(Refusal::Budget)
    );
    assert!(run.publication.is_none());
    assert_eq!(run.waterline, 0);
}

#[test]
fn retry_keeps_the_batch_budget_and_rejects_late_output_from_the_cancelled_attempt() {
    let (store, _dir) = open();
    let fixture = fixture();
    let workflow = workflow();
    let limits = Limits {
        model_calls: 2,
        output_tokens: 10,
        ..workflow.ceilings
    };
    let mut run = batch(&fixture, &workflow, limits);
    let first = start(&store, &mut run);
    let old_call = run.model(&store, &first, 0, 100, 6).unwrap();
    run.cancel(&first, 1).unwrap();
    let retry = run
        .start(
            &store,
            Wake::GateChanged,
            Destination::OnDevice,
            GatewayProof::EnforcedBeforeDispatch,
            2,
        )
        .unwrap();
    let new_call = run.model(&store, &retry, 2, 100, 10).unwrap();
    assert_eq!(new_call.cap, 4, "reserve output for the unfinished call");
    assert_eq!(
        run.model_result(3, old_call, reply(3)),
        Err(Refusal::Cancelled)
    );
    run.model_result(4, new_call, reply(4)).unwrap();
    assert_eq!(run.model(&store, &retry, 5, 100, 1), Err(Refusal::Budget));
    assert_eq!(
        run.usage()
            .iter()
            .flatten()
            .map(|usage| usage.completion_tokens)
            .sum::<usize>(),
        7
    );
    assert!(run.publication.is_none());
}

#[test]
fn the_existing_pi_ledger_reserves_the_shared_daily_budget_and_accounts_for_cancellation() {
    let (store, _dir) = open();
    // The test asks only the core's reservation API. The synthetic endpoint is never called.
    let mut config = support::model_config("http://127.0.0.1:1/v1");
    config["providers"][0]["destination"] = json!("cloud");
    config["models"][1]["cost_json"] =
        json!({"currency": "USD", "per_mtok": {"input": 1.0, "output": 6.0}});
    store
        .model_command(&json!({"action": "save", "config": config}))
        .unwrap();
    store
        .model_command(&json!({"action": "set_budget", "limit_usd": 0.009}))
        .unwrap();
    let provider = &config["providers"][0];
    let body = json!({"model": "stub-text", "max_tokens": 1000,
        "messages": [{"role": "user", "content": "SYNTHETIC memory batch"}]});
    let one = store
        .agent_call_start("memory-organize", "synthetic-1", provider, &body)
        .unwrap();
    let blocked = store
        .agent_call_start("agent_chat", "synthetic-2", provider, &body)
        .unwrap_err();
    assert!(blocked.to_string().contains("waiting_global_budget"));
    store
        .agent_call_finish(
            &one,
            "cancelled",
            Some("source_or_configuration_changed"),
            &json!({"prompt_tokens": 30, "completion_tokens": 8, "cost": 0.002, "currency": "USD"}),
            None,
        )
        .unwrap();
    store
        .agent_call_start("agent_chat", "synthetic-2", provider, &body)
        .unwrap();
    let rows = store
        .raw_db()
        .query(
            "SELECT status,output_tokens,cost_source FROM ai_calls ORDER BY run_id",
            &[],
            |row| (row.text(0), row.opt_int(1), row.text(2)),
        )
        .unwrap();
    assert_eq!(
        rows,
        [
            ("cancelled".into(), Some(8), "provider".into()),
            ("error".into(), None, "unknown".into())
        ]
    );
}

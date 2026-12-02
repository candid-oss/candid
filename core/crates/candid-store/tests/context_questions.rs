//! Synthetic v17 observations and the transactional contextual question interface.
use candid_store::{
    context_blocks::{DayBlocksRequest, EvidenceRef},
    context_tools::{ContextAnswer, ContextRequest},
    fixtures,
    memory_rules::*,
    memory_store::*,
    testing::RowExt,
    ClientScope, Clock, IngestBatch, IngestEvent, IngestText, SourcePolicy, TimelineStore, Zone,
};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc,
    },
};

const DAY: i64 = 86_400_000;
const OBSERVATION: &str = "obs:synthetic-question";
const STATEMENT: &str = "SYNTHETIC chosen statement";

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Fixture {
    store: TimelineStore,
    root: Root,
    clock: Arc<AtomicI64>,
    owner: String,
    source: String,
}

fn open(path: &Path, now: Arc<AtomicI64>) -> TimelineStore {
    let clock = Clock::with(
        move || now.load(Ordering::SeqCst),
        Zone::named("Asia/Shanghai").unwrap(),
    );
    TimelineStore::open(path, "SYNTHETIC contextual question", true, clock).unwrap()
}

impl Fixture {
    fn new() -> Self {
        let root = Root(fixtures::temp_root("context-questions"));
        let at = fixtures::at(10.0);
        let clock = Arc::new(AtomicI64::new(at + 60_000));
        let store = open(&root.0, clock.clone());
        let owner = store
            .internal_client("SYNTHETIC App", &ClientScope::unbounded())
            .unwrap();
        let worker = store
            .internal_client(
                "SYNTHETIC memory owner",
                &ClientScope {
                    writes: vec!["memory".into()],
                    ..ClientScope::unbounded()
                },
            )
            .unwrap();
        let source = store
            .register_source("mac.desktop", "SYNTHETIC desktop", &SourcePolicy::default())
            .unwrap();

        let mut event = IngestEvent::new("question-proof", "ai.turn", Some(at));
        event.actor = "self".into();
        event.payload = json!({"role":"user"});
        event.text.push(IngestText::new(
            "body",
            "SYNTHETIC activity for the question",
        ));
        store
            .ingest(&IngestBatch::events(&source, vec![event]))
            .unwrap();
        store
            .refresh_context_blocks(at.div_euclid(DAY) * DAY)
            .unwrap();
        let blocks = store
            .day_blocks(
                &DayBlocksRequest {
                    date: "2027-01-15".into(),
                    ..Default::default()
                },
                &worker,
            )
            .unwrap();
        let block: BlockRevision = serde_json::from_value(blocks["blocks"][0].clone()).unwrap();
        let lease = store
            .start_memory_run(
                &worker,
                &MemoryPlan {
                    runtime_config: "SYNTHETIC fixed grounding".into(),
                    destination: MemoryDestination::OnDevice,
                    blocks: vec![block],
                    inputs: vec![],
                    writes: vec![MemoryWrite {
                        object: ObjectKey::Observation(OBSERVATION.into()),
                        revision: None,
                    }],
                    progress: None,
                    other_progress: vec![],
                    dispatch_job: None,
                    dispatch_more: vec![],
                },
                1_000,
            )
            .unwrap();
        let reference = store
            .memory_run_references(&worker, &lease)
            .unwrap()
            .into_iter()
            .find(|item| item.kind == "ai.turn")
            .unwrap();
        store
            .stage_memory(
                &worker,
                &lease,
                MemoryProposal::Observe {
                    observation: ObservationCandidate {
                        id: OBSERVATION.into(),
                        kind: ObservationKind::Event,
                        claim: ClaimKey {
                            about: "self".into(),
                            predicate: "started".into(),
                            scene: "synthetic project".into(),
                            value: "synthetic task".into(),
                        },
                        statement: "SYNTHETIC observed action".into(),
                        entries: vec!["A2".into()],
                        valid_from: at,
                        valid_to: None,
                        confirmed_at: at,
                        confidence: Confidence::High,
                        refs: vec![reference],
                        audience: Audience::External,
                    },
                },
            )
            .unwrap();
        store
            .finish_memory_run(
                &worker,
                &FinishMemoryRun {
                    run_id: lease.run_id,
                    attempt: lease.attempt,
                    change_note: Some("SYNTHETIC worked on task".into()),
                },
            )
            .unwrap();
        Self {
            store,
            root,
            clock,
            owner,
            source,
        }
    }

    fn notes(&self) -> i64 {
        self.store
            .raw_db()
            .scalar("SELECT COUNT(*) FROM memory_notes", &[])
            .unwrap()
    }
}

fn question(id: &str) -> ContextQuestion {
    ContextQuestion {
        id: id.into(),
        version: 1,
        text: "SYNTHETIC Which option fits this situation?".into(),
        // The deadline comes from the occurrence, not from each read's current clock.
        expires_at: fixtures::at(10.0) + 45 * DAY,
        audience: Audience::External,
        basis: vec![ContextQuestionBasis {
            object: ObjectKey::Observation(OBSERVATION.into()),
            revision: 1,
        }],
        options: vec![
            ContextQuestionChoice {
                id: "option".into(),
                label: "SYNTHETIC choice".into(),
                effect: ContextQuestionEffect::Statement(STATEMENT.into()),
            },
            ContextQuestionChoice {
                id: "neither".into(),
                label: "SYNTHETIC neither".into(),
                effect: ContextQuestionEffect::NoneOfAbove("SYNTHETIC neither applies".into()),
            },
            ContextQuestionChoice {
                id: "skip".into(),
                label: "SYNTHETIC skip".into(),
                effect: ContextQuestionEffect::Skip,
            },
        ],
    }
}

fn answer(id: &str, version: i64, choice: &str) -> ContextAnswer {
    ContextAnswer {
        question: id.into(),
        version,
        choice: choice.into(),
    }
}

#[test]
fn question_writes_only_the_offered_version_and_authoritative_choice() {
    let fixture = Fixture::new();
    let (store, owner) = (&fixture.store, &fixture.owner);
    let id = "synthetic-version";
    let current = || Ok(Some(question(id)));
    assert_eq!(
        store
            .answer_context_question(owner, &answer(id, 1, "option"), |_| current())
            .unwrap_err()
            .code(),
        "question_unavailable"
    );
    assert_eq!(fixture.notes(), 0);
    assert!(store
        .take_context_question_on_expand(owner, |_| Ok(None))
        .unwrap()
        .is_none());
    let shown = store
        .take_context_question_on_expand(owner, |_| current())
        .unwrap()
        .unwrap();
    let shown = serde_json::to_value(shown).unwrap();
    assert_eq!(shown["kind"], "question");
    assert_eq!(shown["id"], id);
    assert_eq!(shown["question_version"], 1);
    assert_eq!(
        shown["refs"][0],
        json!({"id":OBSERVATION,"kind":"observation","revision":1})
    );
    assert_eq!(
        shown["options"][0],
        json!({"id":"option","label":"SYNTHETIC choice"})
    );

    for (input, expected) in [
        (answer(id, 0, "option"), "invalid_input"),
        (answer(id, 2, "option"), "invalid_input"),
        (answer(id, 1, "forged"), "invalid_input"),
        (answer("unknown", 1, "option"), "question_unavailable"),
    ] {
        assert_eq!(
            store
                .answer_context_question(owner, &input, |_| current())
                .unwrap_err()
                .code(),
            expected
        );
    }
    assert_eq!(
        store
            .answer_context_question(owner, &answer(id, 1, "option"), |_| {
                let mut changed = question(id);
                changed.version = 2;
                Ok(Some(changed))
            })
            .unwrap_err()
            .code(),
        "question_unavailable"
    );
    assert_eq!(
        store
            .answer_context_question(owner, &answer(id, 1, "option"), |_| {
                let mut changed = question(id);
                changed.options[0].effect =
                    ContextQuestionEffect::Statement("SYNTHETIC changed meaning".into());
                Ok(Some(changed))
            })
            .unwrap_err()
            .code(),
        "question_unavailable"
    );
    assert_eq!(fixture.notes(), 0);

    let ContextQuestionOutcome::Answered { id: note } = store
        .answer_context_question(owner, &answer(id, 1, "option"), |_| current())
        .unwrap()
    else {
        panic!("expected an answered question")
    };
    let row = store
        .raw_db()
        .first(
            "SELECT id,kind,target,content,via FROM memory_notes",
            &[],
            |r| (r.text(0), r.text(1), r.text(2), r.text(3), r.text(4)),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        row,
        (
            note.clone(),
            "answer".into(),
            id.into(),
            STATEMENT.into(),
            owner.clone()
        )
    );
    let receipt = store
        .raw_db()
        .first(
            "SELECT value FROM store_meta WHERE key LIKE 'context.question.offer/1:%'",
            &[],
            |r| r.text(0),
        )
        .unwrap()
        .unwrap();
    let receipt: serde_json::Value = serde_json::from_str(&receipt).unwrap();
    assert_eq!(receipt["version"], 1);
    assert_eq!(
        receipt["disposition"],
        json!({"status":"answered","choice":"option","note_id":note})
    );
    assert_eq!(
        store
            .answer_context_question(owner, &answer(id, 1, "option"), |_| current())
            .unwrap_err()
            .code(),
        "question_unavailable"
    );
    assert_eq!(fixture.notes(), 1);
}

#[test]
fn question_cap_and_skip_persist_across_a_reopened_store() {
    let Fixture {
        store,
        root,
        clock,
        owner,
        ..
    } = Fixture::new();
    let id = "synthetic-skipped";
    let current = || Ok(Some(question(id)));
    let start = clock.load(Ordering::SeqCst);
    store
        .take_context_question_on_expand(&owner, |_| current())
        .unwrap()
        .unwrap();
    assert!(store
        .take_context_question_on_expand(&owner, |_| panic!("the cap precedes the rule"))
        .unwrap()
        .is_none());

    let input = ContextRequest::from_local(
        json!({"action":"answer","question":id,"version":1,"choice":"skip"}),
    )
    .unwrap();
    assert_eq!(
        store
            .answer_context_question(&owner, input.answer().unwrap(), |_| current())
            .unwrap(),
        ContextQuestionOutcome::Skipped
    );
    assert_eq!(
        store
            .raw_db()
            .scalar("SELECT COUNT(*) FROM memory_notes", &[])
            .unwrap(),
        0
    );
    drop(store);

    let store = open(&root.0, clock.clone());
    clock.store(start + 7 * DAY - 1, Ordering::SeqCst);
    assert!(store
        .take_context_question_on_expand(&owner, |_| panic!("the cap survived reopen"))
        .unwrap()
        .is_none());
    clock.store(start + 7 * DAY, Ordering::SeqCst);
    assert!(store
        .take_context_question_on_expand(&owner, |_| current())
        .unwrap()
        .is_none());
    assert_eq!(
        store
            .answer_context_question(&owner, input.answer().unwrap(), |_| current())
            .unwrap_err()
            .code(),
        "question_unavailable"
    );
    let next = "synthetic-other-occurrence";
    assert!(store
        .take_context_question_on_expand(&owner, |_| Ok(Some(question(next))))
        .unwrap()
        .is_some());
    let result = store
        .answer_context_question(&owner, &answer(next, 1, "neither"), |_| {
            Ok(Some(question(next)))
        })
        .unwrap();
    assert!(matches!(result, ContextQuestionOutcome::Answered { .. }));
    assert_eq!(
        store
            .raw_db()
            .first("SELECT content FROM memory_notes", &[], |r| r.text(0))
            .unwrap()
            .as_deref(),
        Some("SYNTHETIC neither applies")
    );
}

#[test]
fn question_rechecks_expiry_live_trigger_and_client_or_source_revocation() {
    let fixture = Fixture::new();
    let (store, owner) = (&fixture.store, &fixture.owner);
    let id = "synthetic-authority";
    let due = fixture.clock.load(Ordering::SeqCst) + 8 * DAY;
    let current = || {
        let mut q = question(id);
        q.expires_at = due;
        Ok(Some(q))
    };
    let no_write = store
        .register_client("SYNTHETIC reader", "mcp", &ClientScope::unbounded(), None)
        .unwrap()
        .client_id;
    let scope = ClientScope {
        writes: vec!["answer".into()],
        sources: vec![fixture.source.clone()],
        ..ClientScope::unbounded()
    };
    let writer = store
        .register_client("SYNTHETIC answerer", "mcp", &scope, None)
        .unwrap()
        .client_id;
    assert!(store
        .take_context_question_on_expand(&writer, |_| panic!("MCP cannot offer a question"))
        .unwrap()
        .is_none());
    assert!(store
        .take_context_question_on_expand(owner, |_| current())
        .unwrap()
        .is_some());
    let input = answer(id, 1, "option");
    assert_eq!(
        store
            .answer_context_question(&no_write, &input, |_| current())
            .unwrap_err()
            .code(),
        "memory_feedback_denied"
    );
    assert_eq!(
        store
            .answer_context_question(owner, &input, |_| Ok(None))
            .unwrap_err()
            .code(),
        "question_unavailable"
    );
    store
        .update_scope(
            &writer,
            &ClientScope {
                sources: vec!["SYNTHETIC-ungranted".into()],
                ..scope.clone()
            },
        )
        .unwrap();
    assert_eq!(
        store
            .answer_context_question(&writer, &input, |_| current())
            .unwrap_err()
            .code(),
        "question_unavailable"
    );
    store.update_scope(&writer, &scope).unwrap();
    store.revoke_client(&writer).unwrap();
    assert_eq!(
        store
            .answer_context_question(&writer, &input, |_| current())
            .unwrap_err()
            .code(),
        "memory_client_unavailable"
    );

    fixture.clock.store(due, Ordering::SeqCst);
    assert_eq!(
        store
            .answer_context_question(owner, &input, |_| current())
            .unwrap_err()
            .code(),
        "question_unavailable"
    );
    fixture.clock.store(due - 1, Ordering::SeqCst);
    store
        .set_source_status(&fixture.source, "revoked", None)
        .unwrap();
    assert_eq!(
        store
            .answer_context_question(owner, &input, |_| current())
            .unwrap_err()
            .code(),
        "question_unavailable"
    );
    assert_eq!(fixture.notes(), 0);
}

#[test]
fn question_rolls_back_the_self_note_if_writing_the_receipt_fails() {
    let fixture = Fixture::new();
    let (store, owner) = (&fixture.store, &fixture.owner);
    let id = "synthetic-rollback";
    let current = || Ok(Some(question(id)));
    assert!(store
        .memory_note(owner, NoteKind::Answer, Some(id.into()), STATEMENT)
        .is_err());
    store
        .take_context_question_on_expand(owner, |_| current())
        .unwrap()
        .unwrap();
    store
        .raw_db()
        .script(
            "CREATE TEMP TRIGGER synthetic_receipt_failure BEFORE UPDATE ON store_meta
        WHEN OLD.key LIKE 'context.question.offer/1:%'
        BEGIN SELECT RAISE(ABORT,'SYNTHETIC receipt write failed'); END;",
        )
        .unwrap();
    let input = answer(id, 1, "option");
    assert_eq!(
        store
            .answer_context_question(owner, &input, |_| current())
            .unwrap_err()
            .code(),
        "database"
    );
    assert_eq!(fixture.notes(), 0);
    let db = store.raw_db();
    assert_eq!(
        db.scalar(
            "SELECT COUNT(*) FROM changes WHERE entity_id LIKE 'note:%'",
            &[]
        )
        .unwrap(),
        0
    );
    db.script("DROP TRIGGER synthetic_receipt_failure").unwrap();
    assert!(matches!(
        store
            .answer_context_question(owner, &input, |_| current())
            .unwrap(),
        ContextQuestionOutcome::Answered { .. }
    ));
    assert_eq!(fixture.notes(), 1);
}

#[test]
fn explicitly_granted_answer_becomes_owner_self_note_evidence() {
    let fixture = Fixture::new();
    let (store, owner) = (&fixture.store, &fixture.owner);
    let scope = ClientScope {
        sources: vec![fixture.source.clone()],
        writes: vec!["answer".into()],
        ..ClientScope::unbounded()
    };
    let writer = store
        .register_client("SYNTHETIC authorized answerer", "mcp", &scope, None)
        .unwrap()
        .client_id;
    let id = "synthetic-granted";
    let input = answer(id, 1, "option");
    store
        .take_context_question_on_expand(owner, |_| Ok(Some(question(id))))
        .unwrap()
        .unwrap();
    let ContextQuestionOutcome::Answered { id: note_id } = store
        .answer_context_question(&writer, &input, |_| Ok(Some(question(id))))
        .unwrap()
    else {
        panic!("expected a recorded statement")
    };
    assert_eq!(
        store
            .raw_db()
            .first("SELECT via FROM memory_notes", &[], |r| r.text(0))
            .unwrap(),
        Some(writer)
    );

    let worker = store
        .internal_client(
            "SYNTHETIC memory owner",
            &ClientScope {
                writes: vec!["memory".into()],
                ..ClientScope::unbounded()
            },
        )
        .unwrap();
    let note_ref = EvidenceRef {
        id: note_id,
        kind: "note".into(),
        revision: "1".into(),
        span: None,
    };
    let lease = store
        .start_memory_run(
            &worker,
            &MemoryPlan {
                runtime_config: "SYNTHETIC local grounding".into(),
                destination: MemoryDestination::OnDevice,
                blocks: vec![],
                inputs: vec![note_ref.clone()],
                writes: vec![],
                progress: None,
                other_progress: vec![],
                dispatch_job: None,
                dispatch_more: vec![],
            },
            1_000,
        )
        .unwrap();
    assert_eq!(
        store.memory_run_references(&worker, &lease).unwrap(),
        [note_ref]
    );
    store.cancel_memory_run(&worker, &lease).unwrap();
}

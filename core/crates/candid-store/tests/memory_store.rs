//! End-to-end publication with an I1a block revision and a real v17 library.
mod common;
use candid_store::{
    context_blocks::{DayBlocksRequest, EvidenceRef},
    fixtures,
    memory_rules::*,
    memory_store::*,
    *,
};
use serde_json::json;

#[test]
fn v17_publishes_a_block_batch_and_enforces_live_authority() {
    let fx = common::Fx::make("memory-v17");
    let store = &fx.store;
    let owner = store
        .register_client(
            "SYNTHETIC owner",
            "internal",
            &ClientScope::unbounded(),
            None,
        )
        .unwrap()
        .client_id;
    let worker = store
        .register_client(
            "SYNTHETIC processor",
            "internal",
            &ClientScope {
                writes: vec!["memory".into()],
                ..ClientScope::unbounded()
            },
            None,
        )
        .unwrap()
        .client_id;
    let at = fixtures::at(10.0);
    let day = at - at.rem_euclid(86_400_000);
    let source = store
        .register_source("mail.imap", "SYNTHETIC", &SourcePolicy::default())
        .unwrap();
    let mut event = IngestEvent::new("sent", "mail.message", Some(at));
    event.time_basis = "source".into();
    event.payload = json!({"direction":"sent"});
    event.text.push(IngestText::new("body", "SYNTHETIC sent"));
    store
        .ingest(&IngestBatch {
            source_id: source.clone(),
            events: vec![event],
            ..Default::default()
        })
        .unwrap();
    let event = store.event_id(&source, "sent").unwrap().unwrap();
    store.curated_sync().unwrap();
    store.refresh_context_blocks(day).unwrap();
    let day = store
        .day_blocks(
            &DayBlocksRequest {
                date: "2027-01-15".into(),
                ..Default::default()
            },
            &worker,
        )
        .unwrap();
    let row = &day["blocks"][0];
    let block: BlockRevision = serde_json::from_value(row.clone()).unwrap();
    let key = ObjectKey::Entry("A2".into());
    let thread = ObjectKey::Thread("thread:synthetic".into());
    let observation = ObjectKey::Observation("obs:synthetic".into());
    let plan = MemoryPlan {
        runtime_config: "SYNTHETIC rules and model revision".into(),
        destination: MemoryDestination::OnDevice,
        blocks: vec![block.clone()],
        inputs: vec![],
        writes: vec![
            MemoryWrite {
                object: key.clone(),
                revision: None,
            },
            MemoryWrite {
                object: observation.clone(),
                revision: None,
            },
            MemoryWrite {
                object: thread.clone(),
                revision: None,
            },
        ],
        progress: Some(MemoryBatchProgress {
            source: source.clone(),
            phase: MemoryPhase::Recent,
            cursor: 1,
            input_keys: vec![event.clone()],
            total: Some(1),
            settled: true,
        }),
        other_progress: vec![],
        dispatch_job: None,
        dispatch_more: vec![],
    };
    let lease = store.start_memory_run(&worker, &plan, 1000).unwrap();
    assert_eq!(
        store.memory_run_blocks(&worker, &lease).unwrap()[0].block,
        block
    );
    let reference = store
        .memory_run_references(&worker, &lease)
        .unwrap()
        .into_iter()
        .find(|reference| reference.kind != "block")
        .unwrap();
    let claim = Assertion {
        statement: "SYNTHETIC sent a report.".into(),
        refs: vec![reference.clone()],
    };
    store
        .stage_memory(
            &worker,
            &lease,
            MemoryProposal::Observe {
                observation: ObservationCandidate {
                    id: "obs:synthetic".into(),
                    kind: ObservationKind::Event,
                    claim: ClaimKey {
                        about: "self".into(),
                        predicate: "sent".into(),
                        scene: "project".into(),
                        value: "report".into(),
                    },
                    statement: claim.statement.clone(),
                    entries: vec!["A2".into()],
                    valid_from: at,
                    valid_to: None,
                    confirmed_at: at,
                    confidence: Confidence::High,
                    refs: vec![reference.clone()],
                    audience: Audience::External,
                },
            },
        )
        .unwrap();
    store
        .stage_memory(
            &worker,
            &lease,
            MemoryProposal::ThreadUpsert {
                thread: ThreadDraft {
                    id: "thread:synthetic".into(),
                    title: "SYNTHETIC report".into(),
                    state: None,
                    line: claim.clone(),
                    paragraph: vec![claim.clone()],
                    people: vec![],
                    pending: vec![],
                },
            },
        )
        .unwrap();
    store
        .stage_memory(
            &worker,
            &lease,
            MemoryProposal::ThreadLink {
                thread: "thread:synthetic".into(),
                block: BlockLink {
                    block: block.clone(),
                    refs: vec![reference.clone()],
                },
            },
        )
        .unwrap();
    let resolved = Assertion {
        statement: claim.statement,
        refs: vec![EvidenceRef {
            kind: "observation".into(),
            id: "obs:synthetic".into(),
            revision: "staged".into(),
            span: None,
        }],
    };
    store
        .stage_memory(
            &worker,
            &lease,
            MemoryProposal::EntryUpsert {
                entry: EntryDraft {
                    id: "A2".into(),
                    question: "SYNTHETIC What is active?".into(),
                    line: resolved.clone(),
                    paragraph: vec![resolved],
                    audience: Audience::External,
                },
            },
        )
        .unwrap();
    assert!(store
        .memory_read(&key, &owner, Audience::Owner)
        .unwrap()
        .is_none());
    let request = FinishMemoryRun {
        run_id: lease.run_id.clone(),
        attempt: lease.attempt,
        change_note: Some("SYNTHETIC organized a report".into()),
    };
    assert!(store
        .finish_memory_run(
            &worker,
            &FinishMemoryRun {
                change_note: None,
                ..request.clone()
            }
        )
        .is_err());
    assert!(store
        .memory_read(&key, &owner, Audience::Owner)
        .unwrap()
        .is_none());
    assert!(store
        .memory_coldstart(&owner, Audience::Owner)
        .unwrap()
        .1
        .is_empty());
    let receipt = store.finish_memory_run(&worker, &request).unwrap();
    assert_eq!(receipt.changed.len(), 3);
    assert_eq!(store.finish_memory_run(&worker, &request).unwrap(), receipt);
    let published = store
        .memory_read(&key, &fx.client, Audience::External)
        .unwrap()
        .unwrap();
    let MemoryRecord::Entry(entry) = published.value else {
        panic!("expected entry")
    };
    assert_eq!(entry.entry.line.refs[0].revision, "1");
    assert_eq!(
        store.memory_coldstart(&owner, Audience::Owner).unwrap().1[0].processed,
        1
    );
    assert!(fx.root.join("memory/entries/A2.md").exists());

    store
        .memory_correct(&owner, "A2", "SYNTHETIC My wording.")
        .unwrap();
    assert!(store
        .memory_read(&key, &fx.client, Audience::External)
        .unwrap()
        .is_none());
    let undo = store
        .undo_memory_change(&owner, receipt.change_id.as_deref().unwrap())
        .unwrap();
    assert!(!undo.contains(&key));
    assert!(undo.contains(&thread));
    let MemoryRecord::Entry(edited) = store
        .memory_read(&key, &owner, Audience::Owner)
        .unwrap()
        .unwrap()
        .value
    else {
        panic!("expected entry")
    };
    assert_eq!(edited.entry.line.statement, "SYNTHETIC My wording.");

    let mut next = plan;
    next.runtime_config = "SYNTHETIC next".into();
    next.writes.clear();
    let next = store.start_memory_run(&worker, &next, 1000).unwrap();
    store.set_source_status(&source, "revoked", None).unwrap();
    assert!(store
        .finish_memory_run(
            &worker,
            &FinishMemoryRun {
                run_id: next.run_id,
                attempt: next.attempt,
                change_note: None,
            }
        )
        .is_err());
    assert!(store
        .memory_read(&key, &owner, Audience::Owner)
        .unwrap()
        .is_none());
    assert!(!fx.root.join("memory/entries/A2.md").exists());
}

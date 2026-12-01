use candid_store::memory_rules::*;
use candid_store::{Clock, Result, Zone};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
struct FixtureRef {
    id: String,
    kind: String,
    revision: String,
}

#[test]
fn a_read_block_only_links_the_exact_action_for_a_verified_goal() {
    // The read model uses real day_blocks field names, including a capped top-level ref list.
    let row = json!({
        "id":"block:synthetic", "revision":3, "start":1000, "end":2000,
        "main":{"statement":"SYNTHETIC progress", "refs":[{"id":"msg:progress", "kind":"message", "revision":"7", "span":null}]},
        "steps":[],
        "outputs":[{"kind":"sent","statement":"SYNTHETIC sent result",
            "refs":[{"id":"msg:progress","kind":"message","revision":"7","span":null}]}],
        "side":[], "pending":[], "links":[], "sources":["mail"], "status":"draft",
        "refs":[{"id":"msg:earlier","kind":"message","revision":"2","span":null}], "ref_count":65
    });
    let reading: BlockReading<FixtureRef> = serde_json::from_value(row).unwrap();
    let reference = reading.outputs[0].claim.refs[0].clone();
    let mut goal = VerifiedGoal {
        key: "task:SYNTHETIC".into(),
        confirmed_at: 1500,
        refs: BTreeSet::from([reference.clone()]),
        evidence_families: BTreeSet::from(["raw:action".into()]),
    };
    let candidate = reading
        .thread_candidate(&goal, |block, cited| {
            Ok(block.revision == 3 && cited == &reference)
        })
        .unwrap()
        .unwrap();
    assert_eq!(candidate.link.refs, vec![reference.clone()]);
    assert_eq!(candidate.confirmed_at, 1500);
    assert!(reading.thread_candidate(&goal, |_, _| Ok(false)).is_err());
    goal.refs = BTreeSet::from([FixtureRef {
        revision: "6".into(),
        ..reference
    }]);
    assert!(reading
        .thread_candidate(&goal, |_, _| Ok(true))
        .unwrap()
        .is_none());

    let mut prior = candidate.clone();
    prior.link.block.id = "block:split".into();
    assert_eq!(
        match_thread(&candidate, [], [prior.clone()]),
        ThreadMatch::Candidate
    );
    prior.evidence_families = BTreeSet::from(["raw:other_action".into()]);
    assert_eq!(
        match_thread(&candidate, [], [prior]),
        ThreadMatch::ReadyToStart
    );
    assert_eq!(
        match_thread(
            &candidate,
            [("thread:known".into(), candidate.goal.clone())],
            []
        ),
        ThreadMatch::Link("thread:known".into())
    );
    assert_eq!(
        match_thread(
            &candidate,
            [
                ("thread:known".into(), candidate.goal.clone()),
                ("thread:other".into(), candidate.goal.clone()),
            ],
            []
        ),
        ThreadMatch::Review
    );
}

#[test]
fn old_work_stalls_with_complete_coverage_and_side_topics_need_independent_days() {
    let zone = Zone::named("America/New_York").unwrap();
    let parse = |s| Clock::default().parse(s, false).unwrap();
    let last = parse("2026-02-27T21:00:00Z");
    let due = parse("2026-03-13T20:00:00Z");
    assert_eq!(
        thread_state(ThreadState::Active, last, due - 1, &zone, true, false),
        ThreadState::Active
    );
    assert_eq!(
        thread_state(ThreadState::Active, last, due, &zone, true, false),
        ThreadState::Stalled
    );
    assert_eq!(
        thread_state(ThreadState::Active, last, due, &zone, false, false),
        ThreadState::Active
    );
    assert_eq!(
        thread_state(ThreadState::Active, last, due, &zone, true, true),
        ThreadState::Active
    );
    assert_eq!(
        thread_state(ThreadState::Closed, last, due, &zone, true, false),
        ThreadState::Closed
    );

    let mut occurrences = [
        SideOccurrence {
            block: block("block:first"),
            at: due,
            evidence_family: "family:1".into(),
            purposeful: true,
        },
        SideOccurrence {
            block: block("block:second"),
            at: due - 3_600_000,
            evidence_family: "family:2".into(),
            purposeful: false,
        },
        SideOccurrence {
            block: block("block:third"),
            at: due - 86_400_000,
            evidence_family: "family:3".into(),
            purposeful: false,
        },
    ];
    assert!(side_ready(&occurrences, due, &zone));
    occurrences[2].evidence_family = "family:1".into();
    assert!(!side_ready(&occurrences, due, &zone));
    occurrences[2].evidence_family = "family:3".into();
    occurrences[2].at = due;
    assert!(!side_ready(&occurrences, due, &zone));
    occurrences[2].at = due - 86_400_000;
    occurrences[0].purposeful = false;
    assert!(!side_ready(&occurrences, due, &zone));
}

fn block(id: &str) -> BlockRevision {
    BlockRevision {
        id: id.into(),
        revision: 1,
    }
}

fn observation(id: &str, claim: &str, from: i64, reference: &str) -> ObservationCandidate<String> {
    ObservationCandidate {
        id: id.into(),
        claim: ClaimKey {
            about: "self".into(),
            predicate: "assigned_team".into(),
            scene: "project".into(),
            value: claim.into(),
        },
        statement: format!("SYNTHETIC {claim}"),
        kind: ObservationKind::State,
        entries: vec!["A2".into()],
        valid_from: from,
        valid_to: None,
        confirmed_at: from,
        confidence: Confidence::High,
        refs: vec![reference.into()],
        audience: Audience::External,
    }
}

#[test]
fn observations_preserve_occurrence_knowledge_time_and_verified_state_boundaries() {
    let original = observation("obs:one", "first", 10, "evidence:a")
        .observe(100)
        .unwrap();
    assert!(original.confirm(&original.value, 101).unwrap().is_none());
    let next_proof = observation("obs:one", "first", 30, "evidence:b");
    let confirmed = original.confirm(&next_proof, 110).unwrap().unwrap();
    assert_eq!(
        (
            confirmed.value.valid_from,
            confirmed.value.confirmed_at,
            confirmed.learned_at,
            confirmed.revised_at
        ),
        (10, 30, 100, 110)
    );
    assert_eq!(confirmed.value.refs, ["evidence:a", "evidence:b"]);
    assert!(confirmed.confirm(&next_proof, 111).unwrap().is_none());

    let late = observation("obs:old", "other", 20, "evidence:c")
        .observe(114)
        .unwrap();
    assert!(confirmed.invalidate(&late, 120, true).is_err());
    let replacement = observation("obs:new", "second", 40, "evidence:d")
        .observe(115)
        .unwrap();
    assert!(confirmed.invalidate(&replacement, 120, false).is_err());
    let invalidated = confirmed.invalidate(&replacement, 120, true).unwrap();
    assert_eq!(invalidated.status, ObservationStatus::Invalidated);
    assert_eq!(invalidated.value.valid_to, Some(40));
    assert_eq!(invalidated.replaced_by.as_deref(), Some("obs:new"));
    assert_eq!(invalidated.learned_at, 100);

    let mut event = original.value;
    event.kind = ObservationKind::Event;
    let mut duplicate = event.clone();
    duplicate.refs = vec!["different:selector".into()];
    let family = BTreeSet::from(["family:a".into()]);
    assert!(same_event(&event, &duplicate, &family, &family));
    duplicate.valid_from += 1;
    assert!(!same_event(&event, &duplicate, &family, &family));
    assert!(event
        .observe(100)
        .unwrap()
        .invalidate(&replacement, 120, true)
        .is_err());
}

#[test]
fn denial_survives_renamed_claims_and_lost_inputs_hide_dependents() {
    let source = observation("obs:one", "first", 10, "evidence:a");
    assert!(SelfNote::new(
        "note:1".into(),
        100,
        NoteKind::Denial,
        None,
        "SYNTHETIC".into(),
        "app".into()
    )
    .is_err());
    let note = SelfNote::new(
        "note:1".into(),
        100,
        NoteKind::Denial,
        Some(source.id.clone()),
        "SYNTHETIC".into(),
        "app".into(),
    )
    .unwrap();
    let families = BTreeSet::from(["family:a".into()]);
    let denial = Denial {
        target: note.target.unwrap(),
        claim: source.claim.clone(),
        families: families.clone(),
    };
    let mut rewritten = source.claim;
    assert!(denial.blocks("obs:new_id", &rewritten, &BTreeSet::new()));
    rewritten.scene = "other".into();
    rewritten.value = "different".into();
    assert!(denial.blocks("obs:new_id", &rewritten, &families));
    assert!(!denial.blocks(
        "obs:new_id",
        &rewritten,
        &BTreeSet::from(["family:b".into()])
    ));

    let reverse = BTreeMap::from([
        ("raw:input", vec!["block:historical", "run:uncited"]),
        ("block:historical", vec!["obs:one"]),
        ("obs:one", vec!["A2"]),
        ("run:uncited", vec!["A2", "change:one"]),
    ]);
    assert_eq!(
        affected_by_loss(["raw:input"], |key| Ok(reverse
            .get(key)
            .cloned()
            .unwrap_or_default()))
        .unwrap(),
        BTreeSet::from([
            "raw:input",
            "block:historical",
            "run:uncited",
            "obs:one",
            "A2",
            "change:one"
        ])
    );
    let refs = ["cited", "uncited"];
    assert!(!visible(
        Audience::External,
        Audience::External,
        Audience::External,
        true,
        &refs,
        |r| Ok(*r != "uncited")
    )
    .unwrap());
    assert!(!visible(
        Audience::External,
        Audience::External,
        Audience::LocalAi,
        true,
        &refs,
        |_| panic!("ceiling already hides the object")
    )
    .unwrap());
    assert!(visible(
        Audience::Owner,
        Audience::External,
        Audience::LocalAi,
        true,
        &refs,
        |_| Ok(true)
    )
    .unwrap());
}

#[derive(Default)]
struct Authority {
    alive: BTreeSet<String>,
    objects: BTreeMap<ObjectKey, (i64, bool)>,
    parents: BTreeMap<String, Vec<String>>,
}

impl BatchAuthority<String> for Authority {
    fn object(&mut self, key: &ObjectKey) -> Result<Option<ObjectVersion>> {
        Ok(self
            .objects
            .get(key)
            .map(|&(revision, protected)| ObjectVersion {
                revision,
                protected,
            }))
    }

    fn reference(&mut self, reference: &String) -> Result<ResolvedRef> {
        Ok(match reference.as_str() {
            "staged:obs:one/1" => ResolvedRef::StagedObservation("obs:one".into()),
            "note:one" if self.alive.contains(reference) => ResolvedRef::SelfNote,
            _ if self.alive.contains(reference) => ResolvedRef::Evidence,
            _ => ResolvedRef::Unavailable,
        })
    }

    fn block_contains(&mut self, block: &BlockLink<String>, reference: &String) -> Result<bool> {
        Ok(block.block.revision == 1 && self.alive.contains(reference))
    }

    fn thread_parents(&mut self, id: &str) -> Result<Vec<String>> {
        Ok(self.parents.get(id).cloned().unwrap_or_default())
    }

    fn proposal(&mut self, _: &MemoryProposal<String>, _: &[MemoryProposal<String>]) -> Result<()> {
        Ok(())
    }
}

fn assertion(text: &str, reference: &str) -> Assertion<String> {
    Assertion {
        statement: text.into(),
        refs: vec![reference.into()],
    }
}

fn entry(id: &str, reference: &str) -> EntryDraft<String> {
    EntryDraft {
        id: id.into(),
        question: "SYNTHETIC question: with punctuation".into(),
        line: assertion("SYNTHETIC summary.", reference),
        paragraph: vec![
            assertion("SYNTHETIC first.", reference),
            assertion("SYNTHETIC second.", reference),
        ],
        audience: Audience::Owner,
    }
}

fn run() -> FrozenRun<String> {
    FrozenRun {
        id: "run:synthetic".into(),
        attempt: 1,
        authorization: "authorization/1".into(),
        inputs: ["evidence:a", "note:one", "uncited:z"]
            .into_iter()
            .map(str::to_string)
            .collect(),
        expected_versions: BTreeMap::from([
            (ObjectKey::Observation("obs:one".into()), None),
            (ObjectKey::Entry("A2".into()), Some(1)),
            (ObjectKey::Entry("C1".into()), None),
            (ObjectKey::Thread("thread:one".into()), Some(1)),
            (ObjectKey::Thread("thread:two".into()), Some(1)),
        ]),
    }
}

fn live() -> LiveAttempt<'static> {
    LiveAttempt {
        id: "run:synthetic",
        attempt: 1,
        authorization: "authorization/1",
        running: true,
        lease_until: 300,
        now: 100,
    }
}

fn authority(run: &FrozenRun<String>) -> Authority {
    Authority {
        alive: run.inputs.clone(),
        objects: BTreeMap::from([
            (ObjectKey::Entry("A2".into()), (1, false)),
            (ObjectKey::Thread("thread:one".into()), (1, false)),
            (ObjectKey::Thread("thread:two".into()), (1, false)),
        ]),
        ..Authority::default()
    }
}

#[test]
fn batch_checks_uncited_inputs_expiry_versions_and_staged_order() {
    let run = run();
    let mut authority = authority(&run);
    let mut live = live();
    let obs = MemoryProposal::Observe {
        observation: observation("obs:one", "first", 10, "evidence:a"),
    };
    let update = MemoryProposal::EntryUpsert {
        entry: entry("A2", "staged:obs:one/1"),
    };
    let proposals = [obs.clone(), update.clone()];
    let validated = validate_batch(&run, &live, &proposals, &mut authority).unwrap();
    assert_eq!(validated.targets().len(), 2);
    assert_eq!(validated.proposals(), proposals);

    assert!(validate_batch(&run, &live, &[update, obs], &mut authority).is_err());
    authority.alive.remove("uncited:z");
    assert!(validate_batch(&run, &live, &proposals, &mut authority).is_err());
    assert!(validate_batch(&run, &live, &[], &mut authority).is_err());
    authority.alive.insert("uncited:z".into());
    authority
        .objects
        .insert(ObjectKey::Entry("A2".into()), (2, false));
    assert!(validate_batch(&run, &live, &proposals, &mut authority).is_err());
    authority
        .objects
        .insert(ObjectKey::Entry("A2".into()), (1, true));
    assert!(validate_batch(&run, &live, &proposals, &mut authority).is_err());
    authority
        .objects
        .insert(ObjectKey::Entry("A2".into()), (1, false));
    live.now = live.lease_until;
    assert!(validate_batch(&run, &live, &proposals, &mut authority).is_err());
    live.now = 100;
    live.authorization = "authorization/2";
    assert!(validate_batch(&run, &live, &proposals, &mut authority).is_err());
}

#[test]
fn c1_requires_user_authority_and_thread_relations_refuse_cycles() {
    let run = run();
    let mut authority = authority(&run);
    let live = live();
    let proposal = |reference| MemoryProposal::EntryUpsert {
        entry: entry("C1", reference),
    };
    assert!(validate_batch(&run, &live, &[proposal("note:one")], &mut authority).is_ok());
    assert!(validate_batch(&run, &live, &[proposal("evidence:a")], &mut authority).is_err());
    assert!(serde_json::from_value::<MemoryProposal<String>>(
        json!({"action":"note","content":"SYNTHETIC"})
    )
    .is_err());
    let merge = |from: &str, into: &str| MemoryProposal::ThreadMerge {
        from: from.into(),
        into: into.into(),
        refs: vec!["evidence:a".into()],
    };
    let first = merge("thread:one", "thread:two");
    assert!(validate_batch(&run, &live, std::slice::from_ref(&first), &mut authority).is_ok());
    assert!(validate_batch(
        &run,
        &live,
        &[first, merge("thread:two", "thread:one")],
        &mut authority
    )
    .is_err());
    authority
        .parents
        .insert("thread:two".into(), vec!["thread:one".into()]);
    assert!(validate_batch(
        &run,
        &live,
        &[merge("thread:one", "thread:two")],
        &mut authority
    )
    .is_err());
    let mut link = BlockLink {
        block: block("block:one"),
        refs: vec!["evidence:a".into()],
    };
    link.block.revision = 2;
    assert!(validate_batch(
        &run,
        &live,
        &[MemoryProposal::ThreadLink {
            thread: "thread:one".into(),
            block: link
        }],
        &mut authority
    )
    .is_err());
}

#[test]
fn markdown_renders_each_cited_sentence_and_notes_describe_actual_changes() {
    let entry = EntryVersion {
        entry: entry("A2", "obs:one"),
        status: EntryStatus::Preliminary,
        version: 1,
        updated_at: 100,
    };
    let markdown = entry.markdown(String::as_str).unwrap();
    assert!(markdown.contains("question: \"SYNTHETIC question: with punctuation\""));
    assert!(markdown.contains("SYNTHETIC summary. [ref: obs:one]\n\nSYNTHETIC first. [ref: obs:one] SYNTHETIC second. [ref: obs:one]"));
    let changed = BTreeSet::from([ObjectKey::Thread("thread:one".into())]);
    let mut finish = FinishMemoryRun {
        run_id: "run:synthetic".into(),
        attempt: 1,
        change_note: None,
    };
    let original_key = finish.request_key().unwrap();
    assert_eq!(finish.note_for(&BTreeSet::new()).unwrap(), None);
    assert!(finish.note_for(&changed).is_err());
    finish.change_note = Some("SYNTHETIC new work thread".into());
    assert_ne!(finish.request_key().unwrap(), original_key);
    assert!(finish.note_for(&BTreeSet::new()).is_err());
    let note = ChangeNote {
        id: "change:one".into(),
        at: 100,
        statement: finish.note_for(&changed).unwrap().unwrap().into(),
        run_id: finish.run_id,
        changed,
        undoable: true,
    };
    assert!(note
        .markdown()
        .unwrap()
        .contains(r#"changed: [{"kind":"thread","id":"thread:one"}]"#));
}

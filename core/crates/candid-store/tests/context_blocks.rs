use std::collections::{BTreeMap, BTreeSet};

use candid_store::context_blocks::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    evidence: Vec<Evidence>,
    interruptions: Vec<Interruption>,
    natural_boundaries: Vec<i64>,
}

fn fixture() -> Fixture {
    serde_json::from_str(include_str!(
        "../../../fixtures/context-blocks/cross-source.json"
    ))
    .unwrap()
}

fn range(start_ms: i64, end_ms: i64) -> TimeRange {
    TimeRange { start_ms, end_ms }
}

fn topic(task: &str) -> Topic {
    Topic {
        strong: BTreeSet::from([StrongAnchor::Task(task.into())]),
        ..Topic::default()
    }
}

fn point(id: &str, at_ms: i64, topic: Topic) -> Evidence {
    Evidence {
        reference: EvidenceRef {
            id: id.into(),
            kind: "event".into(),
            revision: "r1".into(),
            span: None,
        },
        source: "synthetic".into(),
        occurrence: Occurrence::Point {
            at_ms,
            uncertainty_ms: 0,
        },
        activity: Activity::Action,
        outcome: None,
        topic,
        raw_event_ids: BTreeSet::from([format!("{id}-raw")]),
    }
}

fn interval(id: &str, time: TimeRange, topic: Topic) -> Evidence {
    let mut entry = point(id, time.start_ms, topic);
    entry.occurrence = Occurrence::Interval { time };
    entry
}

fn partition(evidence: &[Evidence], natural: &[i64]) -> Vec<BlockDraft> {
    BlockTimeline::new(evidence, &[], natural)
        .unwrap()
        .partition()
}

fn times(blocks: &[BlockDraft]) -> Vec<TimeRange> {
    blocks.iter().map(|block| block.time).collect()
}

fn member<'a>(block: &'a BlockDraft, id: &str) -> &'a BlockMember {
    block
        .members
        .iter()
        .find(|member| member.reference.id == id)
        .unwrap()
}

fn apply(previous: &[BlockDraft], patch: BlockPatch) -> Vec<BlockDraft> {
    let mut output = previous.to_vec();
    output.retain(|block| {
        !patch.removed_ids.contains(&block.id)
            && !patch.upserted.iter().any(|other| other.id == block.id)
    });
    output.extend(patch.upserted);
    output.sort_by_key(|block| block.time);
    output
}

fn assert_content_matches(replay: &[BlockDraft], fresh: &[BlockDraft]) {
    assert_eq!(times(replay), times(fresh));
    for (a, b) in replay.iter().zip(fresh) {
        assert_eq!(a.members, b.members);
        assert_eq!(a.primary, b.primary);
        assert_eq!(a.sources, b.sources);
    }
    assert_eq!(
        replay
            .iter()
            .map(|block| &block.id)
            .collect::<BTreeSet<_>>()
            .len(),
        replay.len()
    );
}

#[test]
fn cross_source_timeline_preserves_selectors_and_clips_audio_through_a_coverage_gap() {
    let mut fixture = fixture();
    let timeline = BlockTimeline::new(
        &fixture.evidence,
        &fixture.interruptions,
        &fixture.natural_boundaries,
    )
    .unwrap();
    assert_eq!(timeline.coverage_gaps(), [range(280_000, 340_000)]);
    let blocks = timeline.partition();
    assert_eq!(
        times(&blocks),
        [
            range(0, 280_000),
            range(280_000, 340_000),
            range(340_000, 400_000),
            range(900_000, 900_001)
        ]
    );
    assert_eq!(
        blocks[0].sources,
        [
            "ai_chat",
            "calendar",
            "chat",
            "project_folder",
            "recording",
            "screen"
        ]
        .map(String::from)
        .into()
    );
    assert_eq!(blocks[1].sources, BTreeSet::from(["recording".to_string()]));
    assert_eq!(member(&blocks[0], "syn-browser").role, Role::Side);
    assert_eq!(member(&blocks[0], "syn-prompt").role, Role::Main);
    let chat = member(&blocks[0], "syn-chat");
    assert_eq!(
        chat.occurrence,
        Occurrence::Point {
            at_ms: 50_000,
            uncertainty_ms: 45_000
        }
    );
    let read = member(&blocks[0], "syn-read");
    assert_eq!(read.reference.revision, "r2");
    assert_eq!(
        read.reference.span,
        Some(EvidenceSpan::Characters {
            field: "body".into(),
            chunk_ord: Some(0),
            start: 2,
            end: 18
        })
    );
    assert_eq!(
        read.raw_event_ids,
        ["syn-window", "syn-frame"].map(String::from).into()
    );
    assert_eq!(
        member(&blocks[0], "syn-calendar").time,
        range(160_000, 280_000)
    );
    assert_eq!(member(&blocks[2], "syn-edit").time, range(340_000, 390_000));
    assert_eq!(
        member(&blocks[0], "syn-edit").outcome,
        Some(Outcome::Written)
    );
    assert_eq!(member(&blocks[2], "syn-edit").outcome, None);
    for (block, (start, end)) in
        blocks
            .iter()
            .zip([(5_000, 105_000), (105_000, 165_000), (165_000, 225_000)])
    {
        let asr = member(block, "syn-asr");
        assert_eq!(
            asr.reference.span,
            Some(EvidenceSpan::AudioMs { start, end })
        );
        assert_eq!(asr.reference.revision, "r5");
        assert_eq!(asr.raw_event_ids, BTreeSet::from(["syn-recording".into()]));
    }
    let all_ids: Vec<_> = blocks
        .iter()
        .flat_map(|block| &block.members)
        .map(|member| member.reference.id.as_str())
        .collect();
    assert_eq!(all_ids.iter().filter(|&&id| id == "syn-chat").count(), 1);
    assert_eq!(
        all_ids.iter().filter(|&&id| id == "syn-calendar").count(),
        1
    );
    assert!(!all_ids.contains(&"syn-received"));
    assert!(!all_ids.contains(&"syn-unknown"));

    fixture.evidence.reverse();
    fixture.evidence.push(fixture.evidence[0].clone());
    let repeated = BlockTimeline::new(
        &fixture.evidence,
        &fixture.interruptions,
        &fixture.natural_boundaries,
    )
    .unwrap()
    .partition();
    assert_eq!(repeated, blocks);
}

#[test]
fn gap_threshold_does_not_turn_passive_events_into_activity() {
    let a = topic("SYNTHETIC-A");
    let mut passive = interval("passive", range(1_000, 800_000), a.clone());
    passive.activity = Activity::Passive;
    let evidence = [
        point("first", 0, a.clone()),
        passive,
        point("exactly-five-min", 300_000, a.clone()),
        point("under-five-min", 599_999, a),
    ];
    assert_eq!(
        times(&partition(&evidence, &[])),
        [range(0, 1), range(300_000, 600_000)]
    );
    assert!(partition(&evidence[1..2], &[]).is_empty());
}

#[test]
fn explicit_idle_and_away_cut_desktop_time_even_when_a_focus_range_bridges_them() {
    let mut desktop = interval("desktop", range(0, 100), Topic::default());
    desktop.activity = Activity::Desktop;
    let evidence = [desktop, point("phone", 50, Topic::default())];
    let interruptions = [
        Interruption {
            time: range(20, 40),
            kind: InterruptionKind::Idle,
        },
        Interruption {
            time: range(40, 60),
            kind: InterruptionKind::Away,
        },
    ];
    let timeline = BlockTimeline::new(&evidence, &interruptions, &[]).unwrap();
    assert!(timeline.coverage_gaps().is_empty());
    assert_eq!(
        times(&timeline.partition()),
        [range(0, 20), range(50, 51), range(60, 100)]
    );
}

#[test]
fn new_goal_requires_a_confirmed_outcome_or_more_than_two_minutes() {
    let a = topic("SYNTHETIC-A");
    let b = topic("SYNTHETIC-B");
    let mut evidence = [
        interval("a", range(0, 60_000), a),
        point("b-first", 60_000, b.clone()),
        point("b-later", 180_000, b),
    ];
    let blocks = partition(&evidence, &[]);
    assert_eq!(times(&blocks), [range(0, 180_001)]);
    assert_eq!(member(&blocks[0], "b-first").role, Role::Side);

    evidence[2].occurrence = Occurrence::Point {
        at_ms: 180_001,
        uncertainty_ms: 0,
    };
    assert_eq!(
        times(&partition(&evidence, &[])),
        [range(0, 60_000), range(60_000, 180_002)]
    );

    evidence[1].outcome = Some(Outcome::Sent);
    assert_eq!(
        times(&partition(&evidence[..2], &[])),
        [range(0, 60_000), range(60_000, 60_001)]
    );
}

#[test]
fn overlapping_unanchored_action_does_not_shorten_a_confirmed_new_goal() {
    let a = topic("SYNTHETIC-A");
    let b = topic("SYNTHETIC-B");
    let evidence = [
        interval("a", range(0, 60_000), a),
        interval("b-confirmed", range(60_000, 240_000), b),
        point("unanchored", 62_000, Topic::default()),
    ];
    let blocks = partition(&evidence, &[]);
    assert_eq!(times(&blocks), [range(0, 60_000), range(60_000, 240_000)]);
    assert_eq!(member(&blocks[1], "unanchored").role, Role::Side);
}

#[test]
fn brief_return_to_the_same_anchor_keeps_a_separate_document_output_aside() {
    let doc = |key: &str| Topic {
        strong: BTreeSet::from([StrongAnchor::Document(key.into())]),
        ..Topic::default()
    };
    let a = doc("synthetic/main");
    let mut side = point("brief-edit", 60_000, doc("synthetic/side"));
    side.outcome = Some(Outcome::Written);
    let mut evidence = [
        interval("main", range(0, 60_000), a.clone()),
        side,
        point("return", 150_000, a),
    ];
    let blocks = partition(&evidence, &[]);
    assert_eq!(times(&blocks), [range(0, 150_001)]);
    assert_eq!(member(&blocks[0], "brief-edit").role, Role::Side);

    evidence[2].occurrence = Occurrence::Point {
        at_ms: 150_001,
        uncertainty_ms: 0,
    };
    assert_eq!(
        times(&partition(&evidence, &[])),
        [range(0, 60_000), range(60_000, 150_002)]
    );
}

#[test]
fn two_independent_weak_signals_support_main_but_two_keywords_count_once() {
    let keyword_set = BTreeSet::from(["synthetic status".into(), "synthetic weekly".into()]);
    let a = Topic {
        weak: BTreeMap::from([
            (WeakSignal::Keywords, keyword_set.clone()),
            (
                WeakSignal::Project,
                BTreeSet::from(["synthetic test".into()]),
            ),
        ]),
        ..Topic::default()
    };
    let weak = Topic {
        weak: BTreeMap::from([(WeakSignal::Keywords, keyword_set)]),
        ..Topic::default()
    };
    let evidence = [
        point("first", 0, a.clone()),
        point("one", 100, weak),
        point("two", 200, a),
    ];
    let blocks = partition(&evidence, &[]);
    assert_eq!(blocks.len(), 1);
    assert_eq!(member(&blocks[0], "one").role, Role::Side);
    assert_eq!(member(&blocks[0], "two").role, Role::Main);
    assert_eq!(
        member(&partition(&evidence[1..2], &[])[0], "one").role,
        Role::Main
    );
}

#[test]
fn cap_uses_latest_natural_boundary_then_hard_limit_and_places_edge_points_once() {
    let a = topic("SYNTHETIC-A");
    let evidence = [
        interval("work", range(0, 8_000_000), a.clone()),
        point("exact-edge", 3_500_000, a),
    ];
    let blocks = partition(&evidence, &[1_000_000, 3_500_000]);
    assert_eq!(
        times(&blocks),
        [
            range(0, 3_500_000),
            range(3_500_000, 7_100_000),
            range(7_100_000, 8_000_000)
        ]
    );
    assert_eq!(blocks[0].members.len(), 1);
    assert_eq!(
        member(&blocks[1], "exact-edge").time,
        range(3_500_000, 3_500_001)
    );
    assert_eq!(member(&blocks[2], "work").time, range(7_100_000, 8_000_000));

    // Without a known topic a window change is not a boundary by itself: untitled work is cut near 30 minutes,
    // at the latest window change before that.
    let unknown = [interval("untitled", range(0, 200_000), Topic::default())];
    assert_eq!(times(&partition(&unknown, &[100_000])), [range(0, 200_000)]);
    let long = [interval("untitled", range(0, 3_000_000), Topic::default())];
    assert_eq!(
        times(&partition(&long, &[100_000, 1_500_000, 1_900_000])),
        [range(0, 1_500_000), range(1_500_000, 3_000_000)]
    );
}

#[test]
fn late_send_splits_and_retraction_merges_only_the_affected_drafts() {
    let a = topic("SYNTHETIC-A");
    let mut later_action = point("other-send", 60_000, topic("SYNTHETIC-B"));
    later_action.outcome = Some(Outcome::Sent);
    let mut later = point("later", 190_000, a.clone());
    later.outcome = Some(Outcome::Written);
    let mut evidence = vec![
        point("first", 0, a.clone()),
        later,
        point("the next island", 1_000_000, a),
    ];
    let original = partition(&evidence, &[]);
    evidence.push(later_action);
    let timeline = BlockTimeline::new(&evidence, &[], &[]).unwrap();
    let patch = timeline.recut(&original, &[range(60_000, 60_001)]).unwrap();
    assert_eq!(patch.upserted.len(), 3);
    assert!(patch.removed_ids.is_empty());
    let split = apply(&original, patch);
    assert_content_matches(&split, &timeline.partition());
    assert_eq!(split[0].id, original[0].id);
    assert_eq!(split.last(), original.last());
    assert_eq!(
        timeline.recut(&split, &[range(60_000, 60_001)]).unwrap(),
        BlockPatch {
            removed_ids: vec![],
            upserted: vec![]
        }
    );

    evidence.pop();
    let timeline = BlockTimeline::new(&evidence, &[], &[]).unwrap();
    let patch = timeline.recut(&split, &[range(60_000, 60_001)]).unwrap();
    assert_eq!(
        patch.removed_ids,
        [split[1].id.clone(), split[2].id.clone()]
    );
    assert_eq!(patch.upserted, original[..1]);
    assert_eq!(apply(&split, patch), original);
}

#[test]
fn replay_matches_full_cut_for_insertions_deletions_and_moves() {
    let a = topic("SYNTHETIC-A");
    let b = topic("SYNTHETIC-B");
    let source: Vec<_> = (0..34)
        .map(|i| {
            let at = i * 170_000 + (i / 7) * 500_000;
            if i % 5 == 0 {
                interval(&format!("syn-{i}"), range(at, at + 240_000), a.clone())
            } else {
                point(
                    &format!("syn-{i}"),
                    at,
                    if i % 3 == 0 { a.clone() } else { b.clone() },
                )
            }
        })
        .collect();
    let old = partition(&source, &[]);
    for (index, original) in source.iter().enumerate() {
        let dirty = match original.occurrence {
            Occurrence::Point { at_ms, .. } => range(at_ms, at_ms + 1),
            Occurrence::Interval { time } => time,
            _ => unreachable!(),
        };
        let mut changed = source.clone();
        changed.remove(index);
        let timeline = BlockTimeline::new(&changed, &[], &[]).unwrap();
        let deletion = apply(&old, timeline.recut(&old, &[dirty]).unwrap());
        assert_content_matches(&deletion, &timeline.partition());

        let restored = BlockTimeline::new(&source, &[], &[]).unwrap();
        assert_content_matches(
            &apply(&deletion, restored.recut(&deletion, &[dirty]).unwrap()),
            &old,
        );

        let destination = range(dirty.start_ms + 480_000, dirty.end_ms + 480_000);
        let mut moved = original.clone();
        moved.occurrence = Occurrence::Interval { time: destination };
        changed.push(moved);
        let timeline = BlockTimeline::new(&changed, &[], &[]).unwrap();
        let moved_blocks = apply(&old, timeline.recut(&old, &[dirty, destination]).unwrap());
        assert_content_matches(&moved_blocks, &timeline.partition());
    }
}

#[test]
fn revising_coverage_only_replaces_blocks_with_changed_references() {
    let fixture = fixture();
    let original = BlockTimeline::new(&fixture.evidence, &[], &fixture.natural_boundaries)
        .unwrap()
        .partition();
    let revised = BlockTimeline::new(
        &fixture.evidence,
        &fixture.interruptions,
        &fixture.natural_boundaries,
    )
    .unwrap();
    let dirty = fixture.interruptions[0].time;
    let patch = revised.recut(&original, &[dirty]).unwrap();
    let replay = apply(&original, patch);
    assert_content_matches(&replay, &revised.partition());
    assert_eq!(replay[0].id, original[0].id);
    assert_eq!(replay.last(), original.last());
    assert_eq!(replay[1].members.len(), 1);
    assert_eq!(
        replay[1].members[0].raw_event_ids,
        BTreeSet::from(["syn-recording".into()])
    );
}

#[test]
fn invalid_and_contradictory_provenance_is_rejected() {
    let fixture = fixture();
    let mut contradictory = fixture.evidence[0].clone();
    contradictory.raw_event_ids.clear();
    assert!(BlockTimeline::new(&[contradictory], &[], &[]).is_err());
    let mut revised = fixture.evidence[0].clone();
    revised.reference.revision = "r3".into();
    assert!(BlockTimeline::new(&[fixture.evidence[0].clone(), revised], &[], &[]).is_err());

    let mut recording = fixture.evidence[6].clone();
    recording.reference.span = Some(EvidenceSpan::AudioMs { start: 0, end: 10 });
    assert!(BlockTimeline::new(&[recording], &[], &[]).is_err());
    let mut recording = fixture.evidence[6].clone();
    recording.reference.span = Some(EvidenceSpan::AudioMs {
        start: 5_001,
        end: 225_001,
    });
    assert!(BlockTimeline::new(&[fixture.evidence[6].clone(), recording], &[], &[]).is_err());
}

fn doc(key: &str) -> Topic {
    Topic {
        strong: BTreeSet::from([StrongAnchor::Document(key.into())]),
        ..Topic::default()
    }
}

#[test]
fn a_different_object_held_more_than_five_minutes_starts_a_block() {
    let held = [
        interval("a", range(0, 600_000), doc("synthetic/a")),
        interval("b", range(600_000, 1_200_000), doc("synthetic/b")),
    ];
    assert_eq!(times(&partition(&held, &[])), [range(0, 600_000), range(600_000, 1_200_000)]);

    // Three minutes on another page, then nothing else: one block, the visit is side work.
    let brief = [
        interval("a", range(0, 600_000), doc("synthetic/a")),
        interval("b", range(600_000, 780_000), doc("synthetic/b")),
    ];
    let blocks = partition(&brief, &[]);
    assert_eq!(times(&blocks), [range(0, 780_000)]);
    assert_eq!(member(&blocks[0], "b").role, Role::Side);
}

#[test]
fn the_main_line_follows_where_the_time_went_not_the_first_visit() {
    let evidence = [
        point("opened", 0, doc("synthetic/a")),
        interval("worked", range(10_000, 200_000), doc("synthetic/b")),
        point("glanced", 210_000, doc("synthetic/a")),
    ];
    let blocks = partition(&evidence, &[]);
    assert_eq!(blocks.len(), 1);
    assert_eq!(member(&blocks[0], "worked").role, Role::Main);
    assert_eq!(member(&blocks[0], "opened").role, Role::Side);
}

#[test]
fn overlapping_sources_do_not_double_the_weight_of_one_document() {
    let evidence = [
        interval("short-window", range(0, 240_000), doc("synthetic/a")),
        interval("short-other-source", range(0, 300_000), doc("synthetic/a")),
        interval("long", range(0, 480_000), doc("synthetic/b")),
    ];
    let blocks = partition(&evidence, &[]);
    assert_eq!(times(&blocks), [range(0, 480_000)]);
    assert_eq!(member(&blocks[0], "long").role, Role::Main);
    assert_eq!(member(&blocks[0], "short-window").role, Role::Side);
    assert_eq!(member(&blocks[0], "short-other-source").role, Role::Side);
}

#[test]
fn an_early_transition_does_not_create_a_duplicate_leading_block() {
    let evidence = [interval("work", range(0, 7_200_000), doc("synthetic/a"))];
    let blocks = partition(&evidence, &[60_000, 120_000]);
    assert_eq!(times(&blocks), [range(0, 3_600_000), range(3_600_000, 7_200_000)]);
}

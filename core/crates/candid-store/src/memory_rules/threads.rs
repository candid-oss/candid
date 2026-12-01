use super::{has_prefix, invalid, Assertion};
use crate::{Result, Zone};
use chrono::Days;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct BlockRevision {
    pub id: String,
    pub revision: i64,
}

impl BlockRevision {
    pub(super) fn validate(&self) -> Result<()> {
        if !has_prefix(&self.id, "block:") || self.revision <= 0 {
            return Err(invalid("invalid block revision"));
        }
        Ok(())
    }
}

/// The task-relevant fields of I1a's `day_blocks` row. `R` is I1a's reference type.
/// The public top-level refs are capped. Authoritative membership is checked separately.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BlockReading<R> {
    #[serde(flatten)]
    pub block: BlockRevision,
    pub start: i64,
    pub end: i64,
    pub main: Option<Assertion<R>>,
    pub steps: Vec<Assertion<R>>,
    pub outputs: Vec<BlockOutput<R>>,
    pub side: Vec<SideTopic<R>>,
    pub pending: Vec<Assertion<R>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BlockOutput<R> {
    pub kind: String,
    #[serde(flatten)]
    pub claim: Assertion<R>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SideTopic<R> {
    pub topic: String,
    pub count: u64,
    pub refs: Vec<R>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BlockLink<R> {
    pub block: BlockRevision,
    pub refs: Vec<R>,
}

/// An explicit target obtained from trusted evidence, such as a verified task ID. Text in
/// the model's summary, a project name, or a conversation title cannot create this binding.
pub struct VerifiedGoal<R> {
    pub key: String,
    pub confirmed_at: i64,
    pub refs: BTreeSet<R>,
    pub evidence_families: BTreeSet<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThreadCandidate<R> {
    pub goal: String,
    pub confirmed_at: i64,
    pub link: BlockLink<R>,
    pub evidence_families: BTreeSet<String>,
}

impl<R: Clone + Ord> BlockReading<R> {
    /// A draft without a reading or action is not a candidate. Match exact reference revisions
    /// and selectors where both the verified goal and the reading cite the same action.
    pub fn thread_candidate(
        &self,
        goal: &VerifiedGoal<R>,
        mut contains: impl FnMut(&BlockRevision, &R) -> Result<bool>,
    ) -> Result<Option<ThreadCandidate<R>>> {
        self.block.validate()?;
        if self.start >= self.end
            || goal.key.trim().is_empty()
            || goal.refs.is_empty()
            || goal.evidence_families.is_empty()
            || !(self.start..self.end).contains(&goal.confirmed_at)
        {
            return Err(invalid("invalid block interval or verified goal"));
        }
        // Steps and pending are descriptive. Require a verified goal/action binding and a
        // cited output, step, or commitment. A title by itself does not represent progress.
        let progress = self
            .steps
            .iter()
            .chain(self.outputs.iter().map(|o| &o.claim))
            .chain(&self.pending);
        let mut refs = BTreeSet::new();
        for claim in progress {
            claim.validate()?;
            for reference in &claim.refs {
                if !contains(&self.block, reference)? {
                    return Err(invalid("reading cites evidence outside the block revision"));
                }
                if goal.refs.contains(reference) {
                    refs.insert(reference.clone());
                }
            }
        }
        Ok((!refs.is_empty()).then(|| ThreadCandidate {
            goal: goal.key.clone(),
            confirmed_at: goal.confirmed_at,
            evidence_families: goal.evidence_families.clone(),
            link: BlockLink {
                block: self.block.clone(),
                refs: refs.into_iter().collect(),
            },
        }))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadState {
    Active,
    Stalled,
    Closed,
}

/// Read-time inactivity is based on confirmed occurrence and known complete coverage.
pub fn thread_state(
    stored: ThreadState,
    last_active: i64,
    now: i64,
    zone: &Zone,
    observed_since_last_activity: bool,
    has_future_work: bool,
) -> ThreadState {
    if stored == ThreadState::Closed || !observed_since_last_activity || has_future_work {
        return stored;
    }
    let deadline = zone.local(last_active).checked_add_days(Days::new(14));
    if deadline.is_some_and(|date| now >= zone.instant(date)) {
        return ThreadState::Stalled;
    }
    stored
}

/// A trusted qualifying citation from a side topic. Supply one independent evidence family
/// per block and anchor after deduplication in the evidence layer.
pub struct SideOccurrence {
    pub block: BlockRevision,
    pub at: i64,
    pub evidence_family: String,
    pub purposeful: bool,
}

/// Inputs are occurrences of one resolved anchor. The result only nominates a review.
pub fn side_ready(rows: &[SideOccurrence], now: i64, zone: &Zone) -> bool {
    let today = zone.local(now).date();
    let Some(first_day) = today.checked_sub_days(Days::new(6)) else {
        return false;
    };
    let mut blocks = BTreeSet::new();
    let mut families = BTreeSet::new();
    let mut days = BTreeSet::new();
    let mut purposeful = false;
    // A later revision replaces a former reading before the adapter calls this rule.
    let mut sorted: Vec<_> = rows.iter().collect();
    sorted.sort_by_key(|row| (!row.purposeful, row.at, &row.block, &row.evidence_family));
    for row in sorted {
        let day = zone.local(row.at).date();
        if row.at > now
            || day < first_day
            || row.block.validate().is_err()
            || row.evidence_family.trim().is_empty()
            || blocks.contains(&row.block.id)
            || families.contains(&row.evidence_family)
        {
            continue;
        }
        blocks.insert(&row.block.id);
        families.insert(&row.evidence_family);
        days.insert(day);
        purposeful |= row.purposeful;
    }
    purposeful && blocks.len() >= 3 && days.len() >= 2
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ThreadMatch {
    Candidate,
    ReadyToStart,
    Link(String),
    Review,
}

/// Resolve only a unique existing match for the same trusted goal. A second independent
/// block can establish a new thread. Ambiguous existing matches remain review candidates.
pub fn match_thread<R>(
    candidate: &ThreadCandidate<R>,
    existing: impl IntoIterator<Item = (String, String)>,
    prior: impl IntoIterator<Item = ThreadCandidate<R>>,
) -> ThreadMatch {
    let ids: BTreeSet<_> = existing
        .into_iter()
        .filter(|(_, key)| key == &candidate.goal)
        .map(|(id, _)| id)
        .collect();
    if ids.len() > 1 {
        return ThreadMatch::Review;
    }
    if let Some(id) = ids.into_iter().next() {
        return ThreadMatch::Link(id);
    }
    if prior.into_iter().any(|previous| {
        previous.goal == candidate.goal
            && previous.link.block.id != candidate.link.block.id
            && previous
                .evidence_families
                .is_disjoint(&candidate.evidence_families)
    }) {
        return ThreadMatch::ReadyToStart;
    }
    ThreadMatch::Candidate
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    SplitFrom,
    MergedInto,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ThreadRelation {
    pub kind: RelationKind,
    pub thread: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ThreadSummary<R> {
    pub line: Assertion<R>,
    pub paragraph: Vec<Assertion<R>>,
}

/// A current version projected to one caller after the core applies `visible` to its
/// evidence and processing dependencies. Timestamps come from confirmed occurrences.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkThread<R> {
    pub id: String,
    pub title: String,
    pub state: ThreadState,
    pub first_seen: i64,
    pub last_active: i64,
    pub summary: ThreadSummary<R>,
    pub people: Vec<String>,
    pub blocks: Vec<BlockLink<R>>,
    pub pending: Vec<Assertion<R>>,
    pub relations: Vec<ThreadRelation>,
    pub refs: Vec<R>,
}

use super::{has_prefix, invalid, ObjectKey};
use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Audience {
    #[serde(rename = "self")]
    Owner,
    LocalAi,
    External,
}

/// An authorized reader requires the whole object's projection, including non-displayed
/// dependencies. The adapter's resolver applies current source, client, and task policy.
pub fn visible<R>(
    reader: Audience,
    declared: Audience,
    ceiling: Audience,
    relevant: bool,
    refs: &[R],
    mut can_read: impl FnMut(&R) -> Result<bool>,
) -> Result<bool> {
    if !relevant || reader > declared.min(ceiling) || refs.is_empty() {
        return Ok(false);
    }
    for reference in refs {
        if !can_read(reference)? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ClaimKey {
    pub about: String,
    pub predicate: String,
    pub scene: String,
    pub value: String,
}

impl ClaimKey {
    pub(super) fn validate(&self) -> Result<()> {
        if [&self.about, &self.predicate, &self.scene, &self.value]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(invalid("incomplete claim identity"));
        }
        Ok(())
    }

    fn same_subject(&self, other: &Self) -> bool {
        self.about == other.about && self.predicate == other.predicate
    }

    fn same_scene(&self, other: &Self) -> bool {
        self.same_subject(other) && self.scene == other.scene
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservationKind {
    Event,
    State,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Low,
    Medium,
    High,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ObservationCandidate<R> {
    pub id: String,
    #[serde(flatten)]
    pub claim: ClaimKey,
    pub statement: String,
    pub kind: ObservationKind,
    pub entries: Vec<String>,
    pub valid_from: i64,
    pub valid_to: Option<i64>,
    pub confirmed_at: i64,
    pub confidence: Confidence,
    pub refs: Vec<R>,
    pub audience: Audience,
}

impl<R> ObservationCandidate<R> {
    pub(super) fn validate(&self, now: i64) -> Result<()> {
        self.claim.validate()?;
        if !has_prefix(&self.id, "obs:")
            || self.statement.trim().is_empty()
            || self.refs.is_empty()
            || !(self.valid_from..=now).contains(&self.confirmed_at)
            || self.valid_to.is_some_and(|end| end <= self.confirmed_at)
            || (self.kind == ObservationKind::Event
                && (self.confirmed_at != self.valid_from || self.valid_to.is_some()))
        {
            return Err(invalid("invalid observation identity or occurrence"));
        }
        for id in &self.entries {
            ObjectKey::Entry(id.clone()).validate()?;
        }
        Ok(())
    }

    pub fn observe(self, learned_at: i64) -> Result<Observation<R>> {
        self.validate(learned_at)?;
        Ok(Observation {
            value: self,
            learned_at,
            revised_at: learned_at,
            status: ObservationStatus::Active,
            replaced_by: None,
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservationStatus {
    Active,
    Invalidated,
    Denied,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Observation<R> {
    #[serde(flatten)]
    pub value: ObservationCandidate<R>,
    pub learned_at: i64,
    pub revised_at: i64,
    pub status: ObservationStatus,
    pub replaced_by: Option<String>,
}

impl<R: Clone + Ord> Observation<R> {
    /// A confirmation can add provenance or advance the confirmation time of an active
    /// state. It preserves the known validity window and the original audience ceiling.
    pub fn confirm(
        &self,
        evidence: &ObservationCandidate<R>,
        learned_at: i64,
    ) -> Result<Option<Self>> {
        evidence.validate(learned_at)?;
        let previous = &self.value;
        if self.status != ObservationStatus::Active
            || previous.kind != ObservationKind::State
            || evidence.kind != ObservationKind::State
            || previous.claim != evidence.claim
            || evidence.confirmed_at < previous.valid_from
            || previous
                .valid_to
                .is_some_and(|end| evidence.confirmed_at >= end)
            || learned_at < self.revised_at
        {
            return Err(invalid("evidence does not confirm this observation window"));
        }
        let refs: BTreeSet<_> = previous
            .refs
            .iter()
            .chain(&evidence.refs)
            .cloned()
            .collect();
        if refs.len() == previous.refs.len() && evidence.confirmed_at <= previous.confirmed_at {
            return Ok(None);
        }
        let mut result = self.clone();
        result.value.refs = refs.into_iter().collect();
        result.value.confirmed_at = previous.confirmed_at.max(evidence.confirmed_at);
        result.value.audience = previous.audience.min(evidence.audience);
        result.revised_at = learned_at;
        Ok(Some(result))
    }

    /// `explicit` certifies that the date and replacement come from verified evidence or
    /// self-report, as resolved by the core adapter. Disagreement alone cannot end a state.
    pub fn invalidate(&self, replacement: &Self, learned_at: i64, explicit: bool) -> Result<Self> {
        let old = &self.value;
        let new = &replacement.value;
        let boundary = new.valid_from;
        if !explicit
            || self.status != ObservationStatus::Active
            || replacement.status != ObservationStatus::Active
            || old.kind != ObservationKind::State
            || new.kind != ObservationKind::State
            || old.id == new.id
            || !old.claim.same_scene(&new.claim)
            || old.claim.value == new.claim.value
            || boundary <= old.confirmed_at
            || old.valid_to.is_some_and(|end| boundary >= end)
            || boundary > learned_at
            || learned_at < self.revised_at
            || learned_at < replacement.revised_at
        {
            return Err(invalid(
                "replacement does not establish a new state boundary",
            ));
        }
        let mut result = self.clone();
        result.value.valid_to = Some(boundary);
        result.status = ObservationStatus::Invalidated;
        result.replaced_by = Some(new.id.clone());
        result.revised_at = learned_at;
        Ok(result)
    }
}

/// Event identity uses the occurrence and canonical evidence families, so two spans or
/// revisions of the same underlying record cannot create new events.
pub fn same_event<R>(
    first: &ObservationCandidate<R>,
    second: &ObservationCandidate<R>,
    first_families: &BTreeSet<String>,
    second_families: &BTreeSet<String>,
) -> bool {
    first.kind == ObservationKind::Event
        && second.kind == ObservationKind::Event
        && first.claim == second.claim
        && first.valid_from == second.valid_from
        && !first_families.is_disjoint(second_families)
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    Answer,
    Statement,
    Correction,
    Denial,
    Boundary,
    Mute,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SelfNote {
    pub id: String,
    pub created_at: i64,
    pub kind: NoteKind,
    pub target: Option<String>,
    pub content: String,
    pub via: String,
}

impl SelfNote {
    /// Call from an authorized user action. The core, not the request body, assigns ID,
    /// identity/channel and time. Notes deliberately have no model mutation action.
    pub fn new(
        id: String,
        created_at: i64,
        kind: NoteKind,
        target: Option<String>,
        content: String,
        via: String,
    ) -> Result<Self> {
        if !has_prefix(&id, "note:")
            || via.trim().is_empty()
            || content.trim().is_empty()
            || target
                .as_ref()
                .is_some_and(|target| target.trim().is_empty())
            || (matches!(
                kind,
                NoteKind::Correction | NoteKind::Denial | NoteKind::Answer
            ) && target.is_none())
        {
            return Err(invalid("invalid self note or feedback target"));
        }
        Ok(Self {
            id,
            created_at,
            kind,
            target,
            content,
            via,
        })
    }
}

/// Stable target, normalized claim and evidence family come from the user's denied revision.
pub struct Denial {
    pub target: String,
    pub claim: ClaimKey,
    pub families: BTreeSet<String>,
}

impl Denial {
    pub fn blocks(&self, id: &str, claim: &ClaimKey, families: &BTreeSet<String>) -> bool {
        self.target == id
            || self.claim == *claim
            || (self.claim.same_subject(claim) && !self.families.is_disjoint(families))
    }
}

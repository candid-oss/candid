use super::{
    has_prefix, invalid, Assertion, Audience, BlockLink, ObservationCandidate, ThreadState,
};
use crate::{Result, TimelineError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum ObjectKey {
    Thread(String),
    Observation(String),
    Entry(String),
}

impl ObjectKey {
    pub(super) fn validate(&self) -> Result<()> {
        let valid = match self {
            Self::Thread(id) => has_prefix(id, "thread:"),
            Self::Observation(id) => has_prefix(id, "obs:"),
            Self::Entry(id) => {
                !id.is_empty()
                    && id.len() <= 128
                    && id.bytes().all(|b| {
                        b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')
                    })
            }
        };
        if !valid {
            return Err(invalid("invalid memory object identity"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct EntryDraft<R> {
    pub id: String,
    pub question: String,
    pub line: Assertion<R>,
    pub paragraph: Vec<Assertion<R>>,
    pub audience: Audience,
}

impl<R> EntryDraft<R> {
    pub fn refs(&self) -> impl Iterator<Item = &R> {
        self.line
            .refs
            .iter()
            .chain(self.paragraph.iter().flat_map(|sentence| &sentence.refs))
    }

    pub(super) fn validate(&self) -> Result<()> {
        if self.question.trim().is_empty() || self.paragraph.is_empty() {
            return Err(invalid("entry requires a question and a cited paragraph"));
        }
        self.line.validate()?;
        if self.line.statement.chars().count() > 80
            || self
                .paragraph
                .iter()
                .map(|s| s.statement.chars().count())
                .sum::<usize>()
                > 400
        {
            return Err(invalid("entry exceeds the supported text limits"));
        }
        self.paragraph.iter().try_for_each(Assertion::validate)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ThreadDraft<R> {
    pub id: String,
    pub title: String,
    pub state: Option<ThreadState>,
    pub line: Assertion<R>,
    pub paragraph: Vec<Assertion<R>>,
    pub people: Vec<String>,
    pub pending: Vec<Assertion<R>>,
}

impl<R> ThreadDraft<R> {
    pub fn refs(&self) -> impl Iterator<Item = &R> {
        self.line.refs.iter().chain(
            self.paragraph
                .iter()
                .chain(&self.pending)
                .flat_map(|part| &part.refs),
        )
    }

    fn validate(&self) -> Result<()> {
        if self.title.trim().is_empty() || self.paragraph.is_empty() {
            return Err(invalid("thread requires title and summary"));
        }
        self.line.validate()?;
        self.paragraph
            .iter()
            .chain(&self.pending)
            .try_for_each(Assertion::validate)
    }
}

/// Memory-agent mutations only. User feedback uses the separate SelfNote path.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "action", deny_unknown_fields)]
pub enum MemoryProposal<R> {
    Observe {
        observation: ObservationCandidate<R>,
    },
    Invalidate {
        observation: String,
        replaced_by: String,
    },
    ThreadUpsert {
        thread: ThreadDraft<R>,
    },
    ThreadLink {
        thread: String,
        block: BlockLink<R>,
    },
    ThreadMerge {
        from: String,
        into: String,
        refs: Vec<R>,
    },
    ThreadSplit {
        from: String,
        thread: ThreadDraft<R>,
        blocks: Vec<BlockLink<R>>,
    },
    EntryUpsert {
        entry: EntryDraft<R>,
    },
}

impl<R> MemoryProposal<R> {
    fn targets(&self) -> Vec<ObjectKey> {
        use ObjectKey::{Entry, Observation, Thread};
        match self {
            Self::Observe { observation } => vec![Observation(observation.id.clone())],
            Self::Invalidate { observation, .. } => vec![Observation(observation.clone())],
            Self::ThreadUpsert { thread } => vec![Thread(thread.id.clone())],
            Self::ThreadLink { thread, .. } => vec![Thread(thread.clone())],
            Self::ThreadMerge { from, into, .. } => {
                vec![Thread(from.clone()), Thread(into.clone())]
            }
            Self::ThreadSplit { from, thread, .. } => {
                vec![Thread(from.clone()), Thread(thread.id.clone())]
            }
            Self::EntryUpsert { entry } => vec![Entry(entry.id.clone())],
        }
    }

    fn existing_targets(&self) -> Vec<ObjectKey> {
        use ObjectKey::{Observation, Thread};
        match self {
            Self::Invalidate {
                observation,
                replaced_by,
            } => {
                vec![
                    Observation(observation.clone()),
                    Observation(replaced_by.clone()),
                ]
            }
            Self::ThreadLink { thread, .. } => vec![Thread(thread.clone())],
            Self::ThreadMerge { from, into, .. } => {
                vec![Thread(from.clone()), Thread(into.clone())]
            }
            Self::ThreadSplit { from, .. } => vec![Thread(from.clone())],
            _ => vec![],
        }
    }

    fn draft_target(&self) -> Option<ObjectKey> {
        match self {
            Self::Observe { observation } => Some(ObjectKey::Observation(observation.id.clone())),
            Self::ThreadUpsert { thread } | Self::ThreadSplit { thread, .. } => {
                Some(ObjectKey::Thread(thread.id.clone()))
            }
            _ => None,
        }
    }

    fn relation(&self) -> Option<(&str, &str)> {
        match self {
            Self::ThreadMerge { from, into, .. } => Some((from, into)),
            Self::ThreadSplit { from, thread, .. } => Some((&thread.id, from)),
            _ => None,
        }
    }

    fn needs_self_note(&self) -> bool {
        match self {
            Self::EntryUpsert { entry } => entry.id == "C1",
            Self::Observe { observation } => observation.entries.iter().any(|id| id == "C1"),
            _ => false,
        }
    }

    fn refs(&self) -> Vec<&R> {
        match self {
            Self::Observe { observation } => observation.refs.iter().collect(),
            Self::Invalidate { .. } => vec![],
            Self::ThreadUpsert { thread } => thread.refs().collect(),
            Self::ThreadLink { block, .. } => block.refs.iter().collect(),
            Self::ThreadMerge { refs, .. } => refs.iter().collect(),
            Self::ThreadSplit { thread, blocks, .. } => thread
                .refs()
                .chain(blocks.iter().flat_map(|block| &block.refs))
                .collect(),
            Self::EntryUpsert { entry } => entry.refs().collect(),
        }
    }

    fn links(&self) -> &[BlockLink<R>] {
        match self {
            Self::ThreadLink { block, .. } => std::slice::from_ref(block),
            Self::ThreadSplit { blocks, .. } => blocks,
            _ => &[],
        }
    }

    fn validate(&self, now: i64) -> Result<()> {
        match self {
            Self::Observe { observation } => observation.validate(now),
            Self::ThreadUpsert { thread } => thread.validate(),
            Self::ThreadSplit { thread, blocks, .. } if !blocks.is_empty() => thread.validate(),
            Self::ThreadMerge { refs, .. } if refs.is_empty() => {
                Err(invalid("a merge requires evidence"))
            }
            Self::ThreadSplit { .. } => Err(invalid("a split requires linked evidence")),
            Self::Invalidate {
                observation,
                replaced_by,
            } if observation == replaced_by => Err(invalid("an observation cannot replace itself")),
            Self::EntryUpsert { entry } => entry.validate(),
            _ => Ok(()),
        }
    }
}

pub struct FrozenRun<R> {
    pub id: String,
    pub attempt: i64,
    /// The core binds authorization, task, configuration, input and model destination.
    pub authorization: String,
    /// Includes uncited inputs and previously authorized derived or self-note revisions.
    pub inputs: BTreeSet<R>,
    /// The core declares the write set on staging. None represents a reserved new ID.
    pub expected_versions: BTreeMap<ObjectKey, Option<i64>>,
}

pub struct LiveAttempt<'a> {
    pub id: &'a str,
    pub attempt: i64,
    pub authorization: &'a str,
    pub running: bool,
    pub lease_until: i64,
    pub now: i64,
}

pub struct ObjectVersion {
    pub revision: i64,
    pub protected: bool,
}

/// The adapter resolves every permitted revision against the current authorization and
/// destination. Model-supplied kind strings and IDs confer no authority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResolvedRef {
    Evidence,
    SelfNote,
    StagedObservation(String),
    Unavailable,
}

pub trait BatchAuthority<R> {
    fn object(&mut self, key: &ObjectKey) -> Result<Option<ObjectVersion>>;
    /// A staged reference must resolve to the exact issued revision or selector, not just its ID.
    fn reference(&mut self, reference: &R) -> Result<ResolvedRef>;
    fn block_contains(&mut self, link: &BlockLink<R>, reference: &R) -> Result<bool>;
    fn thread_parents(&mut self, id: &str) -> Result<Vec<String>>;
    /// Revalidate domain policy with the preceding accepted proposals as an overlay.
    /// This loads current denial, framework bounds, facts and witness authority.
    fn proposal(
        &mut self,
        proposal: &MemoryProposal<R>,
        preceding: &[MemoryProposal<R>],
    ) -> Result<()>;
}

fn denied(reason: &str) -> TimelineError {
    TimelineError::Denied(reason.into())
}

fn check_relation(
    from: &str,
    to: &str,
    staged: &BTreeMap<String, Vec<String>>,
    mut current: impl FnMut(&str) -> Result<Vec<String>>,
) -> Result<()> {
    let mut pending = vec![to.to_string()];
    let mut seen = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if id == from {
            return Err(invalid("cyclic thread relationship"));
        }
        if seen.insert(id.clone()) {
            pending.extend(current(&id)?);
            pending.extend(staged.get(&id).into_iter().flatten().cloned());
        }
    }
    Ok(())
}

pub struct ValidatedBatch<'a, R> {
    proposals: &'a [MemoryProposal<R>],
    targets: BTreeSet<ObjectKey>,
}

impl<'a, R> ValidatedBatch<'a, R> {
    pub fn proposals(&self) -> &'a [MemoryProposal<R>] {
        self.proposals
    }

    pub fn targets(&self) -> &BTreeSet<ObjectKey> {
        &self.targets
    }
}

/// Recheck the full batch from inside the eventual SQLite publication transaction.
/// On error the caller discards staged edits and keeps the already charged usage.
pub fn validate_batch<'a, R: Ord>(
    run: &FrozenRun<R>,
    live: &LiveAttempt<'_>,
    proposals: &'a [MemoryProposal<R>],
    authority: &mut impl BatchAuthority<R>,
) -> Result<ValidatedBatch<'a, R>> {
    if run.id != live.id
        || run.id.trim().is_empty()
        || run.attempt <= 0
        || run.authorization != live.authorization
        || run.authorization.is_empty()
        || run.attempt != live.attempt
        || !live.running
        || live.lease_until <= live.now
    {
        return Err(denied("stale_memory_attempt"));
    }
    for reference in &run.inputs {
        if !matches!(
            authority.reference(reference)?,
            ResolvedRef::Evidence | ResolvedRef::SelfNote
        ) {
            return Err(denied("memory_input_unavailable"));
        }
    }
    let mut targets = BTreeSet::new();
    let mut initialized = BTreeSet::new();
    let mut relations: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (i, proposal) in proposals.iter().enumerate() {
        proposal.validate(live.now)?;
        for key in proposal.targets() {
            key.validate()?;
            if targets.insert(key.clone()) {
                let expected = run
                    .expected_versions
                    .get(&key)
                    .ok_or_else(|| denied("memory_write_outside_run"))?;
                let current = authority.object(&key)?;
                if current.as_ref().is_some_and(|object| object.protected)
                    || current.map(|object| object.revision) != *expected
                {
                    return Err(denied("memory_target_changed"));
                }
            }
        }
        for key in proposal.existing_targets() {
            key.validate()?;
            if !initialized.contains(&key) && authority.object(&key)?.is_none() {
                return Err(denied("memory_target_missing"));
            }
        }
        if let MemoryProposal::ThreadSplit { thread, .. } = proposal {
            let key = ObjectKey::Thread(thread.id.clone());
            if initialized.contains(&key) || run.expected_versions.get(&key) != Some(&None) {
                return Err(invalid("thread split requires a new destination"));
            }
        }
        for reference in proposal.refs() {
            let resolved = authority.reference(reference)?;
            let allowed = match &resolved {
                ResolvedRef::Evidence | ResolvedRef::SelfNote => run.inputs.contains(reference),
                ResolvedRef::StagedObservation(id) => {
                    initialized.contains(&ObjectKey::Observation(id.clone()))
                }
                ResolvedRef::Unavailable => false,
            };
            if !allowed {
                return Err(denied("memory_reference_outside_run"));
            }
            if proposal.needs_self_note() && resolved != ResolvedRef::SelfNote {
                return Err(denied("memory_self_note_required"));
            }
        }
        for link in proposal.links() {
            link.block.validate()?;
            if link.refs.is_empty() {
                return Err(invalid("block link requires cited evidence"));
            }
            for reference in &link.refs {
                if !authority.block_contains(link, reference)? {
                    return Err(denied("memory_block_reference_changed"));
                }
            }
        }
        if let Some((from, to)) = proposal.relation() {
            check_relation(from, to, &relations, |id| authority.thread_parents(id))?;
            relations.entry(from.into()).or_default().push(to.into());
        }
        authority.proposal(proposal, &proposals[..i])?;
        if let Some(target) = proposal.draft_target() {
            initialized.insert(target);
        }
    }
    Ok(ValidatedBatch { proposals, targets })
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FinishMemoryRun {
    pub run_id: String,
    pub attempt: i64,
    pub change_note: Option<String>,
}

impl FinishMemoryRun {
    /// Store with the committed receipt. Retries must compare this key before revalidating
    /// the now-expired attempt or touching files.
    pub fn request_key(&self) -> Result<String> {
        Ok(crate::sha256_hex(serde_json::to_vec(self)?))
    }

    /// The store derives changed objects from the before/after revisions. A run that only
    /// changed a thread or observation still requires one note.
    pub fn note_for(&self, changed: &BTreeSet<ObjectKey>) -> Result<Option<&str>> {
        match (
            changed.is_empty(),
            self.change_note.as_deref().map(str::trim),
        ) {
            (true, None) => Ok(None),
            (false, Some(text)) if !text.is_empty() => Ok(Some(text)),
            _ => Err(invalid("change note does not match the committed changes")),
        }
    }
}

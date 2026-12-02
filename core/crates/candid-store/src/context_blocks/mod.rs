//! In-memory curation of already admitted evidence. See docs/specs/curation.md#context-block-rules.

mod evidence;
mod ownership;
mod partition;
pub(crate) mod reader;
mod replay;
mod storage;
pub(crate) use evidence::VisibilityMemo;
pub(crate) use storage::public_references;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{Result, TimelineError};

pub use partition::BlockTimeline;
pub use replay::BlockPatch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct TimeRange {
    pub start_ms: i64,
    pub end_ms: i64,
}

impl TimeRange {
    fn intersection(self, other: Self) -> Option<Self> {
        let start_ms = self.start_ms.max(other.start_ms);
        let end_ms = self.end_ms.min(other.end_ms);
        (start_ms < end_ms).then_some(Self { start_ms, end_ms })
    }

    fn duration(self) -> Option<i64> {
        self.end_ms
            .checked_sub(self.start_ms)
            .filter(|&duration| duration > 0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Occurrence {
    Unknown,
    Point { at_ms: i64, uncertainty_ms: u64 },
    Interval { time: TimeRange },
}

impl Occurrence {
    fn time(self) -> Result<Option<TimeRange>> {
        match self {
            Self::Unknown => Ok(None),
            Self::Point { at_ms, .. } => Ok(Some(TimeRange {
                start_ms: at_ms,
                end_ms: at_ms.checked_add(1).ok_or_else(|| invalid("point time"))?,
            })),
            Self::Interval { time } => {
                time.duration().ok_or_else(|| invalid("occurrence range"))?;
                Ok(Some(time))
            }
        }
    }

    fn confirmed_through(self, clipped: TimeRange) -> i64 {
        match self {
            Self::Point { at_ms, .. } => at_ms,
            _ => clipped.end_ms,
        }
    }
}

/// Text offsets use the existing char_range units within the selected field/chunk and revision.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(tag = "unit", rename_all = "snake_case")]
pub enum EvidenceSpan {
    Characters {
        field: String,
        chunk_ord: Option<i64>,
        start: u64,
        end: u64,
    },
    AudioMs {
        start: u64,
        end: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct EvidenceRef {
    pub id: String,
    pub kind: String,
    pub revision: String,
    pub span: Option<EvidenceSpan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    Passive,
    Desktop,
    ParticipatingRecording,
    Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Written,
    Sent,
    Decided,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(tag = "type", content = "key", rename_all = "snake_case")]
pub enum StrongAnchor {
    Task(String),
    Document(String),
    Conversation(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WeakSignal {
    Keywords,
    ParticipantTopic,
    Project,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Topic {
    pub goal: Option<String>,
    pub strong: BTreeSet<StrongAnchor>,
    pub weak: BTreeMap<WeakSignal, BTreeSet<String>>,
}

impl Topic {
    fn known(&self) -> bool {
        self.goal.is_some() || !self.strong.is_empty() || !self.weak.is_empty()
    }

    fn shares_anchor(&self, other: &Self) -> bool {
        !self.strong.is_disjoint(&other.strong)
    }

    fn conflicts(&self, other: &Self) -> bool {
        if let (Some(a), Some(b)) = (&self.goal, &other.goal) {
            return a != b;
        }
        let tasks = |topic: &Self| {
            topic
                .strong
                .iter()
                .any(|anchor| matches!(anchor, StrongAnchor::Task(_)))
        };
        tasks(self)
            && tasks(other)
            && !self.strong.iter().any(|anchor| {
                matches!(anchor, StrongAnchor::Task(_)) && other.strong.contains(anchor)
            })
    }

    fn has_distinct_output_target(&self, other: &Self) -> bool {
        if self.goal.is_some() && self.goal == other.goal {
            return false;
        }
        self.strong.iter().any(|anchor| {
            other
                .strong
                .iter()
                .any(|other_anchor| match (anchor, other_anchor) {
                    (StrongAnchor::Document(a), StrongAnchor::Document(b))
                    | (StrongAnchor::Conversation(a), StrongAnchor::Conversation(b)) => a != b,
                    _ => false,
                })
        })
    }

    fn matches(&self, other: &Self) -> bool {
        !self.conflicts(other)
            && (self.shares_anchor(other)
                || self
                    .weak
                    .iter()
                    .filter(|(kind, keys)| {
                        other
                            .weak
                            .get(kind)
                            .is_some_and(|other_keys| !keys.is_disjoint(other_keys))
                    })
                    .take(2)
                    .count()
                    == 2)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Evidence {
    pub reference: EvidenceRef,
    pub source: String,
    pub occurrence: Occurrence,
    pub activity: Activity,
    pub outcome: Option<Outcome>,
    #[serde(default)]
    pub topic: Topic,
    pub raw_event_ids: BTreeSet<String>,
}

impl Evidence {
    fn checked_time(&self) -> Result<Option<TimeRange>> {
        let time = self.occurrence.time()?;
        if [
            &self.reference.id,
            &self.reference.kind,
            &self.reference.revision,
            &self.source,
        ]
        .iter()
        .any(|value| value.trim().is_empty())
            || self.raw_event_ids.is_empty()
            || self.raw_event_ids.iter().any(|id| id.trim().is_empty())
        {
            return Err(invalid("evidence identity or raw dependency"));
        }
        if self.activity == Activity::Passive && self.outcome.is_some() {
            return Err(invalid("passive outcome"));
        }
        match self.reference.span.as_ref() {
            Some(EvidenceSpan::Characters {
                field,
                chunk_ord,
                start,
                end,
            }) if field.trim().is_empty() || chunk_ord.is_some_and(|n| n < 0) || start >= end => {
                return Err(invalid("character selector"));
            }
            Some(EvidenceSpan::AudioMs { start, end }) => {
                let occurrence_duration = match self.occurrence {
                    Occurrence::Interval { time } => time.duration().map(|ms| ms as u64),
                    _ => None,
                };
                if end.checked_sub(*start).filter(|&ms| ms > 0) != occurrence_duration
                    || occurrence_duration.is_none()
                {
                    return Err(invalid("audio selector duration"));
                }
            }
            _ if self.activity == Activity::ParticipatingRecording => {
                return Err(invalid("participating recording selector"));
            }
            _ => {}
        }
        Ok(time)
    }

    fn outcome_at(&self, at_ms: i64) -> Option<Outcome> {
        self.outcome.filter(|_| match self.occurrence {
            Occurrence::Point {
                at_ms: original, ..
            } => original == at_ms,
            Occurrence::Interval { time } => time.start_ms == at_ms,
            Occurrence::Unknown => false,
        })
    }

    fn member(&self, time: TimeRange, role: Role) -> BlockMember {
        let mut reference = self.reference.clone();
        if let (
            Some(EvidenceSpan::AudioMs { start, end }),
            Occurrence::Interval { time: original },
        ) = (reference.span.as_mut(), self.occurrence)
        {
            let origin = *start;
            *start = origin + (time.start_ms - original.start_ms) as u64;
            *end = origin + (time.end_ms - original.start_ms) as u64;
        }
        BlockMember {
            reference,
            source: self.source.clone(),
            occurrence: self.occurrence,
            activity: self.activity,
            outcome: self.outcome_at(time.start_ms),
            time,
            role,
            raw_event_ids: self.raw_event_ids.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InterruptionKind {
    Away,
    Idle,
    MissingHeartbeat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct Interruption {
    pub time: TimeRange,
    pub kind: InterruptionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Main,
    Side,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct BlockMember {
    pub reference: EvidenceRef,
    pub source: String,
    pub occurrence: Occurrence,
    pub activity: Activity,
    pub outcome: Option<Outcome>,
    pub time: TimeRange,
    pub role: Role,
    pub raw_event_ids: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct BlockDraft {
    pub id: String,
    pub time: TimeRange,
    pub sources: BTreeSet<String>,
    pub primary: Topic,
    pub members: Vec<BlockMember>,
    #[serde(default)]
    pub layout_event_ids: BTreeSet<String>,
}

fn invalid(reason: &str) -> TimelineError {
    TimelineError::InvalidInput(format!("context blocks: {reason}"))
}

pub use storage::{DayBlocksRequest, CUT_JOB_KIND};

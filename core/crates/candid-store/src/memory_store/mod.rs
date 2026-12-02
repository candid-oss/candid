//! Durable memory and ADR-025 publication. Transport and model execution stay in the service.

mod archive;
mod dedup;
mod dispatch;
pub(crate) mod flow;

mod feedback;
mod progress;
mod questions;
mod records;
mod runs;

pub use archive::{archive_epoch, archive_manifest, prepare_archive_snapshot, verify_archive};
pub use dispatch::{MemoryJob, MemoryJobInput};
pub use progress::{MemoryBatchProgress, MemoryPhase, MemorySourceProgress};
pub use questions::{
    ContextQuestion, ContextQuestionBasis, ContextQuestionChoice, ContextQuestionEffect,
    ContextQuestionOption, ContextQuestionOutcome, ContextQuestionView,
};
pub use records::{MemoryRecord, MemoryView};
pub use runs::{MemoryDestination, MemoryLease, MemoryPlan, MemoryReceipt, MemoryWrite};

use crate::{Result, TimelineError};

fn denied(reason: &str) -> TimelineError {
    TimelineError::Denied(reason.into())
}

fn invalid(reason: &str) -> TimelineError {
    TimelineError::InvalidInput(format!("memory: {reason}"))
}

fn decode<T: serde::de::DeserializeOwned>(body: &str) -> Result<T> {
    Ok(serde_json::from_str(body)?)
}

fn encode<T: serde::Serialize>(body: &T) -> Result<String> {
    Ok(serde_json::to_string(body)?)
}

impl From<crate::query::context_tools::ContextAudience> for crate::memory_rules::Audience {
    fn from(reader: crate::query::context_tools::ContextAudience) -> Self {
        use crate::query::context_tools::ContextAudience;
        match reader {
            ContextAudience::Owner => Self::Owner,
            ContextAudience::LocalAi => Self::LocalAi,
            ContextAudience::External => Self::External,
        }
    }
}

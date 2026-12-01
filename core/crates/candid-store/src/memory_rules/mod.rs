//! Schema-independent memory planning. Adapters supply trusted, current block and evidence facts.

mod batch;
mod markdown;
mod observations;
mod threads;

pub use batch::*;
pub use markdown::*;
pub use observations::*;
pub use threads::*;

use crate::{Result, TimelineError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Assertion<R> {
    pub statement: String,
    pub refs: Vec<R>,
}

impl<R> Assertion<R> {
    fn validate(&self) -> Result<()> {
        if self.statement.trim().is_empty() || self.refs.is_empty() {
            return Err(invalid("a statement requires text and evidence"));
        }
        Ok(())
    }
}

/// Reach all derived objects affected by a lost input. Dependents include generation inputs
/// as well as displayed citations. IDs may refer to historical revisions.
pub fn affected_by_loss<K: Clone + Ord>(
    lost: impl IntoIterator<Item = K>,
    mut dependents: impl FnMut(&K) -> Result<Vec<K>>,
) -> Result<BTreeSet<K>> {
    let mut affected = BTreeSet::new();
    let mut pending: VecDeque<K> = lost.into_iter().collect();
    while let Some(key) = pending.pop_front() {
        if affected.insert(key.clone()) {
            pending.extend(dependents(&key)?);
        }
    }
    Ok(affected)
}

fn has_prefix(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix)
        .is_some_and(|suffix| !suffix.trim().is_empty() && !suffix.chars().any(char::is_whitespace))
}

fn invalid(reason: &str) -> TimelineError {
    TimelineError::InvalidInput(format!("memory: {reason}"))
}

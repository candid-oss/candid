use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockPatch {
    pub removed_ids: Vec<String>,
    pub upserted: Vec<BlockDraft>,
}

impl BlockTimeline<'_> {
    /// The previous partition is ordered by time. Supply both the old and new occurrence windows
    /// for moves, and the old window for removals. The snapshot must include all current evidence
    /// in the active periods reached from those windows.
    pub fn recut(&self, previous: &[BlockDraft], changed: &[TimeRange]) -> Result<BlockPatch> {
        let mut old_by_id = BTreeMap::new();
        for block in previous {
            if block.time.duration().is_none()
                || !block.id.starts_with("block:")
                || old_by_id.insert(block.id.as_str(), block).is_some()
            {
                return Err(invalid("previous block identity or time"));
            }
        }
        if previous
            .windows(2)
            .any(|pair| pair[0].time.end_ms > pair[1].time.start_ms)
        {
            return Err(invalid(
                "previous block partition is unordered or overlapping",
            ));
        }

        let old_times: Vec<_> = previous.iter().map(|block| block.time).collect();
        let current_times: Vec<_> = self.islands.iter().map(|island| island.time).collect();
        let (old_selected, current_selected) = affected(&old_times, &current_times, changed)?;
        let replaced: Vec<_> = old_selected.iter().map(|&i| &previous[i]).collect();
        let mut upserted: Vec<_> = current_selected
            .iter()
            .flat_map(|&i| self.cut_island(&self.islands[i]))
            .collect();

        // Prioritize the piece containing the old start on splits. On merges, the earliest
        // compatible old block supplies the surviving ID. Both lists are chronologically ordered.
        let mut inherited = BTreeSet::new();
        let mut used_ids: BTreeSet<_> = old_by_id.keys().map(|&id| id.to_string()).collect();
        for block in &mut upserted {
            let first = replaced.partition_point(|old| old.time.end_ms <= block.time.start_ms);
            let old = replaced[first..]
                .iter()
                .take_while(|old| old.time.start_ms < block.time.end_ms)
                .find(|old| !inherited.contains(&old.id) && compatible(old, block));
            if let Some(old) = old {
                block.id.clone_from(&old.id);
                inherited.insert(old.id.clone());
            } else {
                let seed = block.id.clone();
                let mut suffix = 1;
                while !used_ids.insert(block.id.clone()) {
                    block.id = format!("block:{}", crate::sha256_hex(format!("{seed}/{suffix}")));
                    suffix += 1;
                }
            }
        }
        upserted.retain(|block| old_by_id.get(block.id.as_str()).copied() != Some(block));
        Ok(BlockPatch {
            removed_ids: replaced
                .iter()
                .filter(|old| !inherited.contains(&old.id))
                .map(|old| old.id.clone())
                .collect(),
            upserted,
        })
    }
}

fn compatible(old: &BlockDraft, new: &BlockDraft) -> bool {
    if old.primary.conflicts(&new.primary) {
        return false;
    }
    if old.primary.shares_anchor(&new.primary) {
        return true;
    }
    if !old.primary.strong.is_empty() && !new.primary.strong.is_empty() {
        return false;
    }
    let old_main: BTreeSet<_> = old.members.iter().filter_map(main_key).collect();
    new.members
        .iter()
        .filter_map(main_key)
        .any(|key| old_main.contains(&key))
}

fn main_key(member: &BlockMember) -> Option<(&str, &str)> {
    (member.role == Role::Main).then_some((&member.reference.kind, &member.reference.id))
}

enum Work {
    Old(usize),
    Current(usize),
}

/// Follow both partitions until reaching a boundary no active period can carry context across.
/// Touching an endpoint is considered only for the initial change, not for propagation.
fn affected(
    previous: &[TimeRange],
    current: &[TimeRange],
    changed: &[TimeRange],
) -> Result<(BTreeSet<usize>, BTreeSet<usize>)> {
    let mut old = BTreeSet::new();
    let mut new = BTreeSet::new();
    let mut queue = VecDeque::new();
    for time in changed {
        time.duration().ok_or_else(|| invalid("changed range"))?;
        for i in overlapping(previous, *time, true) {
            if old.insert(i) {
                queue.push_back(Work::Old(i));
            }
        }
        for i in overlapping(current, *time, true) {
            if new.insert(i) {
                queue.push_back(Work::Current(i));
            }
        }
    }
    while let Some(work) = queue.pop_front() {
        match work {
            Work::Old(i) => {
                for j in overlapping(current, previous[i], false) {
                    if new.insert(j) {
                        queue.push_back(Work::Current(j));
                    }
                }
            }
            Work::Current(i) => {
                for j in overlapping(previous, current[i], false) {
                    if old.insert(j) {
                        queue.push_back(Work::Old(j));
                    }
                }
            }
        }
    }
    Ok((old, new))
}

fn overlapping(times: &[TimeRange], time: TimeRange, touching: bool) -> std::ops::Range<usize> {
    let first = times.partition_point(|candidate| {
        candidate.end_ms < time.start_ms || (!touching && candidate.end_ms == time.start_ms)
    });
    let end = times.partition_point(|candidate| {
        candidate.start_ms < time.end_ms || (touching && candidate.start_ms == time.end_ms)
    });
    first..end
}

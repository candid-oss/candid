use super::{decode, records::MemoryRecord, runs::Inputs, Result};
use crate::{
    context_blocks::EvidenceRef,
    db::{int, RowExt},
    memory_rules::{
        same_event, ObjectKey, ObservationCandidate, ObservationKind, ObservationStatus,
    },
    TimelineStore,
};
use std::collections::BTreeMap;

impl TimelineStore {
    pub(super) fn duplicate_memory_event(
        &self,
        event: &ObservationCandidate<EvidenceRef>,
        inputs: &Inputs,
        edits: &BTreeMap<ObjectKey, MemoryRecord>,
    ) -> Result<bool> {
        if event.kind != ObservationKind::Event {
            return Ok(false);
        }
        for row in edits.values() {
            if let MemoryRecord::Observation(row) = row {
                if same_event(event, &row.value, &inputs.events, &inputs.events) {
                    return Ok(true);
                }
            }
        }
        let rows=self.db.query(
            "SELECT r.id,r.revision,r.body FROM memory_revisions r JOIN memory_heads h USING(kind,id,revision)
             WHERE r.kind='observation' AND r.unavailable=0 AND h.denied=0
             AND json_extract(r.body,'$.record.kind')='event' AND json_extract(r.body,'$.record.valid_from')=?",
            &[int(event.valid_from)],|r|(r.text(0),r.int(1),r.text(2)),
        )?;
        for (id, revision, body) in rows {
            if let MemoryRecord::Observation(old) = decode(&body)? {
                let families = self.memory_revision_events("observation", &id, revision)?;
                if old.status == ObservationStatus::Active
                    && same_event(event, &old.value, &inputs.events, &families)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

use super::{
    reader::JOB_KIND,
    storage::{all_events, StoredBlock, DAY_MS},
    *,
};
use crate::{
    db::{int, placeholders, text, RowExt},
    TimelineStore,
};
use serde_json::{json, Value};

impl TimelineStore {
    /// Shared reservation made in the same transaction as the charge record, before calling a model.
    /// Newly revised evidence has a distinct fingerprint, and legacy results from before the registry
    /// continue to own any inputs named in their persisted evidence.
    pub(crate) fn reserve_activity_model_input(&self, request: &Value) -> Result<()> {
        let kind = request["job"]["kind"].as_str().unwrap_or("");
        let (lane, field) = match kind {
            JOB_KIND => ("context", "ownership_evidence"),
            "screen.summarize" => ("legacy", "ownership_evidence"),
            _ => return Ok(()),
        };
        let ids = request[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect::<BTreeSet<_>>();
        if lane == "context" && self.has_legacy_model_input(&ids)? {
            return Err(TimelineError::Denied("legacy_activity_owns_input".into()));
        }
        for event in ids {
            let fingerprint = self.fingerprint_stored(&event)?;
            self.db.execute(
                "INSERT OR IGNORE INTO block_model_owners VALUES(?,?,?)",
                &[text(&event), text(&fingerprint), text(lane)],
            )?;
            let owner = self.db.first(
                "SELECT lane FROM block_model_owners WHERE event_id=? AND fingerprint=?",
                &[text(&event), text(fingerprint)],
                |r| r.text(0),
            )?;
            if owner.as_deref() != Some(lane) {
                return Err(TimelineError::Denied("context_input_owned".into()));
            }
        }
        Ok(())
    }

    pub(crate) fn context_legacy_preflight(&self, ids: &BTreeSet<String>) -> Result<()> {
        let mut candidates = BTreeSet::new();
        for chunk in ids.iter().collect::<Vec<_>>().chunks(250) {
            let args = chunk.iter().map(|id| text(*id)).collect::<Vec<_>>();
            let ph = placeholders(chunk.len());
            candidates.extend(self.db.query(&format!("SELECT DISTINCT b.block_id FROM block_evidence be
              JOIN blocks b ON b.block_id=be.block_id AND b.current_rev=be.rev
              JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev
              WHERE be.event_id IN ({ph}) AND r.invalidated_ms IS NULL
                AND (SELECT COUNT(DISTINCT e.source_id) FROM block_evidence m JOIN events e USING(event_id)
                     WHERE m.block_id=b.block_id AND m.rev=b.current_rev)>1"),
               &args,|r|r.text(0))?);
        }
        if candidates.is_empty() || self.has_legacy_model_input(ids)? {
            return Ok(());
        }
        for id in candidates {
            let Some(block) = self.context_current(&id)? else {
                continue;
            };
            if block.reading.is_some() {
                return Err(TimelineError::Denied("context_input_owned".into()));
            }
            let ctx = self.organization_context()?;
            let deps = all_events(&block.draft);
            if self.context_event_ids(&ctx, &deps, true)? != deps {
                continue;
            }
            if self.block_context_policy_allows(&block.draft.id, block.rev)? {
                return Err(TimelineError::Denied("waiting_context_owner".into()));
            }
        }
        Ok(())
    }

    pub(super) fn has_legacy_model_input(&self, ids: &BTreeSet<String>) -> Result<bool> {
        for chunk in ids.iter().collect::<Vec<_>>().chunks(250) {
            let ph = placeholders(chunk.len());
            let args = chunk.iter().map(|id| text(*id)).collect::<Vec<_>>();
            let old=self.db.scalar(&format!(
                "SELECT EXISTS(SELECT 1 FROM episode_evidence ee JOIN episodes ep USING(episode_id,rev)
                 WHERE ee.event_id IN ({ph}) AND ep.producer='screen-summary/1'
                 UNION SELECT 1 FROM episode_evidence ee JOIN jobs j ON j.input_ref=ee.episode_id
                  JOIN ai_calls a ON a.run_id=j.job_id
                  WHERE ee.event_id IN ({ph}) AND j.kind='screen.summarize'
                    AND NOT EXISTS (SELECT 1 FROM block_model_owners o WHERE o.event_id=ee.event_id AND o.lane='legacy'))",
            ), &[args.clone(),args].concat())?>0;
            if old {
                return Ok(true);
            }
        }
        for event in ids {
            let fingerprint = self.fingerprint_stored(event)?;
            if self.db.scalar("SELECT EXISTS(SELECT 1 FROM block_model_owners WHERE event_id=? AND fingerprint=? AND lane='legacy')",
                &[text(event),text(fingerprint)])?>0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Lift a legacy draft only when all of its episode dependencies are inside the recipient
    /// block. The sentence continues to cite its complete proof, including when it was omitted
    /// from a normal context packet for size.
    pub(super) fn project_legacy_reading(&self, block: &StoredBlock) -> Result<bool> {
        let draft = &block.draft;
        let range = draft.time;
        let all = all_events(draft);
        let rows = self.db.query(
            "SELECT episode_id,rev,summary FROM episodes
             WHERE producer='screen-summary/1' AND status IN ('draft','confirmed')
               AND summary IS NOT NULL AND start_ms>=? AND end_ms<=?
             ORDER BY end_ms-start_ms DESC,episode_id,rev DESC",
            &[int(range.start_ms), int(range.end_ms)],
            |r| (r.text(0), r.int(1), r.text(2)),
        )?;
        for (id, rev, summary) in rows {
            let deps=self.db.query("SELECT event_id FROM episode_evidence WHERE episode_id=? AND rev=? ORDER BY event_id",
                &[text(id),int(rev)],|r|r.text(0))?.into_iter().collect::<BTreeSet<_>>();
            if deps.is_empty() || !deps.is_subset(&all) || !self.has_legacy_model_input(&deps)? {
                continue;
            }
            let cited = draft
                .members
                .iter()
                .filter(|m| m.raw_event_ids.iter().any(|id| deps.contains(id)))
                .collect::<Vec<_>>();
            let reading = json!({"main":{"statement":summary,"refs":cited.iter().map(|m|&m.reference).collect::<Vec<_>>()},
                "steps":[],"links":[],"outputs":[],"side":[],"pending":[],"new":[],
                "uncited":draft.members.len()-cited.len(),"reading_origin":"legacy_activity"});
            self.db.transaction(|| {
                let day = range.start_ms - range.start_ms.rem_euclid(DAY_MS);
                self.append_context_revision(day, draft, Some(&reading), None)?;
                self.record_change("block", &draft.id, "update")
            })?;
            return Ok(true);
        }
        Ok(false)
    }
}

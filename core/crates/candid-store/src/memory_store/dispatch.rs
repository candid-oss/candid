//! Select and account for a bounded Pi job on the existing queue. I1b still owns the publication transaction.
use super::{
    denied, records::object_key, MemoryBatchProgress, MemoryDestination, MemoryLease, MemoryPhase,
    MemoryPlan, MemoryWrite, Result,
};
use crate::{
    context_blocks::EvidenceRef,
    db::{int, opt_int, text, RowExt},
    memory_rules::{match_thread, Audience, BlockRevision, ObjectKey, ThreadMatch},
    sha256_hex, uuid_v4, TimelineStore,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// `keep` items spread evenly over the list (first and last included); the list is in time order.
pub(crate) fn sample_evenly(items: Vec<String>, keep: usize) -> Vec<String> {
    if items.len() <= keep || keep < 2 {
        return items;
    }
    let last = items.len() - 1;
    (0..keep).map(|i| items[i * last / (keep - 1)].clone()).collect()
}

const JOB: &str = "memory.organize";
const CONFIG: &str = "memory-organize/1";

#[derive(Clone)]
pub struct MemoryJob {
    pub id: String,
    pub block: BlockRevision,
    pub end: i64,
    pub requested: bool,
}

pub struct MemoryJobInput {
    pub plan: MemoryPlan,
    pub sources: Vec<String>,
}

impl TimelineStore {
    /// Discovery runs on App/core change events. Completed block revisions have one durable identity.
    pub fn memory_jobs(&self) -> Result<Vec<MemoryJob>> {
        let now = self.clock.now_ms();
        let ready = self.db.query(
            "SELECT b.block_id,b.current_rev,b.end_ms,j.job_id,COALESCE(j.manual,0) FROM blocks b
             JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev
             LEFT JOIN jobs j ON j.kind=? AND j.config_version=? AND j.input_ref=b.block_id||'@'||r.rev
             WHERE r.invalidated=0 AND r.reading_json IS NOT NULL AND b.end_ms<=?
               AND (j.job_id IS NULL OR j.state='queued' OR (j.state='running' AND j.lease_until_ms<=?))
             ORDER BY COALESCE(j.manual,0) DESC,(j.error_code IS NULL) DESC,(b.end_ms>=?) DESC,b.end_ms DESC,b.block_id LIMIT 96",
            &[text(JOB), text(CONFIG), int(now), int(now), int(crate::memory_coldstart::recent_window(&self.clock).start)],
            |r| (r.text(0), r.int(1), r.int(2), r.opt_text(3), r.int(4) == 1),
        )?;
        let mut jobs = Vec::new();
        for (id, revision, end, previous, requested) in ready {
            let job = if let Some(job) = previous {
                self.db.execute(
                    "UPDATE jobs SET state=CASE WHEN output_ref IS NULL THEN 'queued' ELSE 'failed' END,
                     error_code=CASE WHEN output_ref IS NULL THEN NULL ELSE 'interrupted_memory_attempt' END,lease_until_ms=NULL
                     WHERE job_id=? AND state='running' AND lease_until_ms<=?",
                    &[text(&job), int(now)],
                )?;
                if self.db.scalar(
                    "SELECT COUNT(*) FROM jobs WHERE job_id=? AND state='queued'",
                    &[text(&job)],
                )? != 1
                {
                    continue;
                }
                job
            } else {
                let job = uuid_v4();
                let claimed = self.fresh_start_claims(JOB)?;
                self.db.execute(
                    "INSERT INTO jobs(job_id,kind,input_ref,config_version,state,feature,created_ms,updated_ms,manual)
                     VALUES(?,?,?,?,'queued','memory-organize',?,?,?)",
                    &[text(&job), text(JOB), text(format!("{id}@{revision}")), text(CONFIG), int(now), int(now), int(i64::from(claimed))],
                )?;
                if claimed {
                    jobs.push(MemoryJob { id: job, block: BlockRevision { id, revision }, end, requested: true });
                    continue;
                }
                job
            };
            jobs.push(MemoryJob {
                id: job,
                block: BlockRevision { id, revision },
                end,
                requested,
            });
        }
        Ok(jobs)
    }

    pub fn memory_job_input(
        &self,
        client: &str,
        job: &MemoryJob,
        destination: MemoryDestination,
        runtime_config: String,
    ) -> Result<MemoryJobInput> {
        let (_, _, refs) = self
            .memory_block_input(&job.block.id, job.block.revision, client)?
            .ok_or_else(|| denied("memory_block_reference_changed"))?;
        let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for event in refs {
            let (source, sensitive) = self
                .db
                .first(
                    "SELECT source_id,sensitivity FROM events WHERE event_id=?",
                    &[text(&event)],
                    |r| (r.text(0), r.text(1)),
                )?
                .ok_or_else(|| denied("memory_input_unavailable"))?;
            if sensitive != "normal" {
                return Err(denied("memory_input_requires_owner"));
            }
            grouped.entry(source).or_default().push(event);
        }
        if grouped.is_empty() {
            return Err(denied("memory_input_limit"));
        }
        // Progress names at most 256 events per source: a larger block is sampled evenly over time.
        for events in grouped.values_mut() {
            *events = sample_evenly(std::mem::take(events), 256);
        }

        let reader = if destination == MemoryDestination::OnDevice {
            Audience::LocalAi
        } else {
            Audience::External
        };
        let mut writes = Vec::new();
        let mut inputs = Vec::new();
        let mut sources: BTreeSet<String> = grouped.keys().cloned().collect();
        for code in ["A1", "A2", "A3", "A4"] {
            let key = ObjectKey::Entry(code.into());
            if let Some(revision) =
                self.memory_dispatch_target(&key, client, reader, &mut inputs, &mut sources)?
            {
                writes.push(MemoryWrite {
                    object: key,
                    revision,
                });
            }
        }
        let key = sha256_hex(format!("{}@{}", job.block.id, job.block.revision));
        for i in 0..4 {
            writes.push(MemoryWrite {
                object: ObjectKey::Observation(format!("obs:{}-{i}", &key[..24])),
                revision: None,
            });
        }
        if let Some(candidate) = self.memory_thread_candidate(client, &job.block)? {
            let id = format!("thread:{}", &sha256_hex(&candidate.goal)[..24]);
            let thread = ObjectKey::Thread(id.clone());
            if let Some(revision) =
                self.memory_dispatch_target(&thread, client, reader, &mut inputs, &mut sources)?
            {
                let matching = if revision.is_some() {
                    ThreadMatch::Link(id)
                } else {
                    let prior = self.db.query(
                        "SELECT b.block_id,b.current_rev FROM blocks b JOIN block_revisions r
                         ON r.block_id=b.block_id AND r.rev=b.current_rev AND r.invalidated=0
                         WHERE b.block_id<>? AND b.end_ms<=? AND b.end_ms>=? AND r.reading_json IS NOT NULL
                         ORDER BY b.end_ms DESC LIMIT 20",
                        &[text(&job.block.id),int(job.end),int(job.end-14*86_400_000)],
                        |r| BlockRevision{id:r.text(0),revision:r.int(1)},
                    )?.into_iter().filter_map(|b| self.memory_thread_candidate(client,&b).ok().flatten());
                    match_thread::<EvidenceRef>(&candidate, [], prior)
                };
                if matches!(matching, ThreadMatch::ReadyToStart | ThreadMatch::Link(_)) {
                    writes.push(MemoryWrite {
                        object: thread,
                        revision,
                    });
                }
            }
        }
        let phase = if job.end >= crate::memory_coldstart::recent_window(&self.clock).start {
            MemoryPhase::Recent
        } else {
            MemoryPhase::Older
        };
        let sources = sources.into_iter().collect();
        let progress = grouped
            .into_iter()
            .map(|(source, events)| MemoryBatchProgress {
                source,
                phase,
                cursor: job.end.max(0),
                input_keys: events,
                total: None,
                settled: false,
            })
            .collect();
        Ok(MemoryJobInput {
            sources,
            plan: MemoryPlan {
                runtime_config,
                destination,
                blocks: vec![job.block.clone()],
                inputs,
                writes,
                progress: None,
                other_progress: progress,
                dispatch_job: Some(job.id.clone()),
                dispatch_more: Vec::new(),
            },
        })
    }

    /// Some(None) reserves a new object. Existing context must freeze every dependent
    /// source again even when those sources did not contribute to the new block.
    fn memory_dispatch_target(
        &self,
        key: &ObjectKey,
        client: &str,
        reader: Audience,
        inputs: &mut Vec<EvidenceRef>,
        sources: &mut BTreeSet<String>,
    ) -> Result<Option<Option<i64>>> {
        let (kind, id) = object_key(key);
        let head = self.db.first(
            "SELECT h.revision,h.pinned OR h.denied,r.unavailable FROM memory_heads h
             JOIN memory_revisions r ON r.kind=h.kind AND r.id=h.id AND r.revision=h.revision WHERE h.kind=? AND h.id=?",
            &[text(kind), text(id)],
            |r| (r.int(0), r.int(1) != 0, r.int(2) != 0),
        )?;
        let Some((rev, protected, lost)) = head else {
            return Ok(Some(None));
        };
        // A head whose evidence was lost (its blocks were recut) can be replaced; it is not shown as context.
        if lost && !protected {
            return Ok(Some(Some(rev)));
        }
        if protected || self.memory_read(key, client, reader)?.is_none() {
            return Ok(None);
        }
        let mut required = BTreeSet::new();
        let approvals = self.automation_config()?;
        for event in self.memory_revision_events(kind, id, rev)? {
            let Some((source, sensitivity)) = self.db.first(
                "SELECT source_id,sensitivity FROM events WHERE event_id=?",
                &[text(event)],
                |r| (r.text(0), r.text(1)),
            )?
            else {
                return Ok(None);
            };
            if sensitivity != "normal"
                || (reader == Audience::External && !approvals.remote_sources.contains(&source))
            {
                return Ok(None);
            }
            required.insert(source);
        }
        sources.extend(required);
        inputs.push(EvidenceRef {
            id: id.into(),
            kind: kind.into(),
            revision: rev.to_string(),
            span: None,
        });
        Ok(Some(Some(rev)))
    }

    /// Fold another queued job into a run: its block, its progress and its sources.
    pub fn merge_memory_job(&self, into: &mut MemoryJobInput, job: &MemoryJob, extra: MemoryJobInput) -> bool {
        let plan = &mut into.plan;
        if plan.blocks.len() >= 96 {
            return false;
        }
        plan.blocks.extend(extra.plan.blocks);
        for p in extra.plan.other_progress {
            if let Some(q) = plan.other_progress.iter_mut().find(|q| q.source == p.source && q.phase == p.phase) {
                let mut keys = std::mem::take(&mut q.input_keys);
                keys.extend(p.input_keys);
                keys.sort();
                keys.dedup();
                q.input_keys = sample_evenly(keys, 256);
                q.cursor = q.cursor.max(p.cursor);
            } else {
                plan.other_progress.push(p);
            }
        }
        plan.dispatch_more.push(job.id.clone());
        into.sources.extend(extra.sources);
        into.sources.sort();
        into.sources.dedup();
        true
    }

    pub fn begin_memory_job(&self, job: &MemoryJob, lease: &MemoryLease) -> Result<()> {
        self.db.execute(
            "UPDATE jobs SET state='running',attempts=attempts+1,output_ref=?,lease_until_ms=?,error_code=NULL,
             power_state=?,updated_ms=? WHERE job_id=? AND kind=? AND state='queued'",
            &[text(&lease.run_id), int(lease.lease_until), text(self.power_state_now()?), int(self.clock.now_ms()), text(&job.id), text(JOB)],
        )?;
        if self.db.changes() != 1 {
            return Err(denied("memory_job_unavailable"));
        }
        Ok(())
    }

    pub(super) fn complete_memory_job(&self, job: &str, lease: &MemoryLease) -> Result<()> {
        self.db.execute(
            "UPDATE jobs SET state='done',lease_until_ms=NULL,error_code=NULL,updated_ms=? WHERE job_id=? AND kind=? AND output_ref=? AND state='running'",
            &[int(self.clock.now_ms()),text(job),text(JOB),text(&lease.run_id)],
        )?;
        if self.db.changes() != 1 {
            return Err(denied("memory_job_unavailable"));
        }
        Ok(())
    }

    pub fn end_memory_job(
        &self,
        job: &str,
        lease: &MemoryLease,
        reason: &str,
        delayed: bool,
    ) -> Result<()> {
        self.db.execute(
            "UPDATE jobs SET state=?,lease_until_ms=NULL,error_code=?,updated_ms=? WHERE job_id=? AND kind=? AND output_ref=? AND state='running'",
            &[text(if delayed { "queued" } else { "failed" }), text(reason), int(self.clock.now_ms()), text(job), text(JOB), text(&lease.run_id)],
        )
    }

    pub fn account_memory_job(
        &self,
        job: &str,
        app_cpu: Option<i64>,
        wall: Option<i64>,
    ) -> Result<()> {
        if let Some(cpu) = app_cpu {
            self.wf_put(&format!("memory.process/1:{job}"), &Value::from(cpu))?;
        }
        let core_cpu = self.memory_job_usage(job)?["core_cpu_ms"].as_i64();
        let process_cpu = self.wf_get(&format!("memory.process/1:{job}"))?.as_i64();
        let cpu = process_cpu
            .map(|app| app.saturating_add(core_cpu.unwrap_or(0)))
            .or(core_cpu);
        self.db.execute(
            "UPDATE jobs SET cpu_ms=COALESCE(?,cpu_ms),wall_ms=COALESCE(?,wall_ms) WHERE job_id=? AND kind=?",
            &[opt_int(cpu), opt_int(wall), text(job), text(JOB)],
        )
    }

    pub fn memory_job_usage(&self, job: &str) -> Result<Value> {
        self.wf_get(&format!("memory.usage/1:{job}"))
    }

    pub fn save_memory_job_usage(&self, job: &str, usage: &Value) -> Result<()> {
        self.wf_put(&format!("memory.usage/1:{job}"), usage)?;
        self.account_memory_job(job, None, None)
    }

    pub fn memory_job_waiting(
        &self,
        client: &str,
        job: &MemoryJob,
        input: &MemoryJobInput,
        why: &str,
    ) -> Result<()> {
        self.workflow_wait(&job.id, why)?;
        for progress in &input.plan.other_progress {
            let needs_user = matches!(
                why,
                "waiting_authorization"
                    | "waiting_destination"
                    | "waiting_model"
                    | "memory_remote_source_unavailable"
            );
            self.memory_waiting(
                client,
                &progress.source,
                progress.phase,
                progress.total,
                Some(why),
                needs_user,
            )?;
        }
        Ok(())
    }
}

impl TimelineStore {
    /// Settle a phase only when its current block inputs are accounted for. Revisions and
    /// out-of-order publication cannot give a later block credit for an earlier one.
    pub(super) fn refresh_memory_job_watermark(
        &self,
        progress: &MemoryBatchProgress,
    ) -> Result<()> {
        use crate::memory_coldstart::recent_window;
        let recent = recent_window(&self.clock);
        let now = self.clock.now_ms();
        let phase = match progress.phase {
            MemoryPhase::Recent => "recent",
            MemoryPhase::Older => "older",
        };
        let (start, end) = match progress.phase {
            MemoryPhase::Recent => (recent.start, now),
            MemoryPhase::Older => (i64::MIN, recent.start - 1),
        };
        let params = [text(&progress.source), int(start), int(end)];
        let total = self.db.scalar(
            "SELECT COUNT(DISTINCT e.event_id) FROM blocks b
             JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev AND r.invalidated=0
             JOIN block_evidence be ON be.block_id=b.block_id AND be.rev=r.rev
             JOIN events e ON e.event_id=be.event_id WHERE e.source_id=? AND e.sensitivity='normal' AND b.end_ms BETWEEN ? AND ?",
            &params,
        )?;
        let pending = self.db.scalar(
            "SELECT EXISTS(SELECT 1 FROM blocks b
             JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev AND r.invalidated=0
             JOIN block_evidence be ON be.block_id=b.block_id AND be.rev=r.rev
             JOIN events e ON e.event_id=be.event_id WHERE e.source_id=? AND e.sensitivity='normal' AND b.end_ms BETWEEN ? AND ?
               AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.kind='memory.organize'
                 AND j.input_ref=b.block_id||'@'||r.rev AND j.state='done'))",
            &params,
        )? != 0;
        // Dirty day buckets are UTC; a conservative overlap keeps a phase open during recutting.
        let dirty = self.db.scalar(
            "SELECT EXISTS(SELECT 1 FROM block_dirty WHERE day_ms<=? AND day_ms+86400000>=?)",
            &[int(end), int(start)],
        )? != 0;
        self.db.execute(
            "UPDATE memory_progress SET total=?, settled=?,reason=NULL,needs_user_action=0 WHERE source=? AND phase=?",
            &[int(total), int(i64::from(!pending && !dirty)), text(&progress.source), text(phase)],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::sample_evenly;

    #[test]
    fn a_large_block_is_sampled_evenly_in_time_order_and_a_small_one_is_kept() {
        let items: Vec<String> = (0..1000).map(|i| format!("e{i:04}")).collect();
        let kept = sample_evenly(items.clone(), 256);
        assert_eq!(kept.len(), 256);
        assert_eq!((kept[0].as_str(), kept[255].as_str()), ("e0000", "e0999"));
        assert!(kept.windows(2).all(|w| w[0] < w[1]), "time order and no repeats");
        assert_eq!(sample_evenly(items[..10].to_vec(), 256), items[..10].to_vec());
    }
}

use super::{decode, denied, encode, invalid, records::*, MemoryBatchProgress, Result};
use crate::{
    context_blocks::{EvidenceRef, Occurrence, Role, StrongAnchor},
    db::{int, text, RowExt},
    memory_publication::publish,
    memory_rules::*,
    sha256_hex, uuid_v4, TimelineStore,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

type Proposal = MemoryProposal<EvidenceRef>;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MemoryDestination {
    OnDevice,
    Remote { provider: String },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MemoryWrite {
    pub object: ObjectKey,
    pub revision: Option<i64>,
}

/// Issued by core runtime code after verifying the model's actual destination. Never accepted
/// from a tool call. The runtime's configuration identifies the skill, recipe and model revision.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MemoryPlan {
    pub runtime_config: String,
    pub destination: MemoryDestination,
    pub blocks: Vec<BlockRevision>,
    pub inputs: Vec<EvidenceRef>,
    pub writes: Vec<MemoryWrite>,
    pub progress: Option<MemoryBatchProgress>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_progress: Vec<MemoryBatchProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_job: Option<String>,
    /// Further queued jobs of the same run: one run reads a batch of blocks together.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dispatch_more: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MemoryLease {
    pub run_id: String,
    pub attempt: i64,
    pub lease_until: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MemoryReceipt {
    pub run_id: String,
    pub attempt: i64,
    pub change_id: Option<String>,
    pub changed: BTreeSet<ObjectKey>,
}

struct Run {
    lease: MemoryLease,
    state: String,
    auth: String,
    plan: MemoryPlan,
    staged: Vec<Proposal>,
    finish_key: Option<String>,
    receipt: Option<MemoryReceipt>,
}

pub(super) struct Inputs {
    pub refs: BTreeMap<EvidenceRef, ResolvedRef>,
    pub members: BTreeMap<BlockRevision, BTreeSet<EvidenceRef>>,
    pub events: BTreeSet<String>,
    pub times: BTreeMap<EvidenceRef, i64>,
}

impl TimelineStore {
    fn memory_authorization(&self, client: &str) -> Result<String> {
        let (ctx, false) = self
            .load_client(client)?
            .ok_or_else(|| denied("memory_client_unavailable"))?
        else {
            return Err(denied("memory_client_unavailable"));
        };
        if !ctx.scope.text
            || !ctx.scope.derived
            || !ctx.scope.writes.iter().any(|write| write == "memory")
        {
            return Err(denied("memory_write_denied"));
        }
        Ok(sha256_hex(encode(&(
            client,
            ctx.scope,
            ctx.allowed_sources,
            self.model_config()?,
            self.automation_config()?,
        ))?))
    }

    fn memory_load_run(&self, client: &str, id: &str) -> Result<Run> {
        let (attempt, lease_until, state, auth, plan, staged, finish_key, receipt) = self
            .db
            .first(
                "SELECT attempt,lease_until,state,authorization,plan,staged,finish_key,receipt
             FROM memory_runs WHERE run_id=? AND client_id=?",
                &[text(id), text(client)],
                |r| {
                    (
                        r.int(0),
                        r.int(1),
                        r.text(2),
                        r.text(3),
                        r.text(4),
                        r.text(5),
                        r.opt_text(6),
                        r.opt_text(7),
                    )
                },
            )?
            .ok_or_else(|| denied("memory_run_unavailable"))?;
        Ok(Run {
            lease: MemoryLease {
                run_id: id.into(),
                attempt,
                lease_until,
            },
            state,
            auth,
            plan: decode(&plan)?,
            staged: decode(&staged)?,
            finish_key,
            receipt: receipt.as_deref().map(decode).transpose()?,
        })
    }

    /// Freeze exact block revisions and evidence before sending any inputs to the runtime.
    pub fn start_memory_run(
        &self,
        client: &str,
        plan: &MemoryPlan,
        lease_ms: i64,
    ) -> Result<MemoryLease> {
        if plan.runtime_config.trim().is_empty()
            || plan.blocks.len() > 128
            || plan.inputs.len() > 256
            || plan.writes.len() > 128
            || !(1..=120_000).contains(&lease_ms)
        {
            return Err(invalid("invalid memory input or lease"));
        }
        let mut frozen_plan = plan.clone();
        frozen_plan.blocks.sort();
        frozen_plan.blocks.dedup();
        frozen_plan.inputs.sort();
        frozen_plan.inputs.dedup();
        frozen_plan.writes.sort_by(|a, b| a.object.cmp(&b.object));
        if frozen_plan
            .writes
            .windows(2)
            .any(|pair| pair[0].object == pair[1].object)
        {
            return Err(invalid("duplicate memory write target"));
        }
        frozen_plan.other_progress.sort_by(|a, b| (&a.source, a.phase).cmp(&(&b.source, b.phase)));
        for progress in frozen_plan.progress.iter_mut().chain(&mut frozen_plan.other_progress) {
            progress.input_keys.sort();
            progress.input_keys.dedup();
        }
        let plan = &frozen_plan;
        self.db.transaction(|| {
            let auth = self.memory_authorization(client)?;
            let now = self.clock.now_ms();
            let key = sha256_hex(encode(&(client, &auth, plan))?);
            let previous = self.db.first(
                "SELECT run_id,attempt,lease_until,state FROM memory_runs WHERE input_key=?",
                &[text(&key)], |r| (r.text(0),r.int(1),r.int(2),r.text(3)),
            )?;
            if previous.as_ref().is_some_and(|(_, _, _, s)| s=="done") {
                return Err(denied("memory_input_already_processed"));
            }
            if previous.as_ref().is_some_and(|(_, _, until, s)| s=="running" && *until>now) {
                return Err(denied("memory_input_in_flight"));
            }
            let inputs = self.memory_inputs(client, plan)?;
            let (run_id, attempt) = previous.map(|(id, attempt, ..)| (id, attempt+1))
                .unwrap_or_else(|| (format!("run:{}", uuid_v4()), 1));
            let lease_until = now.saturating_add(lease_ms);
            self.db.execute(
                "INSERT INTO memory_runs(run_id,client_id,input_key,attempt,lease_until,state,authorization,plan)
                 VALUES(?,?,?,?,?,'running',?,?)
                 ON CONFLICT(run_id) DO UPDATE SET attempt=excluded.attempt,lease_until=excluded.lease_until,
                 state='running',staged='[]'",
                &[text(&run_id),text(client),text(key),int(attempt),int(lease_until),text(auth),text(encode(plan)?)],
            )?;
            self.db.execute("DELETE FROM memory_run_inputs WHERE run_id=?",&[text(&run_id)])?;
            for event in inputs.events {
                self.db.execute("INSERT INTO memory_run_inputs VALUES(?,?)",&[text(&run_id),text(event)])?;
            }
            Ok(MemoryLease { run_id, attempt, lease_until })
        })
    }

    pub fn validate_memory_lease(&self, client: &str, lease: &MemoryLease) -> Result<()> {
        let run = self.memory_load_run(client, &lease.run_id)?;
        self.memory_validate(client, &run, lease.attempt, &run.staged)?;
        Ok(())
    }

    /// Read the authorized, frozen block input with the same revision used at publication.
    pub fn memory_run_blocks(
        &self,
        client: &str,
        lease: &MemoryLease,
    ) -> Result<Vec<BlockReading<EvidenceRef>>> {
        let run = self.memory_load_run(client, &lease.run_id)?;
        self.memory_validate(client, &run, lease.attempt, &run.staged)?;
        run.plan
            .blocks
            .iter()
            .map(|block| {
                let (value, _, _) = self
                    .memory_block_input(&block.id, block.revision, client)?
                    .ok_or_else(|| denied("memory_block_reference_changed"))?;
                Ok(serde_json::from_value(value)?)
            })
            .collect()
    }

    /// Exact internal selectors for the attempt. The public day projection uses
    /// compatibility revision fields and does not grant these references.
    pub fn memory_run_references(
        &self,
        client: &str,
        lease: &MemoryLease,
    ) -> Result<Vec<EvidenceRef>> {
        let run = self.memory_load_run(client, &lease.run_id)?;
        let inputs = self.memory_validate(client, &run, lease.attempt, &run.staged)?;
        Ok(inputs.refs.into_keys().collect())
    }

    /// Build grounded goal candidates from I1a's exact members. A task key is
    /// accepted only when it is the block's unique explicit task anchor.
    pub fn memory_thread_candidates(
        &self,
        client: &str,
        lease: &MemoryLease,
    ) -> Result<Vec<ThreadCandidate<EvidenceRef>>> {
        let run = self.memory_load_run(client, &lease.run_id)?;
        self.memory_validate(client, &run, lease.attempt, &run.staged)?;
        let mut out = Vec::new();
        for block in &run.plan.blocks {
            if let Some(candidate) = self.memory_thread_candidate(client, block)? {
                out.push(candidate);
            }
        }
        Ok(out)
    }

    pub(super) fn memory_thread_candidate(&self, client: &str, block: &BlockRevision) -> Result<Option<ThreadCandidate<EvidenceRef>>> {
        let (view, draft, _) = self.memory_block_input(&block.id, block.revision, client)?
            .ok_or_else(|| denied("memory_block_reference_changed"))?;
        let tasks = draft.primary.strong.iter().filter_map(|anchor| match anchor {
            StrongAnchor::Task(task) => Some(task),
            _ => None,
        }).collect::<Vec<_>>();
        let [task] = tasks.as_slice() else { return Ok(None); };
        let actions = draft.members.iter().filter(|member| member.role == Role::Main && member.outcome.is_some()).collect::<Vec<_>>();
        let Some(at) = actions.iter().map(|member| member.time.start_ms).max() else { return Ok(None); };
        let goal = VerifiedGoal {
            key: task.to_string(), confirmed_at: at,
            refs: actions.iter().map(|member| member.reference.clone()).collect(),
            evidence_families: actions.iter().flat_map(|member| member.raw_event_ids.iter().cloned()).collect(),
        };
        let view: BlockReading<EvidenceRef> = serde_json::from_value(view)?;
        view.thread_candidate(&goal, |_, reference| {
            Ok(draft.members.iter().any(|member| &member.reference == reference))
        })
    }

    /// Return the private staged writes only to the same authorized attempt.
    pub fn memory_staged(&self, client: &str, lease: &MemoryLease) -> Result<Vec<Proposal>> {
        let run = self.memory_load_run(client, &lease.run_id)?;
        self.memory_validate(client, &run, lease.attempt, &run.staged)?;
        Ok(run.staged)
    }

    pub fn stage_memory(
        &self,
        client: &str,
        lease: &MemoryLease,
        proposal: Proposal,
    ) -> Result<()> {
        self.db.transaction(|| {
            let mut run = self.memory_load_run(client, &lease.run_id)?;
            run.staged.push(proposal);
            let staged = encode(&run.staged)?;
            if run.staged.len() > 32 || staged.len() > 250_000 {
                return Err(denied("memory_batch_budget_exceeded"));
            }
            self.memory_validate(client, &run, lease.attempt, &run.staged)?;
            self.db.execute(
                "UPDATE memory_runs SET staged=? WHERE run_id=?",
                &[text(staged), text(&lease.run_id)],
            )
        })
    }

    pub fn cancel_memory_run(&self, client: &str, lease: &MemoryLease) -> Result<()> {
        self.db.execute(
            "UPDATE memory_runs SET state='cancelled',staged='[]' WHERE client_id=? AND run_id=? AND attempt=? AND state='running'",
            &[text(client),text(&lease.run_id),int(lease.attempt)],
        )
    }

    pub fn finish_memory_run(
        &self,
        client: &str,
        request: &FinishMemoryRun,
    ) -> Result<MemoryReceipt> {
        let finished = publish(&self.root, &self.db.conn, |_, files| {
            let run = self.memory_load_run(client, &request.run_id)?;
            let key = request.request_key()?;
            if let Some(receipt) = run.receipt {
                self.memory_authorization(client)?;
                let events = self
                    .db
                    .query(
                        "SELECT event_id FROM memory_run_inputs WHERE run_id=?",
                        &[text(&request.run_id)],
                        |r| r.text(0),
                    )?
                    .into_iter()
                    .collect();
                if !self.memory_events_visible(client, &events)? {
                    return Err(denied("memory_input_unavailable"));
                }
                return if run.finish_key.as_deref() == Some(&key) {
                    Ok(receipt)
                } else {
                    Err(denied("memory_completion_conflict"))
                };
            }
            let inputs = self.memory_validate(client, &run, request.attempt, &run.staged)?;
            let changed = self.apply_memory(&run.staged, &run.plan.blocks, &inputs, files)?;
            let note = request.note_for(&changed.keys().cloned().collect())?;
            let change_id = note
                .map(|statement| {
                    self.save_memory_change(
                        request,
                        statement,
                        &changed,
                        &run.plan.blocks,
                        &inputs,
                        files,
                    )
                })
                .transpose()?;
            for progress in run.plan.progress.iter().chain(&run.plan.other_progress) {
                self.commit_memory_progress(client, progress, &inputs.events)?;
            }
            if let Some(job) = &run.plan.dispatch_job {
                self.complete_memory_job(job, &run.lease)?;
                for job in &run.plan.dispatch_more {
                    self.complete_memory_job(job, &run.lease)?;
                }
                for progress in &run.plan.other_progress {
                    self.refresh_memory_job_watermark(progress)?;
                }
            }
            let receipt = MemoryReceipt {
                run_id: request.run_id.clone(),
                attempt: request.attempt,
                change_id,
                changed: changed.into_keys().collect(),
            };
            self.db.execute(
                "UPDATE memory_runs SET state='done',staged='[]',finish_key=?,receipt=? WHERE run_id=?",
                &[text(key),text(encode(&receipt)?),text(&request.run_id)],
            )?;
            Ok(receipt)
        });
        if finished.is_ok() {
            self.refresh_memory_files()?;
        } else if matches!(&finished, Err(crate::TimelineError::Denied(reason))
          if matches!(reason.as_str(), "stale_memory_attempt" | "memory_input_unavailable" | "memory_block_reference_changed" | "memory_target_changed" | "memory_client_unavailable"))
        {
            self.cancel_memory_run(
                client,
                &MemoryLease {
                    run_id: request.run_id.clone(),
                    attempt: request.attempt,
                    lease_until: 0,
                },
            )?;
        }
        finished
    }

    fn memory_validate(
        &self,
        client: &str,
        run: &Run,
        attempt: i64,
        proposals: &[Proposal],
    ) -> Result<Inputs> {
        let auth = self.memory_authorization(client)?;
        let now = self.clock.now_ms();
        if run.lease.attempt != attempt
            || run.state != "running"
            || run.lease.lease_until <= now
            || run.auth != auth
        {
            return Err(denied("stale_memory_attempt"));
        }
        let inputs = self.memory_inputs(client, &run.plan)?;
        let frozen = FrozenRun {
            id: run.lease.run_id.clone(),
            attempt: run.lease.attempt,
            authorization: run.auth.clone(),
            inputs: inputs.refs.keys().cloned().collect(),
            expected_versions: run
                .plan
                .writes
                .iter()
                .map(|w| (w.object.clone(), w.revision))
                .collect(),
        };
        let live = LiveAttempt {
            id: &run.lease.run_id,
            attempt,
            authorization: &auth,
            running: true,
            lease_until: run.lease.lease_until,
            now,
        };
        let mut resolver = Authority {
            store: self,
            inputs: &inputs,
            remote: matches!(run.plan.destination, MemoryDestination::Remote { .. }),
            client,
        };
        validate_batch(&frozen, &live, proposals, &mut resolver)?;
        Ok(inputs)
    }

    fn memory_inputs(&self, client: &str, plan: &MemoryPlan) -> Result<Inputs> {
        let mut result = Inputs {
            refs: BTreeMap::new(),
            members: BTreeMap::new(),
            events: BTreeSet::new(),
            times: BTreeMap::new(),
        };
        let remote = matches!(&plan.destination, MemoryDestination::Remote { .. });
        let (configured_provider, approvals) = match &plan.destination {
            MemoryDestination::OnDevice => (None, None),
            MemoryDestination::Remote { provider } => {
                let cfg = self.model_config()?;
                if !cfg["providers"].as_array().into_iter().flatten().any(|p| {
                    p["provider_id"] == *provider
                        && p["enabled"] == true
                        && matches!(p["destination"].as_str(), Some("remote" | "cloud" | "self_hosted"))
                }) {
                    return Err(denied("memory_destination_unavailable"));
                }
                (Some(provider), Some(self.automation_config()?))
            }
        };
        for block in &plan.blocks {
            let (_, draft, events) = self
                .memory_block_input(&block.id, block.revision, client)?
                .ok_or_else(|| denied("memory_block_reference_changed"))?;
            for member in &draft.members {
                let at = match member.occurrence {
                    Occurrence::Unknown => None,
                    Occurrence::Point { at_ms, .. } => Some(at_ms),
                    Occurrence::Interval { time } => Some(time.start_ms),
                };
                if let Some(at) = at {
                    result.times.insert(member.reference.clone(), at);
                }
            }
            let refs: BTreeSet<_> = draft
                .members
                .into_iter()
                .map(|member| member.reference)
                .collect();
            result
                .refs
                .extend(refs.iter().cloned().map(|r| (r, ResolvedRef::Evidence)));
            result.refs.insert(
                EvidenceRef {
                    id: block.id.clone(),
                    kind: "block".into(),
                    revision: block.revision.to_string(),
                    span: None,
                },
                ResolvedRef::Evidence,
            );
            result.members.insert(block.clone(), refs);
            result.events.extend(events);
        }
        for reference in &plan.inputs {
            if result.refs.contains_key(reference) {
                continue;
            }
            let special = matches!(reference.kind.as_str(), "note" | "entry" | "thread" | "observation");
            let rev = if special {
                reference
                    .revision
                    .parse::<i64>()
                    .map_err(|_| denied("memory_input_unavailable"))?
            } else {
                0
            };
            if special && reference.span.is_some() {
                return Err(denied("memory_input_unavailable"));
            }
            match reference.kind.as_str() {
                "note"
                    if !remote
                        && rev == 1
                        && self.memory_note_readable(&reference.id, client)? =>
                {
                    result.refs.insert(reference.clone(), ResolvedRef::SelfNote);
                }
                "entry" | "thread" => {
                    let reader = if remote { Audience::External } else { Audience::LocalAi };
                    let current = self.db.scalar(
                        "SELECT COALESCE(MAX(revision),0) FROM memory_heads WHERE kind=? AND id=?",
                        &[text(&reference.kind), text(&reference.id)],
                    )?;
                    if current != rev || !self.memory_row_visible(&reference.kind, &reference.id, rev, client, reader)? {
                        return Err(denied("memory_input_unavailable"));
                    }
                    // These versions are context, not new evidence for the model to cite.
                    result.events.extend(self.memory_revision_events(&reference.kind,&reference.id,rev)?);
                }
                "observation" => {
                    let mut events =
                        self.memory_revision_events("observation", &reference.id, rev)?;
                    let reader = if remote {
                        Audience::External
                    } else {
                        Audience::LocalAi
                    };
                    if !self.memory_row_visible(
                        "observation",
                        &reference.id,
                        rev,
                        client,
                        reader,
                    )? {
                        return Err(denied("memory_input_unavailable"));
                    }
                    result.events.append(&mut events);
                    result.refs.insert(reference.clone(), ResolvedRef::Evidence);
                }
                // An earlier entry's own evidence, still unchanged: it may be cited again.
                _ => {
                    if self.fingerprint_stored(&reference.id).map_or(true, |f| f != reference.revision) {
                        return Err(denied("memory_input_unavailable"));
                    }
                    result.events.insert(reference.id.clone());
                    result.refs.insert(reference.clone(), ResolvedRef::Evidence);
                }
            }
        }
        for event in &result.events {
            let Some((source, sensitivity)) = self.db.first(
                "SELECT source_id,sensitivity FROM events WHERE event_id=?",
                &[text(event)],
                |r| (r.text(0), r.text(1)),
            )?
            else {
                return Err(denied("memory_input_unavailable"));
            };
            if sensitivity != "normal" {
                return Err(denied("memory_input_requires_owner"));
            }
            if configured_provider.is_some()
                && !approvals
                    .as_ref()
                    .is_some_and(|policy| policy.remote_sources.contains(&source))
            {
                return Err(denied("memory_remote_source_unavailable"));
            }
        }
        Ok(result)
    }
}

struct Authority<'a> {
    store: &'a TimelineStore,
    inputs: &'a Inputs,
    remote: bool,
    client: &'a str,
}

impl BatchAuthority<EvidenceRef> for Authority<'_> {
    fn object(&mut self, key: &ObjectKey) -> Result<Option<ObjectVersion>> {
        let (kind, id) = object_key(key);
        let row = self.store.db.first(
            "SELECT h.revision,h.pinned OR h.denied,r.unavailable FROM memory_heads h
             JOIN memory_revisions r ON r.kind=h.kind AND r.id=h.id AND r.revision=h.revision
             WHERE h.kind=? AND h.id=?",
            &[text(kind), text(id)],
            |r| (r.int(0), r.int(1) != 0, r.int(2) != 0),
        )?;
        let Some((revision, protected, unavailable)) = row else {
            return Ok(None);
        };
        let audience = if self.remote {
            Audience::External
        } else {
            Audience::LocalAi
        };
        let protected = protected
            || (!unavailable
                && !self
                    .store
                    .memory_row_visible(kind, id, revision, self.client, audience)?);
        Ok(Some(ObjectVersion {
            revision,
            protected,
        }))
    }

    fn reference(&mut self, reference: &EvidenceRef) -> Result<ResolvedRef> {
        if let Some(resolved) = self.inputs.refs.get(reference) {
            return Ok(resolved.clone());
        }
        if reference.kind == "observation"
            && reference.revision == "staged"
            && reference.span.is_none()
        {
            return Ok(ResolvedRef::StagedObservation(reference.id.clone()));
        }
        Ok(ResolvedRef::Unavailable)
    }

    fn block_contains(
        &mut self,
        link: &BlockLink<EvidenceRef>,
        reference: &EvidenceRef,
    ) -> Result<bool> {
        Ok(self
            .inputs
            .members
            .get(&link.block)
            .is_some_and(|refs| refs.contains(reference)))
    }

    fn thread_parents(&mut self, id: &str) -> Result<Vec<String>> {
        Ok(self
            .store
            .load_thread(id)?
            .into_iter()
            .flat_map(|thread| thread.relations.into_iter().map(|relation| relation.thread))
            .collect())
    }

    fn proposal(&mut self, p: &Proposal, _preceding: &[Proposal]) -> Result<()> {
        let owner_input = self
            .inputs
            .refs
            .values()
            .any(|reference| *reference == ResolvedRef::SelfNote);
        if owner_input
            && !matches!(p,
                Proposal::Observe { observation } if observation.audience==Audience::Owner
            )
            && !matches!(p,Proposal::EntryUpsert {entry} if entry.audience==Audience::Owner)
        {
            return Err(denied("memory_input_requires_owner"));
        }
        match p {
            Proposal::Observe { observation } => {
                let families = self.inputs.events.clone();
                for denial in self.store.memory_denials()? {
                    if denial.blocks(
                        &observation.id,
                        &protected_claim(&observation.claim),
                        &families,
                    ) {
                        return Err(denied("memory_claim_denied"));
                    }
                }
                if self.remote && observation.audience != Audience::External {
                    return Err(denied("memory_audience_destination"));
                }
            }
            Proposal::EntryUpsert { entry } => {
                if entry.id == "F1"
                    || (entry.id == "C1" && entry.audience != Audience::Owner)
                    || (self.remote && entry.audience != Audience::External)
                {
                    return Err(denied("memory_frame_audience"));
                }
            }
            _ => {}
        }
        Ok(())
    }
}

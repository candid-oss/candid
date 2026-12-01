use super::{
    storage::{all_events, StoredBlock, DAY_MS, QUIET_MS},
    *,
};
use crate::{
    db::{int, text, RowExt},
    TimelineStore,
};
use serde_json::{json, Value};

pub(crate) const JOB_KIND: &str = "context.read";
const FEATURE: &str = "screen-episodes";
const PROMPT: &str = include_str!("../../../../prompts/read-block.md");
// Byte count bounds the request even for text poorly served by the model tokenizer.
const INPUT_LIMIT: usize = 6000;

struct Packet {
    content: String,
    slots: BTreeMap<String, usize>,
}

fn denied(code: &str) -> TimelineError {
    TimelineError::Denied(code.into())
}

impl TimelineStore {
    pub(crate) fn context_read_scan(&self) -> Result<Value> {
        if !self.organization_enabled()?
            || self.feature_settings()?["items"][FEATURE]["enabled"] != true
        {
            return Ok(json!({}));
        }
        let now = self.clock.now_ms();
        let unowned = "b.current_rev IS NOT NULL AND r.invalidated_ms IS NULL AND r.reading_json IS NULL
          AND NOT EXISTS(SELECT 1 FROM block_dirty d WHERE d.day_ms=b.day_ms AND d.first_ms<b.end_ms)
          AND (NOT EXISTS(SELECT 1 FROM block_evidence be JOIN events e USING(event_id) JOIN sources s USING(source_id)
              WHERE be.block_id=b.block_id AND be.rev=b.current_rev AND s.kind='mac.desktop')
            OR (SELECT COUNT(DISTINCT e.source_id) FROM block_evidence be JOIN events e USING(event_id)
              WHERE be.block_id=b.block_id AND be.rev=b.current_rev)>1)";
        let version = self.block_read_config_key()?;
        let rows=self.db.query(&format!(
          "SELECT b.block_id, r.input_key FROM blocks b JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev
            WHERE {unowned} AND b.end_ms<=? AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.kind=? AND j.input_ref=b.block_id AND j.config_version=r.input_key||':'||? AND NOT (j.state='cancelled' AND COALESCE(j.error_code,'')='feature_disabled'))
            ORDER BY b.day_ms DESC,b.start_ms LIMIT 64"),
          &[int(now-QUIET_MS),text(JOB_KIND),text(&version)],|r|(r.text(0),r.text(1)))?;
        for (id, key) in &rows {
            if let Some(block) = self.context_current(id)? {
                if self.project_legacy_reading(&block)? {
                    continue;
                }
            }
            let job=self.job_command(&json!({"action":"enqueue","kind":JOB_KIND,"feature":FEATURE,"input_ref":id,"config_version":format!("{key}:{version}")}))?;
            if job["state"] == "cancelled" && job["error_code"] == "feature_disabled" {
                self.job_command(&json!({"action":"restart","id":job["id"]}))?;
            }
        }
        let next_due=self.db.first(&format!(
          "SELECT MIN(b.end_ms)+{QUIET_MS} FROM blocks b JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev
            WHERE {unowned} AND b.end_ms>?"),
          &[int(now-QUIET_MS)],|r|r.opt_int(0))?.flatten();
        Ok(json!({"changed":!rows.is_empty(),"next_due_ms":next_due}))
    }

    fn block_read_config_key(&self) -> Result<String> {
        Ok(crate::sha256_hex(crate::json::canonical(&json!([
            "read-block/1",
            crate::sha256_hex(PROMPT),
            self.model_config()?,
            self.feature_settings()?["items"][FEATURE]
        ]))))
    }

    fn context_job_block(&self, job: &Value) -> Result<StoredBlock> {
        let id = job["input_ref"]
            .as_str()
            .ok_or_else(|| denied("source_changed"))?;
        let block = self
            .context_current(id)?
            .ok_or_else(|| denied("source_changed"))?;
        let key = format!("{}:{}", block.input_key, self.block_read_config_key()?);
        if job["config_version"] != key || block.reading.is_some() {
            return Err(denied("source_or_configuration_changed"));
        }
        let time = block.draft.time;
        if self.db.scalar(
            "SELECT COUNT(*) FROM block_dirty WHERE day_ms=? AND first_ms<?",
            &[
                int(time.start_ms - time.start_ms.rem_euclid(DAY_MS)),
                int(time.end_ms),
            ],
        )? > 0
        {
            return Err(denied("waiting_for_context_cut"));
        }
        if time.end_ms.saturating_add(QUIET_MS) > self.clock.now_ms() {
            return Err(denied("waiting_for_context_seal"));
        }
        if self.has_legacy_model_input(&all_events(&block.draft))? {
            return Err(denied("legacy_activity_owns_input"));
        }
        Ok(block)
    }

    pub(crate) fn context_read_prepare(&self, job: &Value) -> Result<Value> {
        self.context_read_snapshot(job, true)
    }

    fn context_read_snapshot(&self, job: &Value, preflight: bool) -> Result<Value> {
        let block = self.context_job_block(job)?;
        let ctx = self.organization_context()?;
        let refs = all_events(&block.draft);
        if self.context_event_ids(&ctx, &refs, true)? != refs {
            return Err(denied("source_policy_changed"));
        }
        let config = self.model_config()?;
        let a = config["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["role"] == "summary" && a["model"].is_object())
            .ok_or_else(|| denied("waiting_model"))?;
        let provider = config["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["provider_id"] == a["model"]["provider_id"] && p["enabled"] == true)
            .ok_or_else(|| denied("waiting_model"))?;
        let local = provider["destination"] == "on_device"
            && crate::feature_settings::is_loopback(provider["base_url"].as_str().unwrap_or(""));
        let approvals = self.automation_config()?;
        for source in self.context_block_source_ids(&block.draft.id, block.rev)? {
            self.feature_check(
                FEATURE,
                &json!({"source":source}),
                preflight.then_some(provider),
            )?;
            if !local
                && (!approvals.remote_sources.contains(&source)
                    || self.feature_settings()?["items"][FEATURE]["allow_remote"] != true)
            {
                return Err(denied("waiting_authorization"));
            }
        }
        let packet = self.context_packet(&block.draft)?;
        let owned_by_context = all_events(&block.draft);
        if preflight {
            self.workflow_budget(&config, a, packet.content.len() + PROMPT.len())?;
        }
        Ok(
            json!({"job":job,"step":FEATURE,"speech":false,"provider":provider,"assignment":a,
          "json_mode":true,"prompt":PROMPT,"content":packet.content,"slots":packet.slots,"context_rev":block.rev,"ownership_evidence":owned_by_context}),
        )
    }

    pub(super) fn block_context_policy_allows(&self, id: &str, rev: i64) -> Result<bool> {
        let config = self.model_config()?;
        let Some(a) = config["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["role"] == "summary" && a["model"].is_object())
        else {
            return Ok(false);
        };
        let Some(provider) = config["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["provider_id"] == a["model"]["provider_id"] && p["enabled"] == true)
        else {
            return Ok(false);
        };
        let local = provider["destination"] == "on_device"
            && crate::feature_settings::is_loopback(provider["base_url"].as_str().unwrap_or(""));
        let approvals = self.automation_config()?;
        let allow_remote = self.feature_settings()?["items"][FEATURE]["allow_remote"] == true;
        for source in self.context_block_source_ids(id, rev)? {
            if self
                .feature_check(FEATURE, &json!({"source":source}), None)
                .is_err()
                || (!local && (!allow_remote || !approvals.remote_sources.contains(&source)))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn context_block_source_ids(&self, id: &str, rev: i64) -> Result<Vec<String>> {
        self.db.query(
            "SELECT DISTINCT source_id FROM block_evidence be JOIN events e USING(event_id)
            WHERE be.block_id=? AND be.rev=? ORDER BY source_id",
            &[text(id), int(rev)],
            |r| r.text(0),
        )
    }

    fn context_packet(&self, block: &BlockDraft) -> Result<Packet> {
        let mut indices = (0..block.members.len()).collect::<Vec<_>>();
        indices.sort_by_key(|&i| {
            (
                block.members[i].outcome.is_none(),
                block.members[i].role == Role::Side,
                i,
            )
        });
        // Allocate one representative per source before adding the remaining records.
        let mut represented = BTreeSet::new();
        let (first, rest): (Vec<_>, Vec<_>) = indices
            .into_iter()
            .partition(|&i| represented.insert(&block.members[i].source));
        let mut headers = json!({"start":block.time.start_ms,"end":block.time.end_ms,"sources":block.sources,"evidence":[],"new_candidates":[]});
        let mut slots = BTreeMap::new();
        for index in first.into_iter().chain(rest) {
            let member = &block.members[index];
            let id = format!("e{}", slots.len() + 1);
            let represented_by_curation = member.reference.kind == "screen.text"
                && block.members.iter().any(|other| {
                    matches!(other.reference.kind.as_str(), "excerpt" | "message")
                        && other.raw_event_ids.contains(&member.reference.id)
                });
            let mut body = if represented_by_curation {
                String::new()
            } else {
                self.context_evidence_text(member)?
            };
            if body.len() > 600 {
                let boundary = body.floor_char_boundary(600);
                body.truncate(boundary);
            }
            let actor = self.context_evidence_actor(member)?;
            let entry = json!({"id":id,"source":member.source,"kind":member.reference.kind,"role":member.role,
                "actor":actor,"time":member.time,"occurrence":member.occurrence,"outcome":member.outcome,"text":body});
            let rows = headers["evidence"]
                .as_array_mut()
                .expect("packet evidence array");
            rows.push(entry);
            if crate::json::canonical(&headers).len() + PROMPT.len() > INPUT_LIMIT {
                headers["evidence"]
                    .as_array_mut()
                    .expect("packet evidence array")
                    .pop();
                continue;
            }
            slots.insert(id, index);
        }
        if slots.is_empty() {
            return Err(denied("empty_block_input"));
        }
        Ok(Packet {
            content: crate::json::canonical(&headers),
            slots,
        })
    }

    fn context_evidence_actor(&self, member: &BlockMember) -> Result<String> {
        let statement = if member.reference.kind == "message" {
            "SELECT actor FROM messages WHERE message_id=?"
        } else {
            "SELECT actor FROM events WHERE event_id=?"
        };
        Ok(self
            .db
            .first(statement, &[text(&member.reference.id)], |r| r.text(0))?
            .unwrap_or_else(|| "unknown".into()))
    }

    pub(crate) fn context_read_allowed(&self, request: &Value) -> Result<()> {
        let job = &request["job"];
        self.organization_job_allows(job)?;
        let fresh = self.context_read_snapshot(job, false)?;
        for field in [
            "provider",
            "assignment",
            "prompt",
            "content",
            "slots",
            "context_rev",
            "ownership_evidence",
        ] {
            if fresh[field] != request[field] {
                return Err(denied("source_or_configuration_changed"));
            }
        }
        let current = self.job_get(job["id"].as_str().unwrap_or(""))?;
        if current["state"] != "running"
            || current["owner"] != job["owner"]
            || current["attempt"] != job["attempt"]
            || current["lease_until_ms"].as_i64().unwrap_or(0) <= self.clock.now_ms()
        {
            return Err(denied("stale_job_lease"));
        }
        Ok(())
    }

    pub(crate) fn context_read_complete(&self, request: &Value, output: &Value) -> Result<Value> {
        self.db.transaction(||{
            self.context_read_allowed(request)?;
            let job=&request["job"];
            let block=self.context_job_block(job)?;
            let slots=serde_json::from_value::<BTreeMap<String,usize>>(request["slots"].clone())?;
            let raw:Value=serde_json::from_str(output.as_str().ok_or_else(||denied("invalid_output"))?)
                .map_err(|_|denied("invalid_output"))?;
            let reading=resolve_reading(raw,&block.draft,&slots)?;
            let day=block.draft.time.start_ms-block.draft.time.start_ms.rem_euclid(DAY_MS);
            let rev=self.append_context_revision(day,&block.draft,Some(&reading),job["config_version"].as_str())?;
            self.record_change("block",&block.draft.id,"update")?;
            self.db.execute("UPDATE jobs SET state='done',lease_until_ms=NULL,output_ref=?,updated_ms=? WHERE job_id=?",
                &[text(format!("{}:{rev}",block.draft.id)),int(self.clock.now_ms()),text(job["id"].as_str().unwrap_or(""))])?;
            Ok(json!({"block_id":block.draft.id,"revision":rev,"uncited":reading["uncited"]}))
        })
    }
}

fn resolve_reading(
    mut reading: Value,
    draft: &BlockDraft,
    slots: &BTreeMap<String, usize>,
) -> Result<Value> {
    let invalid = || denied("invalid_block_reading");
    let obj = reading.as_object_mut().ok_or_else(invalid)?;
    if obj.len() != 7
        || ![
            "main", "steps", "links", "outputs", "side", "pending", "new",
        ]
        .iter()
        .all(|k| obj.contains_key(*k))
    {
        return Err(invalid());
    }
    let mut cited = BTreeSet::<usize>::new();
    let mut resolve = |group: &mut Value| -> Result<Vec<usize>> {
        let refs = group
            .as_array()
            .filter(|r| !r.is_empty() && r.len() <= 32)
            .ok_or_else(invalid)?;
        let numbers = refs
            .iter()
            .map(|id| {
                id.as_str()
                    .and_then(|key| slots.get(key))
                    .copied()
                    .filter(|&i| i < draft.members.len())
                    .ok_or_else(invalid)
            })
            .collect::<Result<Vec<_>>>()?;
        let unique = numbers.iter().copied().collect::<BTreeSet<_>>();
        if unique.len() != numbers.len() {
            return Err(invalid());
        }
        cited.extend(unique);
        *group = json!(numbers
            .iter()
            .map(|&i| &draft.members[i].reference)
            .collect::<Vec<_>>());
        Ok(numbers)
    };
    let statement = |v: &Value, key: &str| {
        v[key]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 1200)
    };
    let fields = |v: &Value, names: &[&str]| {
        v.as_object()
            .is_some_and(|o| o.len() == names.len() && names.iter().all(|k| o.contains_key(*k)))
    };
    let main = &mut obj.get_mut("main").expect("required main");
    if !main.is_null() {
        if !fields(main, &["statement", "refs"]) || !statement(main, "statement") {
            return Err(invalid());
        }
        resolve(&mut main["refs"])?;
    }
    for key in ["steps", "links", "outputs", "side", "pending", "new"] {
        let array = obj
            .get_mut(key)
            .and_then(Value::as_array_mut)
            .filter(|a| a.len() <= 32)
            .ok_or_else(invalid)?;
        // No producer supplies a checked causal edge yet. Keep grounded sections and omit
        // unsupported causal sentences, including their citations.
        if key == "links" {
            array.retain(|row| row["kind"] != "causal");
        }
        for row in array {
            match key {
                "steps" | "pending" => {
                    if !fields(row, &["statement", "refs"]) || !statement(row, "statement") {
                        return Err(invalid());
                    }
                    resolve(&mut row["refs"])?;
                }
                "links" => {
                    if !fields(row, &["statement", "kind", "from", "to"])
                        || !statement(row, "statement")
                        || !matches!(row["kind"].as_str(), Some("related" | "causal"))
                    {
                        return Err(invalid());
                    }
                    let a = resolve(&mut row["from"])?;
                    let b = resolve(&mut row["to"])?;
                    if a.iter().any(|i| b.contains(i))
                        || !a.iter().any(|&i| {
                            b.iter()
                                .any(|&j| draft.members[i].source != draft.members[j].source)
                        })
                    {
                        return Err(invalid());
                    }
                }
                "outputs" => {
                    if !fields(row, &["statement", "kind", "refs"]) || !statement(row, "statement")
                    {
                        return Err(invalid());
                    }
                    let outcome = serde_json::from_value::<Outcome>(row["kind"].clone())
                        .map_err(|_| invalid())?;
                    let ids = resolve(&mut row["refs"])?;
                    if !ids
                        .iter()
                        .any(|&i| draft.members[i].outcome == Some(outcome))
                    {
                        return Err(invalid());
                    }
                }
                "side" => {
                    if !fields(row, &["topic", "count", "refs"]) || !statement(row, "topic") {
                        return Err(invalid());
                    }
                    let ids = resolve(&mut row["refs"])?;
                    if row["count"].as_u64() != Some(ids.len() as u64)
                        || ids.iter().any(|&i| draft.members[i].role != Role::Side)
                    {
                        return Err(invalid());
                    }
                }
                _ => return Err(invalid()), // New objects require core-issued candidates.
            }
        }
    }
    obj.insert("uncited".into(), json!(draft.members.len() - cited.len()));
    Ok(reading)
}

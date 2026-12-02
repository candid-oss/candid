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
/// Longest block name the timeline shows whole (docs/plans/release-recovery.md#timeline-sizes).
pub(crate) const TITLE_CHARS: usize = 12;
const PROMPT: &str = include_str!("../../../../prompts/read-block.md");
// Byte count bounds the request even for text poorly served by the model tokenizer. Chinese text is three bytes
// a character, so this is about 5,000 characters: enough for a sample across an hour-long block.
const INPUT_LIMIT: usize = 16_000;
const EVIDENCE_BYTES: usize = 360;
const TIME_SLICES: usize = 12;
const FOCUS_HOLD_MS: i64 = 10 * 60_000;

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
        // Every sealed block is read once. Like the screen pipeline, automatic model reading starts where the user
        // opted in: switching organization on must not send the whole history through the model. An older block
        // can still take an existing segment summary (no model call); otherwise it stays a rule draft.
        let since = self.automation_get("screen.automatic-since/1")?.as_i64().unwrap_or(now);
        // A block whose screenshots are still being read will gain messages and be cut again: reading it now
        // would spend a second model call on the same time.
        let unowned = format!("b.current_rev IS NOT NULL AND r.invalidated=0 AND r.reading_json IS NULL
          AND NOT EXISTS(SELECT 1 FROM block_dirty d WHERE d.day_ms=b.day_ms AND d.first_ms<b.end_ms)
          AND NOT EXISTS(SELECT 1 FROM jobs j JOIN events e ON e.event_id=j.input_ref
            WHERE j.kind='screen.excerpt' AND j.state IN ('queued','running')
              AND e.start_ms>=b.start_ms AND e.start_ms<b.end_ms)
          AND (b.end_ms>={since}
            OR EXISTS(SELECT 1 FROM episodes ep WHERE ep.producer='screen-summary/1' AND ep.status IN ('draft','confirmed')
              AND ep.summary IS NOT NULL AND ep.start_ms>=b.start_ms AND ep.end_ms<=b.end_ms))");
        let version = self.block_read_config_key()?;
        let rows=self.db.query(&format!(
          "SELECT b.block_id, r.input_key, b.end_ms FROM blocks b JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev
            WHERE {unowned} AND b.end_ms<=? AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.kind=? AND j.input_ref=b.block_id AND j.config_version=r.input_key||':'||? AND NOT (j.state='cancelled' AND COALESCE(j.error_code,'')='feature_disabled'))
            ORDER BY b.day_ms DESC,b.start_ms LIMIT 64"),
          &[int(now-QUIET_MS),text(JOB_KIND),text(&version)],|r|(r.text(0),r.text(1),r.int(2)))?;
        let mut changed = false;
        for (id, key, end) in &rows {
            if let Some(block) = self.context_current(id)? {
                if self.project_legacy_reading(&block)? {
                    changed = true;
                    continue;
                }
            }
            if *end < since {
                continue;
            }
            let job=self.job_command(&json!({"action":"enqueue","kind":JOB_KIND,"feature":FEATURE,"input_ref":id,"config_version":format!("{key}:{version}")}))?;
            if job["state"] == "cancelled" && job["error_code"] == "feature_disabled" {
                self.job_command(&json!({"action":"restart","id":job["id"]}))?;
            }
            changed = true;
        }
        let next_due=self.db.first(&format!(
          "SELECT MIN(b.end_ms)+{QUIET_MS} FROM blocks b JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev
            WHERE {unowned} AND b.end_ms>?"),
          &[int(now-QUIET_MS)],|r|r.opt_int(0))?.flatten();
        Ok(json!({"changed":changed,"next_due_ms":next_due}))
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
        // As in model pricing: a loopback provider is on this Mac unless marked cloud. Older provider
        // configs carry no destination at all, and an on-device LM Studio must not wait for cloud approval.
        let local = provider["destination"] != "cloud"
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
        // As in model pricing: a loopback provider is on this Mac unless marked cloud. Older provider
        // configs carry no destination at all, and an on-device LM Studio must not wait for cloud approval.
        let local = provider["destination"] != "cloud"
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

    /// What the model sees of a block: where the time went (foreground apps and windows, from the focus records),
    /// then a sample of the records that say what happened, spread over the whole block so a long block is not
    /// read from its first minutes only. Records that say more (an outcome, something the user sent or asked, a
    /// message, a recording) come before screen text; repeated text is sent once.
    fn context_packet(&self, block: &BlockDraft) -> Result<Packet> {
        let span = (block.time.end_ms - block.time.start_ms).max(1);
        let slice = |i: usize| {
            let at = block.members[i].time.start_ms.clamp(block.time.start_ms, block.time.end_ms - 1);
            ((at - block.time.start_ms) as i128 * TIME_SLICES as i128 / span as i128) as usize
        };
        let mut focus = BTreeMap::<(String, String), i64>::new();
        let mut candidates: Vec<(usize, u8, String, String)> = Vec::new();
        let mut switches: Vec<(i64, i64, String, String)> = Vec::new();
        for (index, member) in block.members.iter().enumerate() {
            let kind = member.reference.kind.as_str();
            if matches!(kind, "app.focus" | "window.focus") {
                let (app, title) = self.db.first(
                    "SELECT COALESCE(app_name,''),COALESCE(title,'') FROM events WHERE event_id=?",
                    &[text(&member.reference.id)], |r| (r.text(0), r.text(1)))?.unwrap_or_default();
                if !app.is_empty() && (kind == "app.focus" || !title.is_empty()) {
                    let title = if kind == "app.focus" { String::new() } else { title };
                    switches.push((member.time.start_ms, member.time.end_ms, app, title));
                }
                continue;
            }
            let represented_by_curation = kind == "screen.text"
                && block.members.iter().any(|other| {
                    matches!(other.reference.kind.as_str(), "excerpt" | "message")
                        && other.raw_event_ids.contains(&member.reference.id)
                });
            if represented_by_curation {
                continue;
            }
            let mut body = self.context_evidence_text(member)?;
            if body.trim().is_empty() {
                continue;
            }
            if body.len() > EVIDENCE_BYTES {
                let boundary = body.floor_char_boundary(EVIDENCE_BYTES);
                body.truncate(boundary);
            }
            // Text on the user's screen was seen, not written: `self` is kept for what the user sent or asked.
            let actor = if matches!(kind, "screen.text" | "image.text" | "excerpt") {
                "screen".to_string()
            } else {
                self.context_evidence_actor(member)?
            };
            let tier = match (member.outcome.is_some(), kind, actor == "self") {
                (true, _, _) => 0,
                (_, "message" | "ai.prompt" | "ai.turn" | "mail.message", true) => 1,
                (_, "speech.segment" | "project.file_change", _) => 2,
                (_, "message" | "mail.message" | "calendar.event", false) => 3,
                (_, "excerpt", _) => 4,
                _ => 5,
            };
            candidates.push((index, tier, actor, body));
        }

        // Focus records are mostly switch moments: an app (or window) holds the foreground until the next switch of
        // the same kind, at most `FOCUS_HOLD_MS`, within the block. A record with its own interval keeps it.
        for app_level in [true, false] {
            let mut list: Vec<&(i64, i64, String, String)> =
                switches.iter().filter(|s| s.3.is_empty() == app_level).collect();
            list.sort_by_key(|s| s.0);
            for (i, (start, end, app, title)) in list.iter().enumerate() {
                let next = list.get(i + 1).map_or(block.time.end_ms, |n| n.0);
                let held = if end - start > 1 { end - start } else { (next.min(block.time.end_ms) - start).min(FOCUS_HOLD_MS) };
                *focus.entry((app.clone(), title.clone())).or_default() += held.max(0);
            }
        }
        // Where the time went: the longest app totals, each with its longest window titles.
        let mut apps = BTreeMap::<&str, (i64, Vec<(&str, i64)>)>::new();
        for ((app, title), ms) in &focus {
            let entry = apps.entry(app.as_str()).or_default();
            if title.is_empty() {
                entry.0 += ms;
            } else {
                entry.1.push((title.as_str(), *ms));
            }
        }
        let mut apps: Vec<_> = apps.into_iter().map(|(app, (ms, mut titles))| {
            titles.sort_by_key(|(t, ms)| (std::cmp::Reverse(*ms), *t));
            let ms = ms.max(titles.iter().map(|(_, ms)| *ms).sum());
            (app, ms, titles.into_iter().take(3).map(|(t, _)| t.chars().take(60).collect::<String>()).collect::<Vec<_>>())
        }).collect();
        apps.sort_by_key(|(app, ms, _)| (std::cmp::Reverse(*ms), *app));
        let foreground: Vec<Value> = apps.iter().take(8).filter(|(_, ms, _)| *ms >= 30_000)
            .map(|(app, ms, titles)| json!({"app": app, "minutes": (*ms as f64 / 60_000.0 * 10.0).round() / 10.0, "windows": titles}))
            .collect();

        // Round-robin over time slices, taking each slice's most telling record not yet sent.
        let mut by_slice: Vec<Vec<usize>> = vec![Vec::new(); TIME_SLICES];
        let mut order: Vec<usize> = (0..candidates.len()).collect();
        order.sort_by_key(|&c| (candidates[c].1, candidates[c].0));
        for c in order {
            by_slice[slice(candidates[c].0).min(TIME_SLICES - 1)].push(c);
        }
        let base = json!({"start":block.time.start_ms,"end":block.time.end_ms,"sources":block.sources,"foreground":foreground,"evidence":[],"new_candidates":[]});
        let mut used = crate::json::canonical(&base).len() + PROMPT.len();
        let mut chosen: Vec<usize> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut cursor = vec![0usize; TIME_SLICES];
        let mut progress = true;
        while progress {
            progress = false;
            for s in 0..TIME_SLICES {
                while let Some(&c) = by_slice[s].get(cursor[s]) {
                    cursor[s] += 1;
                    let key: String = candidates[c].3.chars().filter(|ch| ch.is_alphanumeric()).take(80).collect();
                    if !seen.insert(key) {
                        continue;
                    }
                    let cost = candidates[c].3.len() + 220;
                    if used + cost > INPUT_LIMIT {
                        continue;
                    }
                    used += cost;
                    chosen.push(c);
                    progress = true;
                    break;
                }
            }
        }
        chosen.sort_by_key(|&c| (block.members[candidates[c].0].time.start_ms, candidates[c].0));
        let mut headers = base;
        let mut slots = BTreeMap::new();
        for c in chosen {
            let (index, _, actor, body) = &candidates[c];
            let member = &block.members[*index];
            let id = format!("e{}", slots.len() + 1);
            headers["evidence"].as_array_mut().expect("packet evidence array").push(json!({
                "id":id,"source":member.source,"kind":member.reference.kind,"role":member.role,
                "actor":actor,"time":member.time,"occurrence":member.occurrence,"outcome":member.outcome,"text":body}));
            slots.insert(id, *index);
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
            // Same reading as the other steps: a fenced or wrapped JSON object is accepted (local models add them).
            let raw:Value=crate::screen_excerpt::parse_json_output(output.as_str().ok_or_else(||denied("invalid_output"))?)
                .ok_or_else(||denied("invalid_output"))?;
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

/// Turns the model's reply into a stored reading. Short codes become the original references; anything the
/// evidence does not support is dropped row by row, so one slip (a miscounted side topic, an unknown code, a main
/// line without citations) costs that row, not the whole block. Only a reply that is not a JSON object fails.
fn resolve_reading(
    reading: Value,
    draft: &BlockDraft,
    slots: &BTreeMap<String, usize>,
) -> Result<Value> {
    let obj = reading.as_object().ok_or_else(|| denied("invalid_block_reading"))?;
    let mut cited = BTreeSet::<usize>::new();
    // Known, distinct members; at most 32.
    let numbers = |group: &Value| -> Vec<usize> {
        let mut seen = BTreeSet::new();
        group.as_array().into_iter().flatten()
            .filter_map(|id| id.as_str().and_then(|key| slots.get(key)).copied())
            .filter(|&i| i < draft.members.len() && seen.insert(i))
            .take(32)
            .collect()
    };
    let refs = |ids: &[usize]| json!(ids.iter().map(|&i| &draft.members[i].reference).collect::<Vec<_>>());
    let text_of = |v: Option<&Value>| {
        v.and_then(Value::as_str).map(str::trim)
            .filter(|s| !s.is_empty() && *s != "null" && s.chars().count() <= 1200)
            .map(str::to_string)
    };
    let rows = |key: &str| obj.get(key).and_then(Value::as_array).cloned().unwrap_or_default();

    let mut steps = Vec::new();
    let mut step_refs: Vec<usize> = Vec::new();
    for row in rows("steps") {
        let ids = numbers(&row["refs"]);
        if let (Some(text), false) = (text_of(row.get("statement")), ids.is_empty()) {
            for i in &ids {
                if !step_refs.contains(i) && step_refs.len() < 32 {
                    step_refs.push(*i);
                }
            }
            cited.extend(ids.iter().copied());
            steps.push(json!({"statement": text, "refs": refs(&ids)}));
        }
    }
    // A main line given as plain text rests on the steps it summarises.
    let main = match obj.get("main") {
        Some(main @ Value::String(_)) => text_of(Some(main))
            .filter(|_| !step_refs.is_empty())
            .map(|text| json!({"statement": text, "refs": refs(&step_refs)})),
        Some(main @ Value::Object(_)) => {
            let ids = numbers(&main["refs"]);
            text_of(main.get("statement")).filter(|_| !ids.is_empty()).map(|text| {
                cited.extend(ids.iter().copied());
                json!({"statement": text, "refs": refs(&ids)})
            })
        }
        _ => None,
    };
    let mut pending = Vec::new();
    for row in rows("pending") {
        let ids = numbers(&row["refs"]);
        if let (Some(text), false) = (text_of(row.get("statement")), ids.is_empty()) {
            cited.extend(ids.iter().copied());
            pending.push(json!({"statement": text, "refs": refs(&ids)}));
        }
    }
    // No producer supplies a checked causal edge yet: only `related`, and only across sources.
    let mut links = Vec::new();
    for row in rows("links") {
        let (a, b) = (numbers(&row["from"]), numbers(&row["to"]));
        let crosses = a.iter().any(|&i| b.iter().any(|&j| draft.members[i].source != draft.members[j].source));
        let grounded = row["kind"] == "related" && crosses && !a.iter().any(|i| b.contains(i));
        if let (Some(text), true) = (text_of(row.get("statement")), grounded) {
            cited.extend(a.iter().chain(&b).copied());
            links.push(json!({"statement": text, "kind": "related", "from": refs(&a), "to": refs(&b)}));
        }
    }
    let mut outputs = Vec::new();
    for row in rows("outputs") {
        let ids = numbers(&row["refs"]);
        let Ok(outcome) = serde_json::from_value::<Outcome>(row["kind"].clone()) else { continue };
        let proven = ids.iter().any(|&i| draft.members[i].outcome == Some(outcome));
        if let (Some(text), true) = (text_of(row.get("statement")), proven) {
            cited.extend(ids.iter().copied());
            outputs.push(json!({"statement": text, "kind": row["kind"], "refs": refs(&ids)}));
        }
    }
    // A block that was all side talk still spent its time somewhere: with no main line, the largest side topic is it.
    let mut side_rows = rows("side");
    let main = main.or_else(|| {
        let (at, ids) = side_rows.iter().enumerate()
            .map(|(at, row)| (at, numbers(&row["refs"])))
            .filter(|(at, ids)| !ids.is_empty() && text_of(side_rows[*at].get("topic")).is_some())
            .max_by_key(|(at, ids)| (ids.len(), std::cmp::Reverse(*at)))?;
        let text = text_of(side_rows.remove(at).get("topic"))?;
        cited.extend(ids.iter().copied());
        Some(json!({"statement": text, "refs": refs(&ids)}))
    });
    let mut side = Vec::new();
    for row in side_rows {
        let ids: Vec<usize> = numbers(&row["refs"]).into_iter().filter(|&i| draft.members[i].role == Role::Side).collect();
        if let (Some(topic), false) = (text_of(row.get("topic")), ids.is_empty()) {
            cited.extend(ids.iter().copied());
            side.push(json!({"topic": topic, "count": ids.len(), "refs": refs(&ids)}));
        }
    }
    let take = |mut v: Vec<Value>| {
        v.truncate(32);
        v
    };
    // A name for the block as one line on the timeline: kept only when short enough to show whole and there is a
    // main line it names (docs/specs/curation.md#context-block-rules).
    let title = text_of(obj.get("title"))
        .filter(|t| t.chars().count() <= TITLE_CHARS && main.is_some());
    Ok(json!({
        "title": title, "main": main, "steps": take(steps), "links": take(links), "outputs": take(outputs), "side": take(side),
        "pending": take(pending), "new": [], // new objects require core-issued candidates
        "uncited": draft.members.len() - cited.len(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: &str, role: Role) -> BlockMember {
        BlockMember {
            reference: EvidenceRef { id: id.into(), kind: "message".into(), revision: "1".into(), span: None },
            source: "chat".into(),
            occurrence: Occurrence::Point { at_ms: 0, uncertainty_ms: 0 },
            activity: Activity::Passive,
            outcome: None,
            time: TimeRange { start_ms: 0, end_ms: 1 },
            role,
            raw_event_ids: BTreeSet::new(),
        }
    }

    #[test]
    fn a_block_of_side_talk_takes_its_largest_side_topic_as_the_main_line() {
        let draft = BlockDraft {
            id: "b".into(),
            time: TimeRange { start_ms: 0, end_ms: 60_000 },
            sources: BTreeSet::from(["chat".to_string()]),
            primary: Topic::default(),
            members: vec![member("m1", Role::Side), member("m2", Role::Side), member("m3", Role::Side)],
            layout_event_ids: BTreeSet::new(),
        };
        let slots = BTreeMap::from([("e1".to_string(), 0), ("e2".to_string(), 1), ("e3".to_string(), 2)]);
        let reply = json!({"main": null, "steps": [], "links": [], "outputs": [], "pending": [], "new": [],
            "side": [{"topic": "聊快递", "count": 1, "refs": ["e3"]},
                     {"topic": "群里聊游戏", "count": 2, "refs": ["e1", "e2"]}]});
        let read = resolve_reading(reply, &draft, &slots).unwrap();
        assert_eq!(read["main"]["statement"], "群里聊游戏");
        assert_eq!(read["main"]["refs"].as_array().unwrap().len(), 2);
        assert_eq!(read["side"].as_array().unwrap().len(), 1);
        assert_eq!(read["side"][0]["topic"], "聊快递");
        assert_eq!(read["uncited"], 0);
    }
}

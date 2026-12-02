//! Projections of verified, currently readable material for the App's context surfaces.
use super::{
    context_tools::{ContextAccess, ContextAudience, ContextRequest},
    items::ItemsRequest,
    ledger::LedgerRequest,
    types::GetEventRequest,
};
use crate::{
    context_blocks::{DayBlocksRequest, EvidenceRef},
    memory_rules::{Audience, EntryStatus, ObjectKey, ThreadState},
    memory_store::MemoryRecord,
    sha256_hex, Result, TimelineError, TimelineStore,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

const PROFILE: &str = "delivery.collaboration/1";
const PREPARATION_HORIZON: i64 = 3_600_000;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarOccurrence {
    pub source_id: String,
    pub calendar_id: String,
    pub key: String,
    pub start: i64,
    pub end: i64,
    pub title: String,
    pub modified: Option<i64>,
    pub confirmed: bool,
    pub all_day: bool,
    pub attendees: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Profile {
    version: i64,
    text: String,
    entries: Vec<(String, i64)>,
}

fn invalid(message: &str) -> TimelineError {
    TimelineError::InvalidInput(message.into())
}

impl TimelineStore {
    pub fn context_delivery(
        &self,
        request: &ContextRequest,
        client: &str,
        calendar: &[CalendarOccurrence],
    ) -> Result<Value> {
        self.with_context_access(
            request,
            client,
            ContextAudience::Owner,
            |v: &Value| v["items"].as_array().map(|a| a.len() as i64),
            |access| {
                let args = request.args();
                match request.action() {
                    "today" => {
                        // Window names are text; app time and titles are read through the caller's scope.
                        let scope = access.scope();
                        let glance = scope.text;
                        self.delivery_today(client, args, calendar, scope.max_result_bytes, glance)
                    }
                    "day_timeline" => {
                        let scope = access.scope();
                        self.delivery_day_timeline(client, args, scope.max_result_bytes, scope.text)
                    }
                    "now" => self.delivery_now(client),
                    "status_glance" => self.delivery_status_glance(client, calendar),
                    "loops" => self.delivery_loop_list(access, args),
                    "attention" => self.delivery_attention(client, calendar),
                    "collaboration_profile" => self.delivery_profile(client),
                    "mute" => self.context_mute(required(args, "kind")?),
                    "answer" => {
                        let answer = request
                            .answer()
                            .ok_or_else(|| invalid("missing question answer"))?;
                        // I2 does not yet propose a question. Reuse v17's transactional rejection of stale offers.
                        Ok(json!(self.answer_context_question(
                            client,
                            answer,
                            |_| Ok(None)
                        )?))
                    }
                    "loop_state" => {
                        let id = required(args, "id")?;
                        if !self
                            .delivery_loops(client, None)?
                            .iter()
                            .any(|item| item["id"] == id)
                        {
                            return Err(TimelineError::Denied("loop_unavailable".into()));
                        }
                        let action = match required(args, "state")? {
                            "done" => "done",
                            "cancelled" => "ignore",
                            _ => return Err(invalid("unsupported loop state")),
                        };
                        self.item_decide(&json!({"item_id":id,"decision":action}), client)
                    }
                    _ => Err(TimelineError::NotFound(request.action().into())),
                }
            },
        )
    }

    fn delivery_today(
        &self,
        client: &str,
        args: &Map<String, Value>,
        calendar: &[CalendarOccurrence],
        max_bytes: i64,
        glance: bool,
    ) -> Result<Value> {
        let clock = &self.clock;
        let now = clock.now_ms();
        let today = clock.zone.local(now).date();
        let date = args
            .get("date")
            .map(|v| {
                v.as_str()
                    .ok_or_else(|| invalid("date must be a local calendar date"))
            })
            .transpose()?
            .unwrap_or("today");
        let start = clock.parse(date, false)?;
        let day = clock.zone.local(start).date();
        let date = day.to_string();
        let start = clock.zone.day_start(day);
        let end = clock.zone.day_start(
            day.succ_opt()
                .ok_or_else(|| invalid("date outside supported range"))?,
        );

        let schedule = self.delivery_schedule(client, calendar, start, end)?;
        let near = (day == today).then(|| {
            schedule
                .iter()
                .filter(|item| {
                    item["start"]
                        .as_i64()
                        .is_some_and(|ms| (now..=now + PREPARATION_HORIZON).contains(&ms))
                })
                .take(3)
                .collect::<Vec<_>>()
        });
        let threads = self
            .memory_list("thread", client, Audience::Owner)?
            .into_iter()
            .filter_map(|row| match row.value {
                MemoryRecord::Thread(t) if (start..end).contains(&t.last_active) => {
                    Some(self.context_thread(&t, client, false))
                }
                _ => None,
            })
            .take(12)
            .collect::<Result<Vec<_>>>()?;
        let changes = self.memory_changes(client, Audience::Owner)?.into_iter()
            .filter(|c| (start..end).contains(&c.at))
            .map(|c| json!({"id":c.id,"summary":c.statement,"entries":c.changed.into_iter().filter_map(|key|
                match key { ObjectKey::Entry(id) => Some(id), _ => None }).collect::<Vec<_>>(),"can_undo":c.undoable}))
            .take(20).collect::<Vec<_>>();
        let ledger = self.ledger(
            &serde_json::from_value::<LedgerRequest>(json!({"date":date}))?,
            client,
        )?;
        let gaps = merged_gaps(&ledger, now.min(end));
        let live = if day == today {
            Some(self.delivery_now(client)?)
        } else {
            None
        };
        let loops = if day == today {
            Some(self.delivery_loops(client, Some("self"))?)
        } else {
            None
        };
        let mut out = json!({"date":date,"now":live,"waiting_on_you_total":loops.as_ref().map(Vec::len),
            "waiting_on_you":loops.as_ref().map(|rows| rows.iter().take(3).collect::<Vec<_>>()),
            "near_meetings":near,"schedule":schedule,"threads":threads,"changes":changes,"gaps":gaps,
            "review":null,"review_refs":[]});
        // Each section has its own budget; the blocks take what is left (keeping room for a closed day's
        // review) in one compact read, and the client pages on with `day_blocks` from `next_cursor`.
        // A busy day used to overflow and fail the whole page.
        const REVIEW_BYTES: i64 = 6_000;
        // Room for the glance and the block names added after the blocks are read (bounded: five apps, and per
        // block a cut window name and three apps).
        const GLANCE_BYTES: i64 = 4_000;
        let reserve = if day < today { REVIEW_BYTES } else { 0 } + if glance { GLANCE_BYTES } else { 0 };
        let left = max_bytes - crate::query::core::encoded_len(&out) as i64 - reserve - 256;
        let blocks = if left > 1024 {
            let request = DayBlocksRequest { date: date.clone(), limit: Some(20), ..Default::default() };
            match self.day_blocks_wire_within(&request, client, left) {
                Ok(page) => Some(page),
                Err(TimelineError::Denied(_)) => None,
                Err(e) => return Err(e),
            }
        } else {
            None
        };
        // A closed day's review reuses the cited readings: their short main claims with the exact cited revisions.
        let notes = blocks
            .as_ref()
            .and_then(|page| page["items"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|block| {
                let text = block["main"].as_str()?;
                block["main_refs"]
                    .as_array()
                    .filter(|refs| !refs.is_empty())
                    .map(|refs| (text, refs))
            })
            .take(8)
            .collect::<Vec<_>>();
        if day < today && !notes.is_empty() {
            out["review"] = json!(notes.iter().map(|(text, _)| *text).collect::<Vec<_>>().join("\n"));
            out["review_refs"] = json!(notes.iter().flat_map(|(_, refs)| refs.iter()).collect::<Vec<_>>());
        }
        let mut blocks = blocks;
        if glance {
            let start = clock.zone.day_start(day);
            let end = day.succ_opt().map_or(start + 86_400_000, |next| clock.zone.day_start(next)).min(now.max(start));
            let Some((ctx, false)) = self.load_client(client)? else { return Err(TimelineError::Denied("out_of_scope".into())) };
            let (summary, spans) = self.today_glance(&ctx, start, end)?;
            out["glance"] = summary;
            let titles = self.window_titles(&ctx, start, end)?;
            for block in blocks.as_mut().and_then(|page| page["items"].as_array_mut()).into_iter().flatten() {
                let (Some(s), Some(e)) = (block["start"].as_i64(), block["end"].as_i64()) else { continue };
                if let Some((title, apps)) = super::today_glance::block_label(&spans, &titles, s, e) {
                    if block["main"].is_null() {
                        block["label"] = json!(title);
                    }
                    block["apps"] = json!(apps);
                }
            }
        }
        if let Some(blocks) = blocks {
            out["activity_blocks"] = blocks;
        }
        Ok(out)
    }

    /// The day's blocks for the timeline (docs/specs/local-channel.md#local-channel): every block of the local date in
    /// one compact page when it fits (names, main lines and sentences, no references), each with the window it
    /// spent most time in and its top apps when the caller may read window text, and how far organizing has read.
    fn delivery_day_timeline(&self, client: &str, args: &Map<String, Value>, max_bytes: i64, text: bool) -> Result<Value> {
        let clock = &self.clock;
        let now = clock.now_ms();
        let date = required(args, "date")?;
        let day = clock.zone.local(clock.parse(date, false)?).date();
        let start = clock.zone.day_start(day);
        let end = clock.zone.day_start(day.succ_opt().ok_or_else(|| invalid("date outside supported range"))?);
        let cursor = args.get("cursor").and_then(Value::as_str).map(str::to_string);
        let request = DayBlocksRequest { date: day.to_string(), limit: Some(96), cursor };
        let (spans, titles) = if text {
            let Some((ctx, false)) = self.load_client(client)? else { return Err(TimelineError::Denied("out_of_scope".into())) };
            let seen = end.min(now.max(start));
            let (_, spans) = self.today_glance(&ctx, start, seen)?;
            (spans, self.window_titles(&ctx, start, seen)?)
        } else {
            (Vec::new(), Vec::new())
        };
        let mut page = self.day_blocks_timeline_within(&request, client, max_bytes - 512, |block| {
            let (Some(s), Some(e)) = (block["start"].as_i64(), block["end"].as_i64()) else { return };
            if let Some((label, apps)) = super::today_glance::block_label(&spans, &titles, s, e) {
                block["label"] = json!(label);
                block["apps"] = json!(apps);
            }
        })?;
        let organized = self.db.first(
            "SELECT MAX(b.end_ms) FROM blocks b JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev
             WHERE r.invalidated=0 AND r.reading_json IS NOT NULL AND b.start_ms<? AND b.end_ms>?",
            &[crate::db::int(end), crate::db::int(start)],
            |r| crate::db::RowExt::opt_int(r, 0),
        )?.flatten();
        page["date"] = json!(day.to_string());
        page["organized_until"] = json!(organized);
        Ok(page)
    }

    fn delivery_now(&self, client: &str) -> Result<Value> {
        let now = self.clock.now_ms();
        let thread = self
            .memory_list("thread", client, Audience::Owner)?
            .into_iter()
            .filter_map(|row| match row.value {
                MemoryRecord::Thread(t)
                    if t.state == ThreadState::Active
                        && (now - 3_600_000..=now).contains(&t.last_active) =>
                {
                    Some(t)
                }
                _ => None,
            })
            .max_by_key(|t| t.last_active)
            .map(|thread| self.context_thread(&thread, client, false))
            .transpose()?;
        Ok(
            json!({"thread":thread,"loops":self.delivery_loops(client,Some("self"))?.into_iter().take(3).collect::<Vec<_>>()}),
        )
    }

    fn delivery_loop_list(
        &self,
        access: &ContextAccess<'_>,
        args: &Map<String, Value>,
    ) -> Result<Value> {
        let owner = args.get("owner").and_then(Value::as_str);
        self.delivery_page(
            access,
            args,
            self.delivery_loops(access.client_id(), owner)?,
        )
    }

    pub(super) fn delivery_loops(&self, client: &str, owner: Option<&str>) -> Result<Vec<Value>> {
        let output = self.items(
            &ItemsRequest {
                owner: owner.map(str::to_string),
                kind: Some("commitment".into()),
                limit: Some(100),
                ..Default::default()
            },
            client,
        )?;
        let mut rows = Vec::new();
        for item in output["items"].as_array().into_iter().flatten() {
            if !matches!(item["owner"].as_str(), Some("self" | "other")) {
                continue;
            }
            let mut refs = Vec::new();
            for id in item["sources"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|ref_| ref_["ref"].as_str())
            {
                if let Ok(e) = self.get_event(
                    &GetEventRequest {
                        event_id: id.into(),
                        include: Some(vec![]),
                    },
                    client,
                ) {
                    if e.event.sensitivity == "normal" {
                        refs.push(EvidenceRef {
                            id: id.into(),
                            kind: e.event.kind,
                            revision: self.fingerprint_stored(id)?,
                            span: None,
                        });
                    }
                }
            }
            if refs.is_empty() {
                continue;
            }
            let ms = |key: &str| {
                item[key]
                    .as_str()
                    .and_then(|t| self.clock.parse(t, false).ok())
            };
            rows.push(json!({"id":item["item_id"],"owner":item["owner"],"counterpart":item["person"]["name"],
                "what":item["title"],"since":ms("created"),"due":ms("start"),"state":item["state"],"refs":self.context_refs(refs.iter())?,
                "confirmed":item["review"]=="confirmed","all_day":item["all_day"]==true}));
        }
        Ok(rows)
    }

    fn delivery_page(
        &self,
        access: &ContextAccess<'_>,
        args: &Map<String, Value>,
        mut rows: Vec<Value>,
    ) -> Result<Value> {
        let sequence = self
            .db
            .scalar("SELECT COALESCE(MAX(seq),0) FROM changes", &[])?;
        let mut query = args.clone();
        let cursor = query.remove("cursor");
        let page = access.page(query, cursor.as_ref().and_then(Value::as_str), sequence)?;
        rows.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        if let Some((_, id)) = page.after() {
            rows.retain(|r| r["id"].as_str().is_some_and(|key| key > id));
        }
        let count = rows.len();
        rows.truncate(24);
        let next = (count > rows.len()).then(|| {
            page.cursor_after(0, rows.last().and_then(|v| v["id"].as_str()).unwrap_or(""))
        });
        Ok(json!({"items":rows,"next_cursor":next}))
    }

    pub(super) fn delivery_schedule(
        &self,
        client: &str,
        calendar: &[CalendarOccurrence],
        start: i64,
        end: i64,
    ) -> Result<Vec<Value>> {
        let now = self.clock.now_ms();
        let sources = self
            .sources()?
            .into_iter()
            .filter(|s| s.kind == "calendar.system" && s.status != "revoked" && s.policy.store_text)
            .map(|s| s.source_id)
            .collect::<std::collections::BTreeSet<_>>();
        let mut schedule = Vec::new();
        for current in calendar
            .iter()
            .filter(|v| v.start < end && v.end >= start && sources.contains(&v.source_id))
            .take(64)
        {
            let id = sha256_hex(format!(
                "{}/{}/{}",
                current.source_id, current.calendar_id, current.key
            ));
            let event_id = self.event_id(&current.source_id, &current.key)?;
            let read = event_id.and_then(|id| {
                self.get_event(
                    &GetEventRequest {
                        event_id: id,
                        include: Some(vec![]),
                    },
                    client,
                )
                .ok()
            });
            let proof = read.filter(|event| {
                event.event.kind == "calendar.event"
                    && event.event.sensitivity == "normal"
                    && event
                        .event
                        .start
                        .as_deref()
                        .and_then(|t| self.clock.parse(t, false).ok())
                        == Some(current.start)
                    && event
                        .event
                        .end
                        .as_deref()
                        .and_then(|t| self.clock.parse(t, false).ok())
                        == Some(current.end)
                    && event.event.title.as_deref() == Some(current.title.as_str())
                    && current.modified.is_some()
                    && event.payload["source_modified_ms"].as_i64() == current.modified
                    && event.payload["calendar_id"] == current.calendar_id
                    && event.payload["status"] == "confirmed"
                    && current.confirmed
                    && !current.all_day
            });
            let briefing = proof
                .as_ref()
                .filter(|_| {
                    (now..=now + PREPARATION_HORIZON).contains(&current.start)
                        && !current.attendees.is_empty()
                })
                .map(|_| format!("与会者：{}", current.attendees.join("、")));
            let refs = if let Some(event) = proof {
                let reference = EvidenceRef {
                    revision: self.fingerprint_stored(&event.event.event_id)?,
                    id: event.event.event_id,
                    kind: event.event.kind,
                    span: None,
                };
                self.context_refs(std::iter::once(&reference))?
            } else {
                json!([])
            };
            schedule.push(json!({"id":format!("schedule:{}",&id[..24]),"title":current.title,"start":current.start,"end":current.end,
                "briefing":briefing,"refs":refs}));
        }
        schedule.sort_by_key(|v| v["start"].as_i64().unwrap_or_default());
        Ok(schedule)
    }

    fn delivery_attention(&self, client: &str, calendar: &[CalendarOccurrence]) -> Result<Value> {
        let now = self.clock.now_ms();
        let mut candidates = self.delivery_schedule(client, calendar, now, now+PREPARATION_HORIZON)?
            .into_iter().filter(|v| !v["briefing"].is_null() && v["start"].as_i64().is_some_and(|ms| ms>=now))
            .map(|v| json!({"id":v["id"],"kind":"meeting_prep","text":v["title"],"expires_at":v["start"],"needs_user_action":true,"refs":v["refs"]}))
            .collect::<Vec<_>>();
        for item in self
            .delivery_loops(client, Some("self"))?
            .into_iter()
            .filter(|v| v["confirmed"] == true && v["all_day"] != true)
        {
            if let Some(due) = item["due"]
                .as_i64()
                .filter(|t| (now..=now + 86_400_000).contains(t))
            {
                let id = format!("deadline:{}:{due}", item["id"].as_str().unwrap_or(""));
                candidates.push(json!({"id":id,"kind":"commitment_due","text":item["what"],"expires_at":due,"needs_user_action":true,"refs":item["refs"]}));
            }
        }
        candidates.sort_by_key(|v| v["expires_at"].as_i64().unwrap_or_default());
        let key = format!("delivery.attention/1:{}", self.clock.zone.local(now).date());
        let mut seen: Vec<String> = serde_json::from_value(self.wf_get(&key)?).unwrap_or_default();
        let mut items = Vec::new();
        for item in candidates {
            let id = item["id"].as_str().unwrap_or_default();
            if self.wf_get(&format!(
                "delivery.mute/1:{}",
                item["kind"].as_str().unwrap_or_default()
            ))? == true
            {
                continue;
            }
            if seen.iter().any(|v| v == id) {
                items.push(item);
            } else if seen.len() < 2 {
                seen.push(id.into());
                items.push(item);
            }
        }
        if !seen.is_empty() {
            self.wf_put(&key, &json!(seen))?;
        }
        Ok(json!({"items":items,"next_cursor":null}))
    }

    pub fn context_mute(&self, kind: &str) -> Result<Value> {
        if !matches!(kind, "meeting_prep" | "commitment_due") {
            return Err(invalid("unknown attention kind"));
        }
        self.wf_put(&format!("delivery.mute/1:{kind}"), &Value::Bool(true))?;
        Ok(json!({"ok":true}))
    }

    fn collaboration_candidate(&self, client: &str) -> Result<Profile> {
        let mut candidate = Profile::default();
        let mut lines = Vec::new();
        for id in ["G1", "G2", "G3", "G4", "B2", "B3"] {
            let Some(MemoryRecord::Entry(entry)) = self
                .memory_read(&ObjectKey::Entry(id.into()), client, Audience::External)?
                .map(|row| row.value)
            else {
                continue;
            };
            if entry.status != EntryStatus::Edited {
                continue;
            }
            let line = entry.entry.line.statement.trim();
            if line.is_empty()
                || line.contains(['\r', '\n', '@', '[', ']', '<', '>'])
                || line.contains("://")
            {
                continue;
            }
            candidate.entries.push((id.into(), entry.version));
            lines.push(format!("- {line}"));
        }
        candidate.text = if lines.is_empty() {
            "- 开始前核对目标、限制和交付格式。\n- 交付时说明已经验证的结果和还需要判断的事项。"
                .into()
        } else {
            lines.join("\n")
        };
        Ok(candidate)
    }

    fn delivery_profile(&self, client: &str) -> Result<Value> {
        let profile: Profile = serde_json::from_value(self.wf_get(PROFILE)?).unwrap_or_default();
        let candidate = self.collaboration_candidate(client)?;
        let authorized = !profile.text.is_empty()
            && profile
                .entries
                .iter()
                .all(|binding| candidate.entries.contains(binding));
        let preview_key = (!candidate.text.is_empty()
            && (profile.entries != candidate.entries || profile.text != candidate.text))
            .then(|| serde_json::to_vec(&candidate).map(sha256_hex))
            .transpose()?;
        Ok(
            json!({"version":profile.version,"text":if authorized { profile.text.as_str() } else { "" },
            "preview":candidate.text,"preview_key":preview_key}),
        )
    }

    pub fn publish_context_profile(
        &self,
        client: &str,
        preview: &str,
        expected: i64,
    ) -> Result<Value> {
        self.db.transaction(|| {
            let previous: Profile =
                serde_json::from_value(self.wf_get(PROFILE)?).unwrap_or_default();
            let mut candidate = self.collaboration_candidate(client)?;
            if expected != previous.version
                || candidate.text.is_empty()
                || preview != sha256_hex(serde_json::to_vec(&candidate)?)
            {
                return Err(TimelineError::Denied(
                    "collaboration_preview_changed".into(),
                ));
            }
            if previous.text != candidate.text || previous.entries != candidate.entries {
                candidate.version = previous.version + 1;
                self.wf_put(PROFILE, &serde_json::to_value(candidate)?)?;
            }
            self.delivery_profile(client)
        })
    }
}

fn required<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| invalid(&format!("missing {key}")))
}

/// Today shows where coverage was missing, not every unreadable moment: overlapping and adjacent
/// gaps (within a minute) merge, spans under five minutes drop, and an open gap ends at `until`.
/// At most 20 spans, newest last.
fn merged_gaps(ledger: &Value, until: i64) -> Vec<Value> {
    const MIN_MS: i64 = 5 * 60_000;
    let mut spans: Vec<(i64, i64, Value)> = ledger["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|step| step["gaps"].as_array())
        .flatten()
        .filter_map(|gap| {
            let start = gap["start"].as_i64()?;
            let end = gap["end"].as_i64().unwrap_or(until).max(start);
            Some((start, end, gap.clone()))
        })
        .collect();
    spans.sort_by_key(|(start, end, _)| (*start, *end));
    let mut merged: Vec<(i64, i64, Value)> = Vec::new();
    for (start, end, gap) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 + 60_000 && last.2["step"] == gap["step"] => last.1 = last.1.max(end),
            _ => merged.push((start, end, gap)),
        }
    }
    let kept: Vec<_> = merged
        .into_iter()
        .filter(|(start, end, _)| end - start >= MIN_MS)
        .map(|(start, end, mut gap)| {
            gap["start"] = json!(start);
            gap["end"] = if end >= until && gap["end"].is_null() { Value::Null } else { json!(end) };
            gap
        })
        .collect();
    let skip = kept.len().saturating_sub(20);
    kept.into_iter().skip(skip).collect()
}

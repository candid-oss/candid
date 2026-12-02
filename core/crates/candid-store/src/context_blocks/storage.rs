use super::*;
use crate::{
    db::{int, opt_text, text, RowExt},
    query::core::{
        fit, ClientContext, QResult,
    },
    query::context_tools::ContextPage,
    TimelineStore,
};
use serde_json::{json, Value};

pub(super) const DAY_MS: i64 = 86_400_000;
pub(super) const QUIET_MS: i64 = 5 * 60_000;
pub const CUT_JOB_KIND: &str = "context.cut";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DayBlocksRequest {
    pub date: String,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

pub(super) struct StoredBlock {
    pub rev: i64,
    pub input_key: String,
    pub draft: BlockDraft,
    pub reading: Option<Value>,
}

struct DaySlot {
    id: String,
    rev: Option<i64>,
    draft: Option<BlockDraft>,
}

impl TimelineStore {
    pub fn context_cut_account(&self, day: i64, cpu: i64, wall: i64) -> Result<()> {
        self.finished_work_account(CUT_JOB_KIND, &day.to_string(), "blocks/1", cpu, wall)
    }

    pub fn context_dirty_day(&self) -> Result<Option<(i64, i64)>> {
        // Coalesce foreground bursts until quiet/self-contained for replay, with an hour cap.
        // The due time belongs to recorded changes. Empty windows never register a deadline.
        let now = self.clock.now_ms();
        self.db.first(
            "SELECT day_ms,MIN(first_ms+3600000,last_ms+300000) AS due FROM block_dirty
           ORDER BY (due<=?) DESC, CASE WHEN due<=? THEN -day_ms ELSE due END LIMIT 1",
            &[int(now), int(now)],
            |r| (r.int(0), r.int(1)),
        )
    }

    pub fn seed_context_backfill(&self) -> Result<bool> {
        const KEY: &str = "blocks.backfill/1";
        if self.meta_value(KEY)?.is_some() {
            return Ok(false);
        }
        self.db.transaction(|| {
            // Migration is DDL-only. The first authorized maintenance pass seeds historical
            // dirty days without copying event bodies or running a model during open.
            self.db.execute("INSERT INTO block_dirty(day_ms,first_ms,last_ms)
              SELECT d,d,d+86400000 FROM (
                SELECT DISTINCT start_ms-((start_ms%86400000)+86400000)%86400000 AS d
                FROM events e JOIN sources s USING(source_id)
                WHERE e.start_ms IS NOT NULL AND e.time_basis<>'imported' AND s.status<>'revoked'
                  AND e.kind IN ('app.focus','window.focus','speech.segment','mail.message','ai.prompt','ai.turn','project.file_change'))
              WHERE 1 ON CONFLICT(day_ms) DO UPDATE SET first_ms=excluded.first_ms,last_ms=excluded.last_ms", &[])?;
            self.db.execute("INSERT INTO store_meta VALUES(?,'seeded')",&[text(KEY)])?;
            Ok(true)
        })
    }

    /// Rebuild one UTC work window, keeping the change atomic with consumption of its dirty range.
    /// Callers can also use it for a bounded replay on an isolated copy.
    pub fn refresh_context_blocks(&self, day: i64) -> Result<usize> {
        if day.rem_euclid(DAY_MS) != 0 || !(-62135596800000..253402300800000).contains(&day) {
            return Err(invalid("UTC day"));
        }
        let window = TimeRange {
            start_ms: day,
            end_ms: day + DAY_MS,
        };
        let snapshot = self.context_evidence_window(window)?;
        let timeline = BlockTimeline::in_window(
            &snapshot.evidence,
            &snapshot.interruptions,
            &snapshot.transitions,
            Some(window),
        )?;
        let dirty = self.db.first(
            "SELECT first_ms,last_ms FROM block_dirty WHERE day_ms=?",
            &[int(day)],
            |r| TimeRange {
                start_ms: r.int(0),
                end_ms: r.int(1),
            },
        )?;
        let slots = self.context_slots(day)?;
        let old_layout = slots
            .iter()
            .filter_map(|slot| {
                slot.draft
                    .as_ref()
                    .map(|draft| (&draft.id, &draft.layout_event_ids))
            })
            .collect::<BTreeMap<_, _>>();
        let previous = slots
            .iter()
            .filter_map(|row| row.draft.clone())
            .map(|mut draft| {
                draft.layout_event_ids.clear();
                draft
            })
            .collect::<Vec<_>>();
        let erased = slots
            .iter()
            .any(|slot| slot.rev.is_some() && slot.draft.is_none());
        let mut patch = timeline.recut(
            &previous,
            &[if erased {
                window
            } else {
                dirty.unwrap_or(window)
            }],
        )?;
        let layout_for = |range: TimeRange| {
            snapshot
                .layout
                .iter()
                .filter(|(time, _)| time.start_ms <= range.end_ms && time.end_ms >= range.start_ms)
                .map(|(_, id)| id.clone())
                .collect::<BTreeSet<_>>()
        };
        for draft in &mut patch.upserted {
            draft.layout_event_ids = layout_for(draft.time);
        }
        let touched = dirty.unwrap_or(window);
        for prior in &previous {
            if prior.time.start_ms > touched.end_ms
                || prior.time.end_ms < touched.start_ms
                || patch.removed_ids.contains(&prior.id)
                || patch.upserted.iter().any(|d| d.id == prior.id)
            {
                continue;
            }
            let new_layout = layout_for(prior.time);
            if old_layout
                .get(&prior.id)
                .is_some_and(|old| **old != new_layout)
            {
                let mut draft = prior.clone();
                draft.layout_event_ids = new_layout;
                patch.upserted.push(draft);
            }
        }
        let removed: BTreeSet<_> = patch
            .removed_ids
            .iter()
            .map(String::as_str)
            .chain(
                slots
                    .iter()
                    .filter(|row| row.rev.is_some() && row.draft.is_none())
                    .map(|row| row.id.as_str()),
            )
            .collect();
        let changed = removed.len() + patch.upserted.len();
        self.db.transaction(|| {
            for id in removed.iter().copied().chain(patch.upserted.iter().map(|b|b.id.as_str())) {
                self.db.execute("UPDATE blocks SET current_rev=NULL WHERE block_id=? AND current_rev IS NOT NULL",&[text(id)])?;
                self.db.execute("UPDATE jobs SET state='cancelled',lease_until_ms=NULL,error_code='source_changed',updated_ms=?
                    WHERE kind='context.read' AND input_ref=? AND state IN ('running','queued')",
                    &[int(self.clock.now_ms()),text(id)])?;
            }
            for id in &removed {
                self.record_change("block",id,"delete")?;
            }
            for mut draft in patch.upserted {
                // Preserve the same currently invalidated ID when its beginning still matches.
                // Previously retired IDs stay reserved even when a similar block reappears.
                let seed = draft.id.clone();
                let mut suffix=1;
                while slots.iter().any(|row|row.id==draft.id && row.rev.is_none()) {
                    draft.id=format!("block:{}",crate::sha256_hex(format!("{seed}/{suffix}")));
                    suffix+=1;
                }
                self.append_context_revision(day,&draft,None,None)?;
                self.record_change("block",&draft.id,"update")?;
            }
            self.db.execute("DELETE FROM block_dirty WHERE day_ms=?",&[int(day)])?;
            Ok(changed)
        })
    }

    fn context_slots(&self, day: i64) -> Result<Vec<DaySlot>> {
        self.db.query(
            "SELECT b.block_id,b.current_rev,r.draft_json
             FROM blocks b LEFT JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev
             WHERE b.day_ms=? ORDER BY b.start_ms,b.block_id",
            &[int(day)],|r|(r.text(0),r.opt_int(1),r.opt_text(2))
        )?.into_iter().map(|(id,rev,draft)|{
            Ok(DaySlot{id,rev,draft:draft.map(|raw|serde_json::from_str(&raw)).transpose()?})
        }).collect()
    }

    /// Must be inside the cut or job-publication transaction.
    pub(super) fn append_context_revision(
        &self,
        day: i64,
        draft: &BlockDraft,
        reading: Option<&Value>,
        model_key: Option<&str>,
    ) -> Result<i64> {
        let id = &draft.id;
        let draft_json = crate::json::canonical_of(draft);
        let input_key = crate::sha256_hex(&draft_json);
        let last = self.db.first(
            "SELECT last_rev FROM blocks WHERE block_id=?",
            &[text(id)],
            |r| r.int(0),
        )?;
        if last.is_none() {
            self.db.execute(
                "INSERT INTO blocks VALUES(?,?,?,?,0,NULL)",
                &[
                    text(id),
                    int(day),
                    int(draft.time.start_ms),
                    int(draft.time.end_ms),
                ],
            )?;
        }
        let rev = last.unwrap_or(0) + 1;
        self.db.execute("INSERT INTO block_revisions(block_id,rev,created_ms,input_key,draft_json,reading_json,model_key) VALUES(?,?,?,?,?,?,?)",
            &[text(id),int(rev),int(self.clock.now_ms()),text(input_key),text(draft_json),
              opt_text(reading.map(crate::json::canonical).as_deref()),opt_text(model_key)])?;
        for (ord, member) in draft.members.iter().enumerate() {
            for event in &member.raw_event_ids {
                self.db.execute(
                    "INSERT INTO block_evidence VALUES(?,?,?,?,?,?)",
                    &[
                        text(id),
                        int(rev),
                        int(ord as i64),
                        text(event),
                        text(&member.reference.kind),
                        text(&member.reference.id),
                    ],
                )?;
            }
        }
        for event in &draft.layout_event_ids {
            self.db.execute(
                "INSERT INTO block_evidence VALUES(?,?,-1,?,'layout',?)",
                &[text(id), int(rev), text(event), text(event)],
            )?;
        }
        self.db.execute(
            "UPDATE blocks SET start_ms=?,end_ms=?,last_rev=?,current_rev=? WHERE block_id=?",
            &[
                int(draft.time.start_ms),
                int(draft.time.end_ms),
                int(rev),
                int(rev),
                text(id),
            ],
        )?;
        Ok(rev)
    }

    pub(super) fn context_current(&self, id: &str) -> Result<Option<StoredBlock>> {
        let row = self.db.first(
            "SELECT r.rev,r.input_key,r.draft_json,r.reading_json FROM blocks b
                 JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev
                 WHERE b.block_id=? AND r.invalidated=0 AND r.draft_json IS NOT NULL",
            &[text(id)],
            |r| (r.int(0), r.text(1), r.text(2), r.opt_text(3)),
        )?;
        row.map(|(rev, input_key, draft, reading)| {
            Ok(StoredBlock {
                rev,
                input_key,
                draft: serde_json::from_str(&draft)?,
                reading: reading.map(|raw| serde_json::from_str(&raw)).transpose()?,
            })
        })
        .transpose()
    }

    /// Provenance handoff for derived records. The rev is immutable and the permitted members
    /// are checked against current authorization even when this is an older surviving revision.
    pub fn context_block_event_ids(
        &self,
        id: &str,
        revision: i64,
        client_id: &str,
    ) -> Result<Option<Vec<String>>> {
        let Some((ctx, false)) = self.load_client(client_id)? else {
            return Ok(None);
        };
        let ids = self.db.query("SELECT DISTINCT be.event_id FROM block_evidence be JOIN block_revisions r USING(block_id,rev)
          WHERE be.block_id=? AND be.rev=? AND r.invalidated=0 ORDER BY be.event_id",
          &[text(id),int(revision)],|r|r.text(0))?.into_iter().collect::<BTreeSet<_>>();
        if ids.is_empty() || !self.context_may_read(&ctx, &ids)? {
            return Ok(None);
        }
        Ok(Some(ids.into_iter().collect()))
    }

    /// Whether `client` may still read every event a block revision was cut from. Unlike
    /// [`Self::context_block_event_ids`] this ignores whether the revision's reading was invalidated:
    /// a block being recut keeps its events, and only their visibility decides whether what was
    /// written from them may still be shown (docs/specs/memory-runtime.md).
    pub(crate) fn context_block_events_readable(&self, id: &str, revision: i64, client_id: &str) -> Result<bool> {
        let Some((ctx, false)) = self.load_client(client_id)? else {
            return Ok(false);
        };
        let ids = self
            .db
            .query("SELECT DISTINCT event_id FROM block_evidence WHERE block_id=? AND rev=?", &[text(id), int(revision)], |r| r.text(0))?
            .into_iter()
            .collect::<BTreeSet<_>>();
        Ok(!ids.is_empty() && self.context_may_read(&ctx, &ids)?)
    }

    fn context_may_read(&self, ctx: &ClientContext, ids: &BTreeSet<String>) -> Result<bool> {
        let local = self.db.scalar(
            "SELECT COUNT(*) FROM clients WHERE client_id=? AND transport='internal'",
            &[text(&ctx.id)],
        )? > 0;
        Ok(
            ctx.scope.derived
                && ctx.scope.text
                && self.context_event_ids(ctx, ids, !local)? == *ids,
        )
    }

    /// The latest current blocks overlapping `[start, end)` that `ctx` may read, newest end first, at most `max`:
    /// (start, end, reading). For the menu bar and floating ball glance (docs/specs/memory-runtime.md#status-glance).
    pub(crate) fn recent_blocks(&self, ctx: &ClientContext, start: i64, end: i64, max: usize) -> Result<Vec<(i64, i64, Option<Value>)>> {
        if !(ctx.scope.derived && ctx.scope.text) {
            return Ok(Vec::new());
        }
        let ids = self.db.query(
            "SELECT block_id FROM blocks WHERE current_rev IS NOT NULL AND start_ms<? AND end_ms>? ORDER BY end_ms DESC,block_id LIMIT 40",
            &[int(end), int(start)],
            |r| r.text(0),
        )?;
        let mut out = Vec::new();
        for id in ids {
            let Some(block) = self.context_current(&id)? else { continue };
            let refs = all_events(&block.draft);
            if refs.is_empty() || !self.context_may_read(ctx, &refs)? {
                continue;
            }
            out.push((block.draft.time.start_ms, block.draft.time.end_ms, block.reading));
            if out.len() >= max {
                break;
            }
        }
        Ok(out)
    }

    pub fn day_blocks(&self, req: &DayBlocksRequest, client_id: &str) -> Result<Value> {
        self.read_day_blocks(req, client_id, "blocks", None, |block| Ok(projection(block)))
    }

    pub(crate) fn day_blocks_wire(&self, req: &DayBlocksRequest, client_id: &str) -> Result<Value> {
        self.read_day_blocks(req, client_id, "items", None, |block| self.wire_projection(block))
    }

    /// A compact page for a larger response, fitted to `bytes`: each block keeps its first `EMBEDDED_REFS`
    /// references (`ref_count` still gives the total; `day_blocks` returns them all), and `next_cursor`
    /// continues through `day_blocks`. A real block cites about fifty records, ~10 KB of references.
    pub(crate) fn day_blocks_wire_within(&self, req: &DayBlocksRequest, client_id: &str, bytes: i64) -> Result<Value> {
        const EMBEDDED_REFS: usize = 12;
        self.read_day_blocks(req, client_id, "items", Some(bytes), |block| {
            let mut wire = self.wire_projection(block)?;
            if let Some(refs) = wire["refs"].as_array_mut() {
                refs.truncate(EMBEDDED_REFS);
            }
            Ok(wire)
        })
    }

    /// The day's blocks as the timeline draws them (docs/specs/local-channel.md#local-channel): times, the block's name and
    /// main line, its steps, outputs, pending and side topics as plain sentences, and no references (evidence is
    /// opened through `day_blocks` or `context_reference`). `extra` adds App-side fields such as the window label.
    pub(crate) fn day_blocks_timeline_within(
        &self,
        req: &DayBlocksRequest,
        client_id: &str,
        bytes: i64,
        extra: impl Fn(&mut Value),
    ) -> Result<Value> {
        self.read_day_blocks(req, client_id, "items", Some(bytes), |block| {
            let mut view = timeline_projection(block);
            extra(&mut view);
            Ok(view)
        })
    }

    fn read_day_blocks(
        &self,
        req: &DayBlocksRequest,
        client_id: &str,
        list_key: &str,
        budget: Option<i64>,
        project: impl Fn(&StoredBlock) -> Result<Value>,
    ) -> Result<Value> {
        self.audited(
            "day_blocks",
            client_id,
            req,
            |value: &Value| value[list_key].as_array().map(|items| items.len() as i64),
            |ctx| self.day_blocks_page(req, ctx, list_key, budget, project),
        )
    }

    fn day_blocks_page(
        &self,
        req: &DayBlocksRequest,
        ctx: &ClientContext,
        list_key: &str,
        budget: Option<i64>,
        project: impl Fn(&StoredBlock) -> Result<Value>,
    ) -> QResult<Value> {
        let date = chrono::NaiveDate::parse_from_str(&req.date, "%Y-%m-%d")
            .ok().filter(|date| req.date.len() == 10 && date.format("%Y-%m-%d").to_string() == req.date)
            .ok_or_else(|| invalid("calendar date"))?;
        let start = self.clock.zone.day_start(date);
        let end = self.clock.zone.day_start(date.succ_opt().ok_or_else(|| invalid("calendar date"))?);
        let limit = req.limit.unwrap_or(50).clamp(1, 200);
        let latest = self.db.scalar("SELECT COALESCE(MAX(seq),0) FROM changes", &[])?;
        let page = ContextPage::open("day_blocks", &ctx.id, (start, end, limit, list_key), req.cursor.as_deref(), latest)?;
        let (after_at, after_id) = page.after().unwrap_or((i64::MIN, ""));
        let mut items = Vec::new();
        if ctx.scope.derived && ctx.scope.text {
            // A cut or reading published after the first page belongs to a fresh query.
            // Invalidated/deleted revisions disappear even from an existing snapshot.
            let rows = self.db.query(
                "SELECT b.block_id,b.start_ms FROM blocks b
                 WHERE b.current_rev IS NOT NULL AND b.start_ms<? AND b.end_ms>? AND (b.start_ms,b.block_id)>(?,?)
                   AND NOT EXISTS (
                     SELECT 1 FROM changes c WHERE c.seq>? AND c.entity='block' AND c.entity_id=b.block_id
                   )
                 ORDER BY b.start_ms,b.block_id",
                &[int(end), int(start), int(after_at), text(after_id), int(page.snapshot())],
                |r| (r.text(0), r.int(1)),
            )?;
            for (id, at) in rows {
                let Some(block) = self.context_current(&id)? else { continue; };
                let refs = all_events(&block.draft);
                if refs.is_empty() || !self.context_may_read(ctx, &refs)? {
                    continue;
                }
                items.push((at, id, project(&block)?));
                if items.len() > limit {
                    break;
                }
            }
        }
        let candidates = &items[..limit.min(items.len())];
        let build = |kept: &[(i64, String, Value)]| {
            let next = if kept.len() < items.len() {
                kept.last().map(|(at, id, _)| page.cursor_after(*at, id))
            } else {
                None
            };
            let mut response = json!({
                (list_key): kept.iter().map(|(_, _, item)| item).collect::<Vec<_>>(),
                "next_cursor": next,
            });
            if kept.len() < candidates.len() {
                response["truncated_by_size"] = json!(true);
            }
            response
        };
        let budget = budget.map_or(ctx.scope.max_result_bytes, |b| b.min(ctx.scope.max_result_bytes));
        let (kept, _) = fit(candidates, budget, build)?;
        if kept.is_empty() && !items.is_empty() {
            return Err(TimelineError::Denied("max_result_bytes_too_small".into()).into());
        }
        Ok(build(&kept))
    }
}

pub(super) fn all_events(draft: &BlockDraft) -> BTreeSet<String> {
    draft
        .members
        .iter()
        .flat_map(|member| member.raw_event_ids.iter().cloned())
        .chain(draft.layout_event_ids.iter().cloned())
        .collect()
}

fn projection(block: &StoredBlock) -> Value {
    let d = &block.draft;
    let refs = d.members.iter().map(|member| &member.reference).collect::<BTreeSet<_>>();
    let mut view = block.reading.clone().unwrap_or_else(|| json!({
        "main": null, "steps": [], "links": [], "outputs": [], "side": [],
        "pending": [], "new": [], "uncited": d.members.len(),
    }));
    view["title"] = json!(block.reading.as_ref().and_then(block_title));
    view["id"] = json!(d.id);
    view["revision"] = json!(block.rev);
    view["start"] = json!(d.time.start_ms);
    view["end"] = json!(d.time.end_ms);
    view["sources"] = json!(d.sources);
    view["refs"] = json!(refs.iter().take(64).collect::<Vec<_>>());
    view["ref_count"] = json!(refs.len());
    view["threads"] = json!([]);
    view["status"] = json!("draft");
    view
}

/// One timeline row: no references, only the sentences a person reads.
fn timeline_projection(block: &StoredBlock) -> Value {
    let d = &block.draft;
    let reading = block.reading.as_ref();
    let field = |key: &str| reading.and_then(|r| r[key].as_array()).cloned().unwrap_or_default();
    let statements = |key: &str| field(key).iter().filter_map(|row| row["statement"].as_str().map(str::to_string)).collect::<Vec<_>>();
    let main = reading.and_then(|r| r["main"]["statement"].as_str());
    json!({
        "id": d.id,
        "revision": block.rev,
        "start": d.time.start_ms,
        "end": d.time.end_ms,
        "sources": d.sources,
        "read": main.is_some(),
        "title": reading.and_then(block_title),
        "main": main,
        "steps": statements("steps"),
        "outputs": field("outputs").iter().filter_map(|row| Some(json!({"kind": row["kind"].as_str()?, "statement": row["statement"].as_str()?}))).collect::<Vec<_>>(),
        "pending": statements("pending"),
        "side": field("side").iter().filter_map(|row| Some(json!({"topic": row["topic"].as_str()?, "count": row["count"].as_i64().unwrap_or(1)}))).collect::<Vec<_>>(),
    })
}

/// The block's name: the reading's own title, or for a reading made before titles existed, the first sentence of
/// its main line when it is short enough, else its first clause, else its first characters.
pub(crate) fn block_title(reading: &Value) -> Option<String> {
    use super::reader::TITLE_CHARS;
    if let Some(title) = reading["title"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
        return Some(title.to_string());
    }
    let main = reading["main"]["statement"].as_str()?.trim();
    let sentence = main.split(['。', '！', '？', '；', '!', '?', ';', '\n']).next()?.trim();
    // 「在 ChatGPT 中推进……」: where it happened is the lane's app icons; the name is what was done.
    let sentence = strip_place(sentence);
    let fits = |s: &str| (2..=TITLE_CHARS).contains(&s.chars().count());
    if fits(sentence) {
        return Some(sentence.to_string());
    }
    let clause = sentence.split(['，', ',', '：', ':', '并']).next().map(str::trim).unwrap_or(sentence);
    if fits(clause) {
        return Some(clause.to_string());
    }
    // Too long: cut at the last space inside the limit, so a word is not split; else mark the cut.
    let head: String = clause.chars().take(TITLE_CHARS).collect();
    if clause.chars().nth(TITLE_CHARS) == Some(' ') {
        return Some(head.trim_end().to_string());
    }
    match head.rfind(' ').map(|i| head[..i].trim_end()) {
        Some(words) if words.chars().count() >= 4 => Some(words.to_string()),
        _ => (!clause.is_empty()).then(|| clause.chars().take(TITLE_CHARS - 1).collect::<String>() + "…"),
    }
}

/// Drops a leading 「在 X 中/里/上」 (X at most 16 characters) when something follows it.
fn strip_place(sentence: &str) -> &str {
    let Some(rest) = sentence.strip_prefix('在') else { return sentence };
    for (i, c) in rest.char_indices().take(18) {
        if matches!(c, '中' | '里' | '上') && i > 0 {
            let tail = rest[i + c.len_utf8()..].trim_start();
            if tail.chars().count() >= 2 { return tail; }
        }
    }
    sentence
}

impl TimelineStore {
    pub(crate) fn context_linked_block(&self, id: &str, revision: i64, client: &str) -> Result<Option<Value>> {
        let Some(block) = self.context_current(id)? else { return Ok(None) };
        if block.rev != revision || self.context_block_event_ids(id, revision, client)?.is_none() {
            return Ok(None);
        }
        self.wire_projection(&block).map(Some)
    }

    fn wire_projection(&self, block: &StoredBlock) -> Result<Value> {
        let mut view = projection(block);
        let main = view["main"].take();
        view["main"] = main["statement"].clone();
        if let Some(refs) = main.get("refs") {
            view["main_refs"] = refs.clone();
        }

        // A raw record can carry a numbered source revision even though the stored I1a
        // reference uses a fingerprint. Only use that number for the matching fingerprint.
        let numbered = self
            .db
            .query(
                "SELECT DISTINCT e.event_id,json_extract(e.payload_json,'$.revision')
             FROM block_evidence be JOIN events e
               ON e.event_id=be.event_id AND e.event_id=be.object_id AND e.kind=be.object_kind
             WHERE be.block_id=? AND be.rev=?
               AND json_type(e.payload_json,'$.revision')='integer'
               AND json_extract(e.payload_json,'$.revision')>0",
                &[text(&block.draft.id), int(block.rev)],
                |r| (r.text(0), r.int(1)),
            )?
            .into_iter()
            .map(|(id, number)| {
                let fingerprint = self.fingerprint_stored(&id)?;
                Ok((id, (fingerprint, number)))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;

        public_references(&mut view, &numbered);
        Ok(view)
    }
}

// The wire keeps an integer for existing decoders and the I1a content fingerprint
// for exact resolution. A numbered source revision takes precedence over the fallback.
pub(crate) fn public_references(value: &mut Value, numbered_revisions: &BTreeMap<String, (String, i64)>) {
    match value {
        Value::Object(fields)
            if fields.get("revision").is_some_and(Value::is_string)
                && fields.contains_key("id")
                && fields.contains_key("kind") =>
        {
            let Some(Value::String(identity)) = fields.remove("revision") else {
                unreachable!("matched a string revision");
            };
            let numbered = fields["id"]
                .as_str()
                .and_then(|id| numbered_revisions.get(id))
                .filter(|(fingerprint, _)| fingerprint == &identity)
                .map(|(_, number)| *number);
            let decimal = identity
                .parse::<i64>()
                .ok()
                .filter(|value| *value > 0 && value.to_string() == identity);
            fields.insert("revision".into(), json!(numbered.or(decimal).unwrap_or(1)));
            if decimal.is_none() {
                fields.insert("revision_fingerprint".into(), Value::String(identity));
            }
            if fields.get("span").is_some_and(Value::is_null) {
                fields.remove("span");
            }
        }
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|v| public_references(v, numbered_revisions)),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|v| public_references(v, numbered_revisions)),
        _ => {}
    }
}

#[cfg(test)]
mod wire_reference_tests {
    use super::*;

    #[test]
    fn block_title_prefers_the_reading_then_the_main_lines_first_words() {
        let main = |text: &str| json!({"title": null, "main": {"statement": text, "refs": []}});
        assert_eq!(block_title(&json!({"title": "设计评审", "main": {"statement": "评审通过横向方案。"}})).as_deref(), Some("设计评审"));
        assert_eq!(block_title(&main("排查今天页加载失败。找到原因：结果超过上限。")).as_deref(), Some("排查今天页加载失败"));
        assert_eq!(block_title(&main("和设计组定首页方向，决定保留横向时间线")).as_deref(), Some("和设计组定首页方向"));
        assert_eq!(block_title(&main("在 ChatGPT 中推进 respec-v2 M 卡片工作")).as_deref(), Some("推进 respec-v2"));
        assert_eq!(block_title(&main("在 ChatGPT 中优化 voxt 悬浮球 UI 并讨论后端技术栈")).as_deref(), Some("优化 voxt 悬浮球"));
        assert_eq!(block_title(&main("在 Claude 中讨论 TCAD 论文实验优化与收尾")).as_deref(), Some("讨论 TCAD"));
        assert!(block_title(&main("在 ChatGPT 里讨论 kernel 计时方案的细节")).unwrap().chars().count() <= TITLE_CHARS_FOR_TEST);
        assert!(block_title(&json!({"title": null, "main": null})).is_none());
    }
    const TITLE_CHARS_FOR_TEST: usize = super::super::reader::TITLE_CHARS;

    #[test]
    fn wire_reference_preserves_numeric_versions_and_opaque_fingerprints() {
        let hash = format!("{:064}", 7);
        let mut value = json!({
            "main_refs": [{"id":"synthetic-a","kind":"app.focus","revision":hash,"span":null}],
            "links": [{"from":[{"id":"synthetic-b","kind":"message","revision":hash}],
                       "to":[{"id":"synthetic-c","kind":"message","revision":"12","span":{"start":0,"end":3}}]}],
            "refs": [{"id":"synthetic-d","kind":"message","revision":17}]
        });
        let numbered = BTreeMap::from([
            ("synthetic-a".to_string(), (hash.clone(), 3)),
            ("synthetic-b".to_string(), (format!("{:064}", 8), 5)),
        ]);
        public_references(&mut value, &numbered);
        assert_eq!(
            value,
            json!({
                "main_refs": [{"id":"synthetic-a","kind":"app.focus","revision":3,"revision_fingerprint":hash}],
                "links": [{"from":[{"id":"synthetic-b","kind":"message","revision":1,"revision_fingerprint":hash}],
                           "to":[{"id":"synthetic-c","kind":"message","revision":12,"span":{"start":0,"end":3}}]}],
                "refs": [{"id":"synthetic-d","kind":"message","revision":17}]
            })
        );
    }
}
impl TimelineStore {
    /// Memory consumes exact current revisions and their complete, authorized member references.
    pub(crate) fn memory_block_input(
        &self,
        id: &str,
        revision: i64,
        client: &str,
    ) -> Result<Option<(Value, BlockDraft, Vec<String>)>> {
        let Some(block) = self.context_current(id)? else { return Ok(None) };
        if block.rev != revision {
            return Ok(None);
        }
        let Some(events) = self.context_block_event_ids(id, revision, client)? else {
            return Ok(None)
        };
        Ok(Some((projection(&block), block.draft, events)))
    }

    pub(crate) fn memory_events_visible(
        &self,
        client: &str,
        ids: &BTreeSet<String>,
    ) -> Result<bool> {
        let Some((ctx, false)) = self.load_client(client)? else { return Ok(false) };
        self.context_may_read(&ctx, ids)
    }
}

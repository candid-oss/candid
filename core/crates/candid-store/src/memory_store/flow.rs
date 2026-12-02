//! The understanding step as a fixed workflow: prepare (a batch of block readings and the current entries) →
//! one summary-role model call → complete (check provenance, stage, publish). The model never calls tools:
//! it cites numbered evidence, the core turns that into entry drafts and publishes them through the same
//! stage/finish path every memory write uses. See docs/specs/memory-runtime.md#fixed-flow.
use super::{
    dispatch::{MemoryJob, MemoryJobInput},
    runs::{MemoryDestination, MemoryPlan},
    MemoryRecord,
};
use crate::{
    context_blocks::EvidenceRef,
    db::{text, RowExt},
    memory_rules::{
        Assertion, Audience, BlockReading, BlockRevision, EntryDraft, FinishMemoryRun,
        MemoryProposal, ObjectKey,
    },
    sha256_hex, ClientScope, Result, TimelineError, TimelineStore,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const STEP: &str = "memory-organize";
const CLIENT: &str = "Candid Memory — internal";
const CODES: [(&str, &str); 4] = [
    ("A1", "你现在的身份与角色是什么？"),
    ("A2", "你正在进行哪些事，各自进展到哪？"),
    ("A3", "和你往来的人是谁，什么关系？"),
    ("A4", "你答应别人的、别人答应你的有哪些？"),
];
/// Blocks (jobs) read in one call, and extra blocks that carry the evidence of the current entries.
const BATCH: usize = 48;
const CONTEXT_BLOCKS: usize = 24;
const CARRIED_REFS: usize = 160;
const PEOPLE: usize = 14;
const BLOCK_CHARS: usize = 1800;

fn bad(m: &str) -> TimelineError {
    TimelineError::InvalidInput(m.into())
}

struct Aliases {
    by_ref: BTreeMap<EvidenceRef, usize>,
    list: Vec<EvidenceRef>,
}

impl Aliases {
    fn tag(&mut self, refs: &[EvidenceRef]) -> String {
        let mut tags = Vec::new();
        for r in refs.iter().take(3) {
            let next = self.list.len();
            let i = *self.by_ref.entry(r.clone()).or_insert_with(|| {
                self.list.push(r.clone());
                next
            });
            tags.push(format!("e{}", i + 1));
        }
        if tags.is_empty() { String::new() } else { format!(" [{}]", tags.join(" ")) }
    }
}

fn clock_text(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(ms).single().map_or_else(String::new, |t| t.format("%m-%d %H:%M").to_string())
}

fn render_block(reading: &BlockReading<EvidenceRef>, aliases: &mut Aliases) -> String {
    let mut out = format!("# 块 {} · {}–{}\n", reading.block.id.chars().take(8).collect::<String>(), clock_text(reading.start), clock_text(reading.end));
    fn line(label: &str, a: &Assertion<EvidenceRef>, out: &mut String, aliases: &mut Aliases) {
        out.push_str(&format!("{label}{}{}\n", a.statement, aliases.tag(&a.refs)));
    }
    if let Some(main) = &reading.main {
        line("主线：", main, &mut out, aliases);
    }
    for step in &reading.steps {
        line("- ", step, &mut out, aliases);
    }
    for o in &reading.outputs {
        line(&format!("产出（{}）：", o.kind), &o.claim, &mut out, aliases);
    }
    for s in &reading.side {
        out.push_str(&format!("旁支：{}（{} 次）{}\n", s.topic, s.count, aliases.tag(&s.refs)));
    }
    for p in &reading.pending {
        line("待办：", p, &mut out, aliases);
    }
    if out.chars().count() > BLOCK_CHARS {
        out = out.chars().take(BLOCK_CHARS).collect::<String>() + "…\n";
    }
    out
}

const PROMPT: &str = "你在为一个人维护「关于我」：Candid 对这个人的认识。下面是他最近的活动块读数和往来的人名单，每条带证据编号 [e12]；还有已有的认识。\n\
请写出或更新下面四条认识，只写证据直接支持的内容：\n\
A1 他现在的身份与角色：职业、所在组织、职位、在团队里的位置。从证据里的组织名、项目名、职称、课题推断，写具体的名字；除非实在没有更具体的依据，不要用「研究者」「工程师」这类泛称。\n\
A2 他正在进行的事：工作项目、个人事务、在学的东西，各自进展到哪。\n\
A3 和他往来的人：先看【往来的人】名单（名字｜渠道｜消息数｜最近一天，带证据编号），再结合读数，挑 3 到 8 位往来最多或最重要的，每人一句：名字、渠道、关系或事由（读数里说了才写）、多频繁。名单里有的人必须直接用名单上的名字和证据编号；只有群名或昵称而看不出是谁的，不写。\n\
A4 他答应别人的、别人答应他的，谁在等谁：写成「谁对谁、做什么、什么时候」；他单方面在等一个工具或结果不算别人答应他。\n\
具体度要求（不达标就是失败）：\n\
· 每条必须落到具体的名字：人名、项目或课题名、组织名、会议或群的名字、工具名；不允许只写「与多人互动」「涉及研究、合同和事务」「多个项目」这类类别清单。\n\
· A1 写成「谁，在哪个组织，担任什么角色，在做什么课题」；A2 每个项目一句：项目名、现在做到哪一步、下一步或卡在哪；A3 每人一句：名字、和他是什么关系或在聊什么事、哪个渠道、多频繁；A4 每句：谁对谁、答应了什么、什么时候。\n\
· 读数里没有具体名字的内容，宁可不写，也不要用泛称顶替。\n\
规则：\n\
1. 每句话至少引用一个下面出现过的证据编号，不要编造编号。\n\
2. 往来只能证明往来发生过，不能推出别人的想法、处境或性格；只出现在屏幕上的内容不等于他做了或说了。\n\
3. 已有认识里仍成立的句子保留（沿用它的证据编号），有变化就改写，被新证据否定的去掉。\n\
4. 没有依据的条目整条省略；宁缺毋滥。写具体的名字、项目、时间，不写空话。\n\
5. 每条：line 是一句话概括（不超过 40 字）；sentences 是 2 到 6 句有据的陈述，所有句子合计不超过 360 字。\n\
只输出 JSON：{\"entries\":[{\"id\":\"A1\",\"line\":\"…\",\"sentences\":[{\"text\":\"…\",\"refs\":[\"e1\",\"e4\"]}]}]}";

impl TimelineStore {
    /// An old entry's own evidence may be cited again when the event still exists unchanged, is readable by the
    /// reader and, for a cloud model, comes from an authorized source.
    fn memory_carry_ok(
        &self,
        r: &EvidenceRef,
        client: &str,
        remote: bool,
        approved: &dyn Fn(&[String]) -> bool,
    ) -> Result<bool> {
        if matches!(r.kind.as_str(), "block" | "entry" | "thread" | "observation" | "note" | "message") {
            return Ok(false);
        }
        let Some((source, sensitivity)) = self.db.first(
            "SELECT source_id,sensitivity FROM events WHERE event_id=?",
            &[text(&r.id)],
            |row| (row.text(0), row.text(1)),
        )?
        else {
            return Ok(false);
        };
        if sensitivity != "normal" || (remote && !approved(&[source])) {
            return Ok(false);
        }
        if self.fingerprint_stored(&r.id).map_or(true, |f| f != r.revision) {
            return Ok(false);
        }
        self.memory_events_visible(client, &BTreeSet::from([r.id.clone()]))
    }

    /// Who the user deals with, from the messages of the blocks in this call: one line per person with channel,
    /// message counts, the last day and two citable messages. Group chats count each sender separately.
    fn people_section(&self, refs: &BTreeMap<String, EvidenceRef>, aliases: &mut Aliases) -> Result<String> {
        struct Who {
            channel: String,
            theirs: usize,
            mine: usize,
            last: i64,
            sample: Vec<EvidenceRef>,
        }
        let ids: Vec<&String> = refs.keys().collect();
        let mut people: BTreeMap<(String, String), Who> = BTreeMap::new();
        for chunk in ids.chunks(400) {
            let marks = vec!["?"; chunk.len()].join(",");
            let params: Vec<_> = chunk.iter().map(|id| text(id.as_str())).collect();
            let rows = self.db.query(
                &format!(
                    "SELECT m.message_id,m.actor,COALESCE(m.sender,''),m.sent_ms,c.kind,COALESCE(c.app,''),COALESCE(c.title,'')
                     FROM messages m JOIN conversations c ON c.conversation_id=m.conversation_id
                     WHERE c.kind IN ('chat','mail','meeting') AND m.message_id IN ({marks})"
                ),
                &params,
                |r| (r.text(0), r.text(1), r.text(2), r.int(3), r.text(4), r.text(5), r.text(6)),
            )?;
            for (id, actor, sender, at, kind, app, title) in rows {
                // Someone's own messages belong to the person they were sent to: the chat's title.
                let name = if actor == "other" && !sender.is_empty() { sender } else { title };
                if name.trim().is_empty() {
                    continue;
                }
                let channel = if app.is_empty() { kind } else { app };
                let who = people.entry((name, channel.clone())).or_insert(Who { channel, theirs: 0, mine: 0, last: 0, sample: Vec::new() });
                if actor == "self" { who.mine += 1 } else { who.theirs += 1 }
                who.last = who.last.max(at);
                if who.sample.len() < 2 {
                    if let Some(r) = refs.get(&id) {
                        who.sample.push(r.clone());
                    }
                }
            }
        }
        let mut ranked: Vec<_> = people.into_iter().collect();
        ranked.sort_by_key(|(_, w)| std::cmp::Reverse(w.theirs + w.mine));
        let mut out = String::new();
        for ((name, _), w) in ranked.into_iter().take(PEOPLE) {
            out.push_str(&format!(
                "- {name}｜{}｜对方 {} 条、你 {} 条｜最近 {}{}\n",
                w.channel,
                w.theirs,
                w.mine,
                clock_text(w.last),
                aliases.tag(&w.sample)
            ));
        }
        if out.is_empty() {
            out.push_str("（这些块里没有聊天或邮件）\n");
        }
        Ok(out)
    }

    pub(crate) fn memory_flow_prepare(&self, job: &Value) -> Result<Value> {
        let _memo = crate::context_blocks::VisibilityMemo::enter();
        let c = self.model_config()?;
        let a = c["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["role"] == "summary" && a["model"].is_object())
            .ok_or_else(|| bad("waiting_model"))?;
        let provider = c["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["provider_id"] == a["model"]["provider_id"] && p["enabled"] == true)
            .ok_or_else(|| bad("waiting_model"))?;
        let url = provider["base_url"].as_str().unwrap_or("");
        let remote = !crate::is_loopback(url);
        if remote && !url.starts_with("https://") {
            return Err(bad("waiting_destination"));
        }
        let dest = if remote {
            MemoryDestination::Remote { provider: provider["provider_id"].as_str().unwrap_or("").into() }
        } else {
            MemoryDestination::OnDevice
        };
        let client = self.internal_client(
            CLIENT,
            &ClientScope { propose: false, writes: vec!["memory".into()], ..ClientScope::unbounded() },
        )?;
        let runtime_config = format!("memory-flow/1:{}", sha256_hex(c.to_string()));
        let approved = |sources: &[String]| {
            !remote
                || self
                    .automation_config()
                    .is_ok_and(|cfg| sources.iter().all(|s| cfg.remote_sources.contains(s)))
        };
        let all = self.memory_jobs()?;
        let main = all
            .iter()
            .find(|j| j.id == job["id"].as_str().unwrap_or(""))
            .cloned()
            .ok_or_else(|| bad("source_or_configuration_changed"))?;
        let mut input: MemoryJobInput = self.memory_job_input(&client, &main, dest.clone(), runtime_config.clone())?;
        if !approved(&input.sources) {
            return Err(bad("waiting_authorization"));
        }
        let mut batch: Vec<MemoryJob> = vec![main.clone()];
        for extra in all.iter().filter(|j| j.id != main.id) {
            if batch.len() >= BATCH {
                break;
            }
            if let Ok(more) = self.memory_job_input(&client, extra, dest.clone(), runtime_config.clone()) {
                if approved(&more.sources) && self.merge_memory_job(&mut input, extra, more) {
                    batch.push(extra.clone());
                }
            }
        }
        // Only the four entries are written; thread and observation slots stay unused.
        input.plan.writes.retain(|w| matches!(&w.object, ObjectKey::Entry(_)));
        input.plan.inputs.retain(|r| r.kind == "entry");
        // Blocks that carry the evidence of the current entries come along as context, so the entries can keep
        // their old sentences with their old citations.
        let in_batch: BTreeSet<String> = input.plan.blocks.iter().map(|b| b.id.clone()).collect();
        let mut events = BTreeSet::new();
        for w in input.plan.writes.iter().filter(|w| w.revision.is_some()) {
            if let (ObjectKey::Entry(id), Some(rev)) = (&w.object, w.revision) {
                events.extend(self.memory_revision_events("entry", id, rev)?);
            }
        }
        let mut context: Vec<BlockRevision> = Vec::new();
        if !events.is_empty() {
            let rows = self.db.query(
                "SELECT DISTINCT b.block_id,b.current_rev,b.end_ms,be.event_id FROM block_evidence be
                 JOIN blocks b ON b.block_id=be.block_id AND b.current_rev=be.rev
                 JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev AND r.invalidated=0
                 WHERE r.reading_json IS NOT NULL ORDER BY b.end_ms DESC",
                &[],
                |r| (r.text(0), r.int(1), r.text(3)),
            )?;
            for (id, revision, event) in rows {
                if context.len() >= CONTEXT_BLOCKS {
                    break;
                }
                if events.contains(&event)
                    && !in_batch.contains(&id)
                    && !context.iter().any(|b| b.id == id)
                    && self.memory_block_input(&id, revision, &client)?.is_some()
                {
                    context.push(BlockRevision { id, revision });
                }
            }
        }
        input.plan.blocks.extend(context.iter().cloned());
        let mut blocks = input.plan.blocks.clone();
        let mut readings = Vec::new();
        for block in &blocks {
            let Some((value, _, _)) = self.memory_block_input(&block.id, block.revision, &client)? else { continue };
            if let Ok(reading) = serde_json::from_value::<BlockReading<EvidenceRef>>(value) {
                readings.push(reading);
            }
        }
        readings.sort_by_key(|r| r.start);
        blocks.sort();
        let mut aliases = Aliases { by_ref: BTreeMap::new(), list: Vec::new() };
        let mut content = String::new();
        let reader = if remote { Audience::External } else { Audience::LocalAi };
        content.push_str("【已有的认识】\n");
        // What the new entries may cite: the evidence of the blocks in this call, plus the old entries' own evidence
        // that is still readable. The old sentences keep their citations when the model repeats them.
        let mut citable: BTreeSet<EvidenceRef> = BTreeSet::new();
        let mut message_refs: BTreeMap<String, EvidenceRef> = BTreeMap::new();
        for b in &input.plan.blocks {
            if let Some((_, draft, _)) = self.memory_block_input(&b.id, b.revision, &client)? {
                for m in draft.members {
                    if m.reference.kind == "message" {
                        message_refs.insert(m.reference.id.clone(), m.reference.clone());
                    }
                    citable.insert(m.reference);
                }
            }
        }
        let mut old: Vec<(&str, String, Vec<Assertion<EvidenceRef>>)> = Vec::new();
        for (code, _) in CODES {
            let Some(view) = self.memory_read(&ObjectKey::Entry(code.into()), &client, reader)? else { continue };
            if let MemoryRecord::Entry(entry) = &view.value {
                old.push((code, entry.entry.line.statement.clone(), entry.entry.paragraph.clone()));
            }
        }
        let mut carried: Vec<EvidenceRef> = Vec::new();
        for r in old.iter().flat_map(|(_, _, p)| p.iter().flat_map(|a| a.refs.iter())) {
            if citable.contains(r) || carried.len() >= CARRIED_REFS {
                continue;
            }
            if self.memory_carry_ok(r, &client, remote, &approved)? {
                citable.insert(r.clone());
                carried.push(r.clone());
            }
        }
        input.plan.inputs.extend(carried);
        let shown = !old.is_empty();
        let mut existing_text = String::new();
        for (code, line, paragraph) in &old {
            existing_text.push_str(&format!("{code}：{line}\n"));
            for s in paragraph {
                let usable: Vec<EvidenceRef> = s.refs.iter().filter(|r| citable.contains(*r)).cloned().collect();
                if usable.is_empty() {
                    existing_text.push_str(&format!("- {}（出处已失效；要保留须在下面的读数里找到新依据）\n", s.statement));
                } else {
                    existing_text.push_str(&format!("- {}{}\n", s.statement, aliases.tag(&usable)));
                }
            }
        }
        content.push_str(if shown { &existing_text } else { "（还没有）\n" });
        content.push_str("\n【往来的人（来自这些块里的聊天和邮件，按消息数）】\n");
        content.push_str(&self.people_section(&message_refs, &mut aliases)?);
        content.push_str("\n【活动块读数，按时间】\n");
        for reading in &readings {
            content.push_str(&render_block(reading, &mut aliases));
            content.push('\n');
        }
        let writable: Vec<&str> = CODES
            .iter()
            .map(|(c, _)| *c)
            .filter(|c| input.plan.writes.iter().any(|w| w.object == ObjectKey::Entry((*c).into())))
            .collect();
        if writable.is_empty() {
            return Err(bad("memory_target_protected"));
        }
        content.push_str(&format!("\n只写这些条目：{}。\n", writable.join("、")));
        self.workflow_budget(&c, a, PROMPT.len() + content.len())?;
        let ids: Vec<&str> = batch.iter().map(|j| j.id.as_str()).collect();
        Ok(json!({
            "job": job, "speech": false, "step": STEP, "provider": provider, "assignment": a,
            "prompt": PROMPT, "content": content, "json_mode": true, "max_tokens": 3000, "temperature": 0.2,
            "messages": [{"role":"system","content":PROMPT},{"role":"user","content":content}],
            "config_revision": sha256_hex(serde_json::to_vec(&c)?),
            "flow": {"client": client, "plan": input.plan, "aliases": aliases.list, "writable": writable, "jobs": ids, "remote": remote},
        }))
    }

    pub(crate) fn memory_flow_reply_allowed(&self, r: &Value) -> Result<()> {
        if sha256_hex(serde_json::to_vec(&self.model_config()?)?) != r["config_revision"] {
            return Err(bad("source_or_configuration_changed"));
        }
        let job = self.job_command(&json!({"action":"get","id":r["job"]["id"]}))?;
        if job["state"] != "running"
            || job["attempt"] != r["job"]["attempt"]
            || job["owner"] != r["job"]["owner"]
            || job["lease_until_ms"].as_i64().unwrap_or(0) <= self.clock.now_ms()
        {
            return Err(TimelineError::Denied("stale_job_lease".into()));
        }
        Ok(())
    }

    pub(crate) fn memory_flow_complete(&self, r: &Value, output: &Value) -> Result<Value> {
        self.memory_flow_reply_allowed(r)?;
        let parsed = crate::screen_excerpt::parse_json_output(output.as_str().ok_or_else(|| bad("invalid_output"))?)
            .ok_or_else(|| bad("invalid_output"))?;
        let flow = &r["flow"];
        let client = flow["client"].as_str().unwrap_or("");
        let plan: MemoryPlan = serde_json::from_value(flow["plan"].clone())?;
        let aliases: Vec<EvidenceRef> = serde_json::from_value(flow["aliases"].clone())?;
        let writable: Vec<String> = serde_json::from_value(flow["writable"].clone())?;
        let audience = if flow["remote"] == true { Audience::External } else { Audience::Owner };
        let main = r["job"]["id"].as_str().unwrap_or("");
        let lease = self.start_memory_run(client, &plan, 120_000).map_err(|e| {
            if e.code() == "memory_remote_source_unavailable" { bad("waiting_authorization") } else { e }
        })?;
        let siblings: Vec<MemoryJob> = plan
            .dispatch_more
            .iter()
            .map(|id| MemoryJob { id: id.clone(), block: plan.blocks[0].clone(), end: 0, requested: false })
            .collect();
        let outcome = (|| -> Result<Value> {
            self.db.execute(
                "UPDATE jobs SET output_ref=? WHERE job_id=? AND kind='memory.organize' AND state='running'",
                &[text(&lease.run_id), text(main)],
            )?;
            for s in &siblings {
                self.begin_memory_job(s, &lease)?;
            }
            let (mut staged, mut rejected, mut sentences, mut cited) = (0, 0, 0, 0);
            let mut reasons: BTreeMap<String, i64> = BTreeMap::new();
            let entries = parsed["entries"].as_array().cloned().unwrap_or_default();
            for e in entries {
                let id = e["id"].as_str().unwrap_or("");
                let Some((_, question)) = CODES.iter().find(|(c, _)| *c == id && writable.iter().any(|w| w == c)) else {
                    continue;
                };
                let mut paragraph = Vec::new();
                let mut used = 0usize;
                for s in e["sentences"].as_array().into_iter().flatten() {
                    sentences += 1;
                    let statement = s["text"].as_str().unwrap_or("").trim().to_string();
                    let refs: Vec<EvidenceRef> = s["refs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|t| t.as_str()?.strip_prefix('e')?.parse::<usize>().ok())
                        .filter_map(|n| aliases.get(n.checked_sub(1)?).cloned())
                        .collect();
                    if statement.is_empty() || refs.is_empty() {
                        continue;
                    }
                    cited += 1;
                    if used + statement.chars().count() > 400 {
                        continue;
                    }
                    used += statement.chars().count();
                    paragraph.push(Assertion { statement, refs });
                }
                let line_text: String = e["line"].as_str().unwrap_or("").trim().chars().take(80).collect();
                if paragraph.is_empty() || line_text.is_empty() {
                    rejected += 1;
                    continue;
                }
                let line_refs: BTreeSet<EvidenceRef> = paragraph.iter().flat_map(|a| a.refs.iter().take(2).cloned()).take(6).collect();
                let proposal = MemoryProposal::EntryUpsert {
                    entry: EntryDraft {
                        id: id.into(),
                        question: (*question).into(),
                        line: Assertion { statement: line_text, refs: line_refs.into_iter().collect() },
                        paragraph,
                        audience,
                    },
                };
                match self.stage_memory(client, &lease, proposal) {
                    Ok(()) => staged += 1,
                    Err(e) => {
                        rejected += 1;
                        *reasons.entry(e.code()).or_default() += 1;
                    }
                }
            }
            let note = (staged > 0).then(|| format!("整理最近的 {} 个活动块，更新 {} 条认识", plan.blocks.len(), staged));
            let receipt = self.finish_memory_run(client, &FinishMemoryRun { run_id: lease.run_id.clone(), attempt: lease.attempt, change_note: note })?;
            let stats = json!({"blocks": plan.blocks.len(), "jobs": 1 + siblings.len(), "entries_staged": staged, "entries_rejected": rejected,
                "sentences": sentences, "sentences_cited": cited, "reject_reasons": reasons, "changed": receipt.changed.len()});
            self.wf_put(&format!("memory.flow/1:{}", lease.run_id), &stats)?;
            Ok(stats)
        })();
        if outcome.is_err() {
            let _ = self.cancel_memory_run(client, &lease);
            for s in &siblings {
                let _ = self.end_memory_job(&s.id, &lease, "interrupted_memory_attempt", true);
            }
        }
        outcome
    }
}

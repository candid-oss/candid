use super::*;
use crate::{
    db::{int, placeholders, text, RowExt},
    query::core::ClientContext,
    ClientScope, TimelineStore,
};
use rusqlite::Row;
use serde_json::{json, Value};

struct Event {
    id: String,
    source_id: String,
    source_kind: String,
    kind: String,
    start: i64,
    end: Option<i64>,
    uncertainty: u64,
    actor: String,
    thread: Option<String>,
    parent: Option<String>,
    url: Option<String>,
    payload: Value,
}

pub(super) struct EvidenceWindow {
    pub evidence: Vec<Evidence>,
    pub interruptions: Vec<Interruption>,
    pub transitions: Vec<i64>,
    pub layout: Vec<(TimeRange, String)>,
}

type EventMemo = std::collections::HashMap<(String, bool, String), std::collections::HashMap<String, bool>>;

thread_local! {
    /// Event visibility answers reused within one read (see [`VisibilityMemo`]).
    static EVENT_MEMO: std::cell::RefCell<Option<EventMemo>> = const { std::cell::RefCell::new(None) };
}

/// Reuses event visibility answers for the length of one read on this thread. About me rows each recheck
/// every event of the dozens of blocks they cite, and the rows cite the same blocks; without this one page
/// of About me re-evaluates the same events' source rules tens of thousands of times while holding the database.
/// Nothing is kept after the outermost guard drops, so a policy change is seen by the next read.
pub(crate) struct VisibilityMemo {
    owner: bool,
}

impl VisibilityMemo {
    pub(crate) fn enter() -> Self {
        let owner = EVENT_MEMO.with(|m| {
            let mut m = m.borrow_mut();
            if m.is_some() {
                return false;
            }
            *m = Some(EventMemo::new());
            true
        });
        Self { owner }
    }
}

impl Drop for VisibilityMemo {
    fn drop(&mut self) {
        if self.owner {
            EVENT_MEMO.with(|m| *m.borrow_mut() = None);
        }
    }
}

const EVENT_COLUMNS: &str = "e.event_id,e.source_id,s.kind,e.kind,e.start_ms,e.end_ms,e.time_uncertainty_ms,e.actor,e.thread_id,e.parent_event_id,e.url,e.payload_json";

impl TimelineStore {
    pub(super) fn organization_context(&self) -> Result<ClientContext> {
        let mut allowed_sources = Vec::new();
        for source in self.sources()? {
            if source.status == "revoked" {
                continue;
            }
            if source.kind == "agent.transcript" {
                let Some(agent) = self.source_agent(&source.source_id)? else {
                    continue;
                };
                let policy = self.agent_consent(&agent)?;
                if !(policy.read && policy.activity && policy.content.user) {
                    continue;
                }
            } else if !source.policy.store_text {
                continue;
            }
            allowed_sources.push(source.source_id);
        }
        Ok(ClientContext {
            id: "context-blocks".into(),
            scope: ClientScope::unbounded(),
            allowed_sources,
        })
    }

    /// The same live source intersection serves the rule writer, the model and external block reads.
    pub(super) fn context_event_ids(
        &self,
        ctx: &ClientContext,
        ids: &BTreeSet<String>,
        normal_only: bool,
    ) -> Result<BTreeSet<String>> {
        let key = (ctx.id.clone(), normal_only, ctx.allowed_sources.join("\u{1f}"));
        let mut allowed = BTreeSet::new();
        let mut unknown: Vec<&String> = Vec::new();
        let memo_on = EVENT_MEMO.with(|m| {
            let m = m.borrow();
            let Some(m) = m.as_ref() else { return false };
            let known = m.get(&key);
            for id in ids {
                match known.and_then(|k| k.get(id)) {
                    Some(true) => {
                        allowed.insert(id.clone());
                    }
                    Some(false) => {}
                    None => unknown.push(id),
                }
            }
            true
        });
        if !memo_on {
            unknown = ids.iter().collect();
        }
        if unknown.is_empty() {
            return Ok(allowed);
        }
        let scope = self.scope_filter(ctx, "e");
        let mut found = BTreeSet::new();
        for chunk in unknown.chunks(250) {
            let sensitivity = if normal_only {
                "e.sensitivity='normal'"
            } else {
                "e.sensitivity<>'protected'"
            };
            let sql = format!(
                "SELECT e.event_id FROM events e JOIN sources s USING(source_id)
                 WHERE e.event_id IN ({}) AND {sensitivity} AND ({}) AND {}",
                placeholders(chunk.len()),
                source_rule(),
                scope.sql()
            );
            let args = chunk
                .iter()
                .map(|id| text(*id))
                .chain(scope.params.iter().cloned())
                .collect::<Vec<_>>();
            found.extend(self.db.query(&sql, &args, |r| r.text(0))?);
        }
        if memo_on {
            EVENT_MEMO.with(|m| {
                if let Some(m) = m.borrow_mut().as_mut() {
                    let known = m.entry(key).or_default();
                    for id in &unknown {
                        known.insert((*id).clone(), found.contains(*id));
                    }
                }
            });
        }
        allowed.extend(found);
        Ok(allowed)
    }

    pub(super) fn context_evidence_window(&self, window: TimeRange) -> Result<EvidenceWindow> {
        let ctx = self.organization_context()?;
        let scope = self.scope_filter(&ctx, "e");
        let sql = format!(
            "SELECT {EVENT_COLUMNS} FROM events e JOIN sources s USING(source_id)
             WHERE ((e.start_ms>=? AND e.start_ms<?) OR
              (e.kind IN ('speech.segment','app.focus','window.focus','coverage.gap') AND e.start_ms<? AND e.end_ms>?))
              AND e.kind IN ('app.focus','window.focus','screen.text','mail.message','ai.prompt','ai.turn','speech.segment','calendar.event','project.file_change','coverage.gap','system.state')
              AND e.time_basis<>'imported' AND e.sensitivity<>'protected' AND {}
              AND COALESCE(json_extract(e.payload_json,'$.native_hidden'),0)=0 AND ({})
              ORDER BY e.start_ms,e.event_id", source_rule(), scope.sql()
        );
        let mut args = vec![
            int(window.start_ms),
            int(window.end_ms),
            int(window.start_ms),
            int(window.start_ms),
        ];
        args.extend(scope.params);
        let mut out = EvidenceWindow {
            evidence: Vec::new(),
            interruptions: Vec::new(),
            transitions: Vec::new(),
            layout: Vec::new(),
        };
        let mut departure = None;
        let mut covered = BTreeMap::new();
        let (messages, excerpts) = self.context_curated(Some(window), None, &ctx)?;
        for entry in messages.iter().chain(&excerpts) {
            for id in &entry.raw_event_ids {
                covered.insert(id.clone(), entry.reference.kind.as_str());
            }
        }
        let rows = self.db.query(&sql, &args, event_row)?;
        for row in rows {
            match row.kind.as_str() {
                "coverage.gap" if row.source_kind == "mac.desktop" => {
                    let kind = match row.payload["reason_code"].as_str() {
                        Some("idle" | "idle_timeout") => InterruptionKind::Idle,
                        Some("locked" | "screen_locked" | "sleep" | "asleep" | "inactive") => {
                            InterruptionKind::Away
                        }
                        _ => InterruptionKind::MissingHeartbeat,
                    };
                    if let Some(time) = row.interval() {
                        out.interruptions.push(Interruption { time, kind });
                        out.layout.push((time, row.id.clone()));
                    }
                    continue;
                }
                "system.state" if row.source_kind == "mac.desktop" => {
                    match row.payload["change"].as_str() {
                        Some("lock" | "locked" | "sleep" | "session_inactive") => {
                            departure.get_or_insert((row.start, row.id.clone()));
                        }
                        Some("unlock" | "unlocked" | "wake" | "session_active") => {
                            if let Some((start_ms, id)) =
                                departure.take().filter(|(at, _)| *at < row.start)
                            {
                                out.interruptions.push(Interruption {
                                    time: TimeRange {
                                        start_ms,
                                        end_ms: row.start,
                                    },
                                    kind: InterruptionKind::Away,
                                });
                                let range = TimeRange {
                                    start_ms,
                                    end_ms: row.start,
                                };
                                out.layout.push((range, id));
                                out.layout.push((range, row.id.clone()));
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                "window.focus" => {
                    out.transitions.push(row.start);
                    out.layout.push((
                        TimeRange {
                            start_ms: row.start,
                            end_ms: row.start.saturating_add(1),
                        },
                        row.id.clone(),
                    ));
                }
                "ai.prompt" | "mail.message" if covered.contains_key(&row.id) => continue,
                "screen.text"
                    if covered.contains_key(&row.id)
                        && row.payload["record_evidence"]["active"] != true =>
                {
                    continue
                }
                _ => {}
            }
            if let Some(entry) = self.context_raw_evidence(row, &ctx)? {
                out.evidence.push(entry);
            }
        }
        if let Some((start_ms, id)) = departure.filter(|(at, _)| *at < window.end_ms) {
            out.interruptions.push(Interruption {
                time: TimeRange {
                    start_ms,
                    end_ms: window.end_ms,
                },
                kind: InterruptionKind::Away,
            });
            out.layout.push((
                TimeRange {
                    start_ms,
                    end_ms: window.end_ms,
                },
                id,
            ));
        }
        out.evidence.extend(messages);
        out.evidence.extend(excerpts);
        Ok(out)
    }

    fn context_raw_evidence(&self, row: Event, ctx: &ClientContext) -> Result<Option<Evidence>> {
        let mut span = None;
        let mut deps = BTreeSet::from([row.id.clone()]);
        let mut occurrence = Occurrence::Point {
            at_ms: row.start,
            uncertainty_ms: row.uncertainty,
        };
        let mut outcome = None;
        let mut strong = BTreeSet::new();
        if let Some(thread) = &row.thread {
            strong.insert(StrongAnchor::Conversation(thread.clone()));
        }
        if let Some(url) = row.url.as_ref().filter(|url| url.starts_with("file://") && !app_private(url)) {
            strong.insert(StrongAnchor::Document(url.clone()));
        }
        let capture = &row.payload["record_evidence"];
        if let Some(path) = capture["object"]["key"]
            .as_str()
            .filter(|path| capture["object"]["basis"] == "path" && !app_private(path))
        {
            strong.insert(StrongAnchor::Document(path.into()));
        }
        let activity = match row.kind.as_str() {
            "app.focus" | "window.focus" => {
                if let Some(time) = row.interval() {
                    occurrence = Occurrence::Interval { time };
                }
                Activity::Desktop
            }
            "speech.segment" => {
                let Some(time) = row.interval() else {
                    return Ok(None);
                };
                let Some(parent) = row.payload["recording_event_id"]
                    .as_str()
                    .or(row.parent.as_deref())
                else {
                    return Ok(None);
                };
                deps.insert(parent.into());
                if self.context_event_ids(ctx, &deps, false)? != deps {
                    return Ok(None);
                }
                let start_seconds = row.payload["start_seconds"]
                    .as_f64()
                    .or_else(|| row.payload["start_s"].as_f64());
                let Some(offset) = start_seconds.filter(|s| s.is_finite() && *s >= 0.0) else {
                    return Ok(None);
                };
                let start = (offset * 1000.0).round() as u64;
                let Some(end) = start.checked_add(time.duration().unwrap() as u64) else {
                    return Ok(None);
                };
                span = Some(EvidenceSpan::AudioMs { start, end });
                occurrence = Occurrence::Interval { time };
                strong.insert(StrongAnchor::Conversation(parent.into()));
                let self_voice = row.actor == "self"
                    || (matches!(
                        row.payload["speaker_status"].as_str(),
                        Some("confirmed" | "auto")
                    ) && row.payload["person_id"].as_str() == Some(crate::people::SELF_ENTITY));
                if self_voice && !self.field_text(&row.id, "transcript")?.trim().is_empty() {
                    Activity::ParticipatingRecording
                } else {
                    Activity::Passive
                }
            }
            "screen.text" if capture["active"] == true => Activity::Desktop,
            "ai.prompt" | "ai.turn" if row.actor == "self" => Activity::Action,
            "mail.message" if row.actor == "self" && row.payload["direction"] == "sent" => {
                outcome = Some(Outcome::Sent);
                Activity::Action
            }
            "project.file_change" if row.actor == "self" => {
                if let (Some(root), Some(path)) = (
                    row.payload["root_identity"].as_str(),
                    row.payload["relative_path"].as_str(),
                ) {
                    strong.insert(StrongAnchor::Document(format!("{root}/{path}")));
                }
                if matches!(
                    row.payload["operation"].as_str(),
                    Some("created" | "modified" | "create" | "modify")
                ) {
                    outcome = Some(Outcome::Written);
                }
                Activity::Action
            }
            "screen.text" | "mail.message" | "calendar.event" | "ai.turn" | "ai.prompt" => {
                Activity::Passive
            }
            _ => return Ok(None),
        };
        for item in row.payload["source_links"]["refs"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(id) = item["event_id"].as_str() {
                deps.insert(id.into());
            }
        }
        if let Some(parent) = &row.parent {
            deps.insert(parent.clone());
        }
        if deps.len() > 1 && self.context_event_ids(ctx, &deps, false)? != deps {
            return Ok(None);
        }
        let revision = self.fingerprint_stored(&row.id)?;
        let source = source_kind(&row.kind, &row.source_kind).to_string();
        let _ = row.source_id;
        Ok(Some(Evidence {
            reference: EvidenceRef {
                id: row.id,
                kind: row.kind,
                revision,
                span,
            },
            source,
            occurrence,
            activity,
            outcome,
            topic: Topic {
                strong,
                ..Topic::default()
            },
            raw_event_ids: deps,
        }))
    }

    fn context_curated(
        &self,
        window: Option<TimeRange>,
        target: Option<(&str, &str)>,
        ctx: &ClientContext,
    ) -> Result<(Vec<Evidence>, Vec<Evidence>)> {
        let mut messages = Vec::new();
        let mut excerpts = Vec::new();
        let filter = |kind, key, at| match (target, window) {
            (Some((found, id)), _) if found == kind => (format!("{key}=?"), vec![text(id)]),
            (_, Some(window)) => (format!("{at}>=? AND {at}<?"), vec![int(window.start_ms), int(window.end_ms)]),
            _ => ("0".into(), vec![]),
        };
        let (message_filter, args) = filter("message", "m.message_id", "m.sent_ms");
        for (id, at, actor, sender, body, conv, kind) in self.db.query(
            &format!("SELECT m.message_id,m.sent_ms,m.actor,m.sender,m.text,m.conversation_id,c.kind FROM messages m JOIN conversations c USING(conversation_id)
             WHERE ({message_filter}) AND c.kind<>'meeting' ORDER BY m.sent_ms,m.message_id"),
            &args, |r| (r.text(0),r.int(1),r.text(2),r.opt_text(3),r.text(4),r.text(5),r.text(6))
        )? {
            let deps = self.context_curated_sources("message_sources","message_id",&id)?;
            if deps.is_empty() || self.context_event_ids(ctx,&deps,false)? != deps { continue; }
            let proof = self.db.query(
                "SELECT e.time_basis,e.time_uncertainty_ms,e.payload_json,e.kind FROM message_sources ms JOIN events e USING(event_id)
                 WHERE ms.message_id=? ORDER BY e.event_id",&[text(&id)],
                |r| (r.text(0),r.opt_int(1),r.text(2),r.text(3))
            )?;
            if proof.iter().all(|row| row.0=="imported") { continue; }
            let uncertainty_ms = proof.iter().filter_map(|row| row.1).max().unwrap_or(0).max(0) as u64;
            let sent = actor=="self" && proof.iter().any(|row| {
                let p: Value = serde_json::from_str(&row.2).unwrap_or_default();
                (row.3=="mail.message" && p["direction"]=="sent") ||
                matches!(p["record_evidence"]["confirmation"]["basis"].as_str(), Some("outgoing_message"|"source_send"))
            });
            let activity = if sent || (actor=="self" && kind=="agent") { Activity::Action } else {Activity::Passive};
            let revision = crate::sha256_hex(crate::json::canonical(&json!([at,actor,sender,body,conv,deps,proof])));
            messages.push(Evidence {
                reference:EvidenceRef{id,kind:"message".into(),revision,span:None},
                source:match kind.as_str() { "mail"=>"mail","agent"=>"ai","chat"=>"chat", _=> "message" }.into(),
                occurrence:Occurrence::Point {at_ms:at,uncertainty_ms}, activity,
                outcome:sent.then_some(Outcome::Sent),
                topic:Topic{strong:BTreeSet::from([StrongAnchor::Conversation(conv)]),..Topic::default()},
                raw_event_ids:deps,
            });
        }
        let (excerpt_filter, args) = filter("excerpt", "excerpt_id", "start_ms");
        for (id, at, title, url, body) in self.db.query(
            &format!("SELECT excerpt_id,start_ms,title,url,text FROM excerpts WHERE {excerpt_filter} ORDER BY start_ms,excerpt_id"),
            &args, |r| (r.text(0),r.int(1),r.opt_text(2),r.opt_text(3),r.text(4))
        )? {
            let deps = self.context_curated_sources("excerpt_sources","excerpt_id",&id)?;
            if deps.is_empty() || self.context_event_ids(ctx,&deps,false)? != deps { continue; }
            let revision=crate::sha256_hex(crate::json::canonical(&json!([at,title,url,body,deps])));
            let strong = url.filter(|url| url.starts_with("file://") && !app_private(url)).map(StrongAnchor::Document).into_iter().collect();
            excerpts.push(Evidence {
                reference:EvidenceRef{id,kind:"excerpt".into(),revision,span:None},
                source:"screen".into(), occurrence:Occurrence::Point {at_ms:at,uncertainty_ms:0},
                activity:Activity::Passive, outcome:None, topic:Topic{strong,..Topic::default()}, raw_event_ids:deps,
            });
        }
        Ok((messages, excerpts))
    }

    /// Opens an exact retained revision using the same current evidence and dependencies as block
    /// construction. Missing, out-of-scope and replaced sources all use the same wire result.
    pub(crate) fn context_fingerprinted_evidence(
        &self, id: &str, kind: &str, revision: i64, fingerprint: &str,
        span: Option<&EvidenceSpan>, client: &str,
    ) -> Result<Option<Value>> {
        if fingerprint.len() != 64 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let snapshot = self.db.conn.unchecked_transaction()
            .map_err(|err| crate::TimelineError::Database(err.to_string()))?;
        let resolve = || {
            let Some((ctx, false)) = self.load_client(client)? else { return Ok(None) };
            if matches!(kind, "message" | "excerpt") {
                let (messages, excerpts) = self.context_curated(None, Some((kind, id)), &ctx)?;
                let found = messages.into_iter().chain(excerpts).next().filter(|e|
                    revision == 1 && span.is_none() && e.reference.revision == fingerprint
                );
                let Some(found) = found else { return Ok(None) };
                let body = if kind == "message" {
                    self.db.first("SELECT text FROM messages WHERE message_id=?", &[text(id)], |r| r.text(0))?
                } else {
                    self.db.first("SELECT text FROM excerpts WHERE excerpt_id=?", &[text(id)], |r| r.text(0))?
                };
                let Occurrence::Point {at_ms, ..} = found.occurrence else { return Ok(None) };
                return Ok(Some(json!({"status":"available", "source":found.source, "time":at_ms,
                    "excerpt":body.map(|s| s.chars().take(1200).collect::<String>())})));
            }

            let deps = self.context_curated_sources("events", "event_id", id)?;
            if deps.is_empty() || self.context_event_ids(&ctx, &deps, false)? != deps {
                return Ok(None);
            }
            let row = self.db.first(
                &format!("SELECT {EVENT_COLUMNS} FROM events e JOIN sources s USING(source_id)
                    WHERE e.event_id=? AND e.kind=? AND e.start_ms IS NOT NULL AND e.time_basis<>'imported'
                    AND COALESCE(json_extract(e.payload_json,'$.native_hidden'),0)=0"),
                &[text(id), text(kind)], event_row,
            )?;
            let Some(row) = row else { return Ok(None) };
            let numbered_revision = row.payload["revision"].as_i64().filter(|&n| n > 0).unwrap_or(1);
            let at = row.start;
            if revision != numbered_revision { return Ok(None); }
            let Some(evidence) = self.context_raw_evidence(row, &ctx)? else { return Ok(None) };
            if evidence.reference.revision != fingerprint {
                return Ok(None);
            }
            let mut time = at;
            let fields = match (span, evidence.reference.span.as_ref()) {
                (None, None) => self.paragraphs(&[id.into()], &ctx, None)?.into_iter()
                    .take(3).map(|r| r.text).collect::<Vec<_>>(),
                (Some(EvidenceSpan::AudioMs {start, end}), Some(EvidenceSpan::AudioMs {start: from, end: to}))
                    if from <= start && start < end && end <= to => {
                        time = at.saturating_add(i64::try_from(start - from).unwrap_or(i64::MAX));
                        // The transcript belongs to the whole segment. A clipped reference can
                        // identify the time interval but cannot present the full transcript.
                        if (start, end) == (from, to) {
                            self.paragraphs(&[id.into()], &ctx, Some(&vec!["transcript".into()]))?
                                .into_iter().map(|r| r.text).collect()
                        } else { vec![] }
                    }
                _ => return Ok(None),
            };
            let mut summary = self.summaries(&[id.into()], &ctx)?;
            let Some(summary) = summary.remove(id) else { return Ok(None) };
            let title = summary.title.or_else(|| summary.app.and_then(|app| app.name));
            let excerpt: String = fields.join("\n\n").chars().take(1200).collect();
            Ok(Some(json!({"status":"available", "source":evidence.source, "time":time,
                "title": title, "excerpt": (!excerpt.is_empty()).then_some(excerpt)})))
        };
        let result = resolve();
        snapshot.commit().map_err(|err| crate::TimelineError::Database(err.to_string()))?;
        result
    }

    fn context_curated_sources(
        &self,
        table: &str,
        key: &str,
        id: &str,
    ) -> Result<BTreeSet<String>> {
        let sql = format!("SELECT event_id FROM {table} WHERE {key}=?");
        let ids = self.db.query(&sql, &[text(id)], |r| r.text(0))?;
        let mut deps = BTreeSet::new();
        let mut pending = ids;
        while let Some(id) = pending.pop() {
            if !deps.insert(id.clone()) {
                continue;
            }
            if let Some(parent) = self
                .db
                .first(
                    "SELECT parent_event_id FROM events WHERE event_id=?",
                    &[text(&id)],
                    |r| r.opt_text(0),
                )?
                .flatten()
            {
                pending.push(parent);
            }
            let linked = self.db.query(
                "SELECT json_extract(l.value,'$.event_id') FROM events e,json_each(e.payload_json,'$.source_links.refs') l
                 WHERE e.event_id=? AND json_extract(l.value,'$.event_id') IS NOT NULL",
                &[text(&id)], |r|r.text(0))?;
            pending.extend(linked);
        }
        Ok(deps)
    }

    pub(super) fn context_evidence_text(&self, member: &BlockMember) -> Result<String> {
        let reference = &member.reference;
        let id = &reference.id;
        match reference.kind.as_str() {
            "message" => Ok(self
                .db
                .first(
                    "SELECT text FROM messages WHERE message_id=?",
                    &[text(id)],
                    |r| r.text(0),
                )?
                .unwrap_or_default()),
            "excerpt" => Ok(self
                .db
                .first(
                    "SELECT text FROM excerpts WHERE excerpt_id=?",
                    &[text(id)],
                    |r| r.text(0),
                )?
                .unwrap_or_default()),
            "project.file_change" => Ok(self
                .db
                .first(
                    "SELECT json_extract(payload_json,'$.summary') FROM events WHERE event_id=?",
                    &[text(id)],
                    |r| r.opt_text(0),
                )?
                .flatten()
                .unwrap_or_default()),
            "speech.segment" => {
                // A clipped segment has exact audio coverage; whole-segment text cannot be
                // attributed to just one of the clipped subranges.
                if matches!(member.occurrence, Occurrence::Interval {time} if time != member.time) {
                    return Ok(String::new());
                }
                self.field_text(id, "transcript")
            }
            "screen.text" => self.field_text(id, "body"),
            "ai.prompt" => self.field_text(id, "prompt"),
            "ai.turn" | "mail.message" => self.field_text(id, "body"),
            _ => Ok(self
                .db
                .first(
                    "SELECT title FROM events WHERE event_id=?",
                    &[text(id)],
                    |r| r.opt_text(0),
                )?
                .flatten()
                .unwrap_or_default()),
        }
    }
}

impl Event {
    fn interval(&self) -> Option<TimeRange> {
        self.end
            .filter(|end| *end > self.start)
            .map(|end| TimeRange {
                start_ms: self.start,
                end_ms: end,
            })
    }
}

fn source_rule() -> &'static str {
    "s.status<>'revoked' AND (json_extract(s.policy_json,'$.store_text')=1 OR
      (s.kind='agent.transcript' AND json_extract(s.policy_json,'$.read')=1 AND
       json_extract(s.policy_json,'$.activity')=1 AND json_extract(s.policy_json,'$.content.user')=1))
     AND NOT EXISTS (SELECT 1 FROM json_each(s.policy_json,'$.exclude.apps') x WHERE x.value=e.app_bundle_id)
     AND NOT EXISTS (SELECT 1 FROM json_each(s.policy_json,'$.exclude.threads') x WHERE x.value=e.thread_id)
     AND NOT EXISTS (SELECT 1 FROM json_each(s.policy_json,'$.exclude.patterns'))"
}

fn source_kind(event: &str, source: &str) -> &'static str {
    match event {
        "speech.segment" => "recording",
        "calendar.event" => "calendar",
        "mail.message" => "mail",
        "project.file_change" => "project_folder",
        "ai.prompt" | "ai.turn" => "ai",
        "app.focus" | "window.focus" | "screen.text" => "screen",
        _ if source == "mac.desktop" => "screen",
        _ => "event",
    }
}

fn event_row(r: &Row) -> Event {
    Event {
        id: r.text(0),
        source_id: r.text(1),
        source_kind: r.text(2),
        kind: r.text(3),
        start: r.int(4),
        end: r.opt_int(5),
        uncertainty: r.opt_int(6).unwrap_or(0).max(0) as u64,
        actor: r.text(7),
        thread: r.opt_text(8),
        parent: r.opt_text(9),
        url: r.opt_text(10),
        payload: serde_json::from_str(&r.text(11)).unwrap_or_default(),
    }
}

/// A file inside an application's own storage (a chat client's message cache, an app container) names the app's
/// internals, not something the user is working on, so it is no anchor: WeChat reports such a path for every chat
/// window, which let one "document" hold whole hours. See docs/specs/curation.md#context-block-rules.
fn app_private(path: &str) -> bool {
    ["/Library/Containers/", "/Library/Group Containers/", "/Library/Group%20Containers/", "/Library/Caches/",
     "/Library/Application Support/", "/Library/Application%20Support/"]
        .iter()
        .any(|dir| path.contains(dir))
}

#[cfg(test)]
mod tests {
    #[test]
    fn app_storage_is_no_document() {
        assert!(super::app_private("file:///Users/synthetic/Library/Containers/com.example.chat/Data/x.db"));
        assert!(super::app_private("/Users/synthetic/Library/Application Support/Example/cache.json"));
        assert!(super::app_private("file:///Users/synthetic/Library/Group%20Containers/x/y"));
        assert!(!super::app_private("file:///Users/synthetic/Documents/plan.md"));
        assert!(!super::app_private("/Users/synthetic/Projects/app/src/main.rs"));
    }
}

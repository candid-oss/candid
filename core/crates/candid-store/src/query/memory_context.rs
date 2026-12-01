//! Wire projection of the published v17 memory objects. Publication and feedback stay in memory_store.

use super::{
    context_tools::{
        ContextAccess, ContextAudience, ContextPage, ContextRequest, V17_FEEDBACK_ACTIONS,
    },
    core::fit,
};
use crate::{
    context_blocks::{public_references, EvidenceRef, EvidenceSpan},
    db::{text, RowExt},
    memory_rules::{
        Audience, EntryStatus, EntryVersion, NoteKind, ObjectKey, ThreadState, WorkThread,
    },
    memory_store::MemoryRecord,
    Result, TimelineError, TimelineStore,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn available(name: &str) -> bool {
    matches!(
        name,
        "work_threads" | "work_thread" | "about_me" | "coldstart" | "context_reference"
    ) || V17_FEEDBACK_ACTIONS.contains(&name)
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThreadQuery {
    state: Option<ThreadState>,
    cursor: Option<String>,
    limit: Option<usize>,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum EntryLevel {
    #[default]
    Line,
    Paragraph,
    Evidence,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryQuery {
    entries: Option<BTreeSet<String>>,
    level: Option<EntryLevel>,
    cursor: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExactReference {
    id: String,
    kind: String,
    revision: i64,
    revision_fingerprint: Option<String>,
    span: Option<EvidenceSpan>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewNote {
    kind: UserNoteKind,
    content: String,
    target: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum UserNoteKind {
    Statement,
    Boundary,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    target: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Correction {
    target: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AudienceChange {
    target: String,
    level: Audience,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Undo {
    change_note: String,
}

fn args<T: DeserializeOwned>(request: &ContextRequest) -> Result<T> {
    serde_json::from_value(Value::Object(request.args().clone()))
        .map_err(|err| TimelineError::InvalidInput(err.to_string()))
}

fn nonempty(value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(TimelineError::InvalidInput("需要非空值".into()));
    }
    Ok(())
}

fn feedback_target(id: String) -> Result<ObjectKey> {
    nonempty(&id)?;
    Ok(if id.starts_with("obs:") {
        ObjectKey::Observation(id)
    } else if id.starts_with("thread:") {
        ObjectKey::Thread(id)
    } else {
        ObjectKey::Entry(id)
    })
}

fn paragraph<R>(sentences: &[crate::memory_rules::Assertion<R>]) -> String {
    sentences
        .iter()
        .map(|s| s.statement.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn page_rows(
    page: &ContextPage,
    mut rows: Vec<(i64, String, Value)>,
    limit: usize,
    max_bytes: i64,
) -> Result<Value> {
    if let Some((at, id)) = page.after() {
        rows.retain(|(t, key, _)| *t < at || (*t == at && key.as_str() > id));
    }
    rows.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let length = rows.len();
    rows.truncate(limit);
    let build = |kept: &[(i64, String, Value)]| {
        let next_cursor = kept
            .last()
            .filter(|_| kept.len() < length)
            .map(|(at, id, _)| page.cursor_after(*at, id));
        json!({"items": kept.iter().map(|(_, _, value)| value).collect::<Vec<_>>(),
               "next_cursor": next_cursor})
    };
    let (kept, _) = fit(&rows, max_bytes, build)?;
    if kept.is_empty() && length != 0 {
        return Err(TimelineError::Denied("max_result_bytes_too_small".into()));
    }
    Ok(build(&kept))
}

impl TimelineStore {
    pub(super) fn memory_context(&self, request: &ContextRequest, client: &str) -> Result<Value> {
        let reader = if self.is_internal(client)? {
            ContextAudience::Owner
        } else {
            ContextAudience::External
        };
        self.with_context_access(
            request,
            client,
            reader,
            |body: &Value| {
                body.get("items")
                    .and_then(Value::as_array)
                    .map(|rows| rows.len() as i64)
                    .or_else(|| {
                        (!request.writes()).then(|| i64::from(body["status"] != "unavailable"))
                    })
            },
            |access| self.project_memory_context(request, access),
        )
    }

    fn project_memory_context(
        &self,
        request: &ContextRequest,
        access: &ContextAccess<'_>,
    ) -> Result<Value> {
        let client = access.client_id();
        let reader = access.reader().into();
        match request.action() {
            "work_threads" => {
                let req: ThreadQuery = args(request)?;
                let limit = req.limit.unwrap_or(50).clamp(1, 200);
                let page = access.page(
                    (req.state, limit),
                    req.cursor.as_deref(),
                    self.memory_publication_head()?,
                )?;
                let mut rows = Vec::new();
                for view in self.memory_list_through("thread", client, reader, page.snapshot())? {
                    let MemoryRecord::Thread(thread) = view.value else {
                        continue;
                    };
                    if req.state.is_none_or(|state| state == thread.state) {
                        let value = self.context_thread(&thread, client, false)?;
                        rows.push((thread.last_active, thread.id, value));
                    }
                }
                page_rows(&page, rows, limit, access.scope().max_result_bytes)
            }
            "work_thread" => {
                let Id { id } = args(request)?;
                nonempty(&id)?;
                let view = self.memory_read(&ObjectKey::Thread(id.clone()), client, reader)?;
                let Some(MemoryRecord::Thread(thread)) = view.map(|v| v.value) else {
                    return Err(TimelineError::NotFound(id));
                };
                self.context_thread(&thread, client, true)
            }
            "about_me" => {
                let req: EntryQuery = args(request)?;
                let level = req.level.unwrap_or_default();
                let limit = req.limit.unwrap_or(50).clamp(1, 200);
                let page = access.page(
                    (&req.entries, level, limit),
                    req.cursor.as_deref(),
                    self.memory_publication_head()?,
                )?;
                let mut rows = Vec::new();
                for view in self.memory_list_through("entry", client, reader, page.snapshot())? {
                    let MemoryRecord::Entry(version) = view.value else {
                        continue;
                    };
                    if req
                        .entries
                        .as_ref()
                        .is_none_or(|ids| ids.contains(&version.entry.id))
                    {
                        let value = self.context_entry(&version, view.audience, level)?;
                        rows.push((version.updated_at, version.entry.id, value));
                    }
                }
                page_rows(&page, rows, limit, access.scope().max_result_bytes)
            }
            "coldstart" => {
                let _: Empty = args(request)?;
                let (state, sources) = self.memory_coldstart(client, reader)?;
                let sources: Vec<_> = sources.iter().map(|progress| json!({
                    "source": progress.source, "phase": progress.phase, "processed": progress.processed,
                    "total": progress.total, "reason": progress.reason, "needs_user_action": progress.needs_user_action,
                    "progressed_at": progress.progressed_at,
                })).collect();
                Ok(json!({ "state": state, "sources": sources }))
            }
            "context_reference" => {
                let req: ExactReference = args(request)?;
                nonempty(&req.id)?;
                nonempty(&req.kind)?;
                if req.revision <= 0 {
                    return Err(TimelineError::InvalidInput("出处版本必须是正整数".into()));
                }
                self.context_reference(access, &req)
            }
            "note" => {
                let req: NewNote = args(request)?;
                let kind = match req.kind {
                    UserNoteKind::Statement => NoteKind::Statement,
                    UserNoteKind::Boundary => NoteKind::Boundary,
                };
                let note = self.memory_note(client, kind, req.target, &req.content)?;
                Ok(json!({"id": note.id}))
            }
            "deny" => {
                let req: Target = args(request)?;
                let note = self.memory_deny(client, &feedback_target(req.target)?)?;
                Ok(json!({"id": note.id}))
            }
            "correct" => {
                let req: Correction = args(request)?;
                nonempty(&req.target)?;
                let note = self.memory_correct(client, &req.target, &req.text)?;
                Ok(json!({"id": note.id}))
            }
            "undo" => {
                let req: Undo = args(request)?;
                nonempty(&req.change_note)?;
                let restored = self.undo_memory_change(client, &req.change_note)?;
                Ok(json!({"restored": restored}))
            }
            "audience" => {
                let req: AudienceChange = args(request)?;
                self.memory_audience(client, &feedback_target(req.target)?, req.level)?;
                Ok(json!({"ok": true}))
            }
            action => Err(TimelineError::NotFound(action.into())),
        }
    }

    pub(super) fn context_thread(
        &self,
        thread: &WorkThread<EvidenceRef>,
        client: &str,
        detail: bool,
    ) -> Result<Value> {
        let mut value = json!({
            "id": thread.id, "title": thread.title, "summary": thread.summary.line.statement,
            "state": thread.state, "last_active": thread.last_active,
            "refs": self.context_refs(thread.refs.iter().chain(&thread.summary.line.refs))?,
        });
        if detail {
            let mut blocks = Vec::new();
            for link in &thread.blocks {
                let Some(block) =
                    self.context_linked_block(&link.block.id, link.block.revision, client)?
                else {
                    return Err(TimelineError::NotFound(thread.id.clone()));
                };
                blocks.push(block);
            }
            blocks.sort_by(|a, b| {
                a["start"]
                    .as_i64()
                    .cmp(&b["start"].as_i64())
                    .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
            });
            value["blocks"] = json!(blocks);
            value["detail"] = json!((!thread.summary.paragraph.is_empty())
                .then(|| paragraph(&thread.summary.paragraph)));
            value["refs"] = self.context_refs(
                thread
                    .refs
                    .iter()
                    .chain(&thread.summary.line.refs)
                    .chain(thread.summary.paragraph.iter().flat_map(|s| &s.refs)),
            )?;
        }
        Ok(value)
    }

    fn context_entry(
        &self,
        row: &EntryVersion<EvidenceRef>,
        audience: Audience,
        level: EntryLevel,
    ) -> Result<Value> {
        let entry = &row.entry;
        let status = match row.status {
            EntryStatus::Preliminary => "preliminary",
            EntryStatus::Stable => "stable",
            EntryStatus::Stale => "stale",
            EntryStatus::Edited => "corrected",
        };
        let mut value = json!({
            "id": entry.id, "question": entry.question, "line": entry.line.statement,
            "status": status, "audience": audience, "version": row.version, "updated_at": row.updated_at,
        });
        if !matches!(level, EntryLevel::Line) {
            value["paragraph"] = json!(paragraph(&entry.paragraph));
        }
        if matches!(level, EntryLevel::Evidence) {
            value["refs"] = self.context_refs(entry.refs())?;
        }
        Ok(value)
    }

    pub(super) fn context_refs<'a>(&self, refs: impl Iterator<Item = &'a EvidenceRef>) -> Result<Value> {
        let refs: BTreeSet<_> = refs.collect();
        let mut numbered = BTreeMap::new();
        for reference in &refs {
            if numbered.contains_key(&reference.id) {
                continue;
            }
            let rev = self.db.first(
                "SELECT json_extract(payload_json,'$.revision') FROM events WHERE event_id=? AND kind=?
                 AND json_type(payload_json,'$.revision')='integer' AND json_extract(payload_json,'$.revision')>0",
                &[text(&reference.id), text(&reference.kind)], |r| r.int(0),
            )?;
            if let Some(rev) = rev {
                numbered.insert(
                    reference.id.clone(),
                    (self.fingerprint_stored(&reference.id)?, rev),
                );
            }
        }
        let mut output = json!(refs);
        public_references(&mut output, &numbered);
        Ok(output)
    }

    fn context_reference(&self, access: &ContextAccess<'_>, req: &ExactReference) -> Result<Value> {
        let client = access.client_id();
        let found = if let Some(fingerprint) = &req.revision_fingerprint {
            self.context_fingerprinted_evidence(
                &req.id,
                &req.kind,
                req.revision,
                fingerprint,
                req.span.as_ref(),
                client,
            )?
        } else if req.kind == "note"
            && req.revision == 1
            && req.span.is_none()
            && access.reader() == ContextAudience::Owner
        {
            self.context_self_note(&req.id)?
        } else if req.kind == "observation" && req.span.is_none() {
            let key = ObjectKey::Observation(req.id.clone());
            match self.memory_read(&key, client, access.reader().into())? {
                Some(view) if view.revision == req.revision => match view.value {
                    MemoryRecord::Observation(observation) => Some(json!({
                        "status": "available", "source": "observation", "time": observation.value.confirmed_at,
                        "excerpt": observation.value.statement.chars().take(1200).collect::<String>(),
                        "refs": self.context_refs(observation.value.refs.iter())?,
                    })),
                    _ => None,
                },
                _ => None,
            }
        } else {
            None
        };
        Ok(found
            .unwrap_or_else(|| json!({"status": "unavailable", "reason": "reference_unavailable"})))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

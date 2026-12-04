use super::{decode, denied, encode, invalid, records::*, Result};
use crate::{
    context_blocks::EvidenceRef,
    db::{int, opt_text, text, RowExt},
    memory_publication::publish,
    memory_rules::*,
    uuid_v4, TimelineStore,
};
use std::collections::BTreeSet;

impl TimelineStore {
    fn memory_feedback_allowed(&self, client: &str, action: &str) -> Result<()> {
        let Some((ctx, false)) = self.load_client(client)? else {
            return Err(denied("memory_client_unavailable"));
        };
        let owner = self.db.scalar(
            "SELECT COUNT(*) FROM clients WHERE client_id=? AND transport='internal'",
            &[text(client)],
        )? > 0;
        if owner
            || (ctx.scope.text
                && ctx.scope.derived
                && ctx.scope.writes.iter().any(|write| write == action))
        {
            return Ok(());
        }
        Err(denied("memory_feedback_denied"))
    }

    pub(super) fn feedback_reader(&self, client: &str, action: &str) -> Result<Audience> {
        self.memory_feedback_allowed(client, action)?;
        Ok(
            if self.db.scalar(
                "SELECT COUNT(*) FROM clients WHERE client_id=? AND transport='internal'",
                &[text(client)],
            )? > 0
            {
                Audience::Owner
            } else {
                Audience::External
            },
        )
    }

    pub(super) fn add_self_note(
        &self,
        client: &str,
        kind: NoteKind,
        target: Option<String>,
        content: &str,
    ) -> Result<SelfNote> {
        let note = SelfNote::new(
            format!("note:{}", uuid_v4()),
            self.clock.now_ms(),
            kind,
            target,
            content.into(),
            client.into(),
        )?;
        let kind = match kind {
            NoteKind::Answer => "answer",
            NoteKind::Statement => "statement",
            NoteKind::Correction => "correction",
            NoteKind::Denial => "denial",
            NoteKind::Boundary => "boundary",
            NoteKind::Mute => "mute",
        };
        self.db.execute(
            "INSERT INTO memory_notes VALUES(?,?,?,?,?,?)",
            &[
                text(&note.id),
                opt_text(note.target.as_deref()),
                text(kind),
                text(&note.content),
                text(&note.via),
                int(note.created_at),
            ],
        )?;
        self.record_change("memory", &note.id, "insert")?;
        Ok(note)
    }

    /// User-authenticated statements and boundaries. Use answer_context_question for question answers.
    pub fn memory_note(
        &self,
        client: &str,
        kind: NoteKind,
        target: Option<String>,
        content: &str,
    ) -> Result<SelfNote> {
        if kind == NoteKind::Answer {
            return Err(denied("question_unavailable"));
        }
        if matches!(kind, NoteKind::Correction | NoteKind::Denial) {
            return Err(invalid("feedback requires the target revision"));
        }
        self.db.transaction(|| {
            let action = match kind {
                NoteKind::Mute => "mute",
                _ => "note",
            };
            let reader = self.feedback_reader(client, action)?;
            if matches!(kind, NoteKind::Statement | NoteKind::Boundary) {
                if let Some(target) = target.as_deref() {
                    let kind = if target.starts_with("obs:") {
                        "observation"
                    } else if target.starts_with("thread:") {
                        "thread"
                    } else {
                        "entry"
                    };
                    let Some(revision) = self.head_at(kind, target)? else {
                        return Err(denied("memory_target_missing"));
                    };
                    if !self.memory_row_visible(kind, target, revision, client, reader)? {
                        return Err(denied("memory_target_missing"));
                    }
                }
            }
            self.add_self_note(client, kind, target, content)
        })
    }

    pub fn memory_correct(&self, client: &str, id: &str, statement: &str) -> Result<SelfNote> {
        let key = ObjectKey::Entry(id.into());
        let note = publish(&self.root, &self.db.conn, |_, files| {
            let reader = self.feedback_reader(client, "correct")?;
            let Some((revision, MemoryRecord::Entry(mut old))) = self.read_current(&key)? else {
                return Err(denied("memory_entry_unavailable"));
            };
            if !self.memory_row_visible("entry", id, revision, client, reader)? {
                return Err(denied("memory_entry_unavailable"));
            }
            let note =
                self.add_self_note(client, NoteKind::Correction, Some(id.into()), statement)?;
            let cited = Assertion {
                statement: statement.into(),
                refs: vec![EvidenceRef {
                    id: note.id.clone(),
                    kind: "note".into(),
                    revision: "1".into(),
                    span: None,
                }],
            };
            old.entry.line = cited.clone();
            old.entry.paragraph = vec![cited];
            // A choice made for earlier wording does not share a new correction.
            old.entry.audience = Audience::Owner;
            old.status = EntryStatus::Edited;
            let events = self.memory_revision_events("entry", id, revision)?;
            let blocks = self.memory_revision_blocks("entry", id, revision)?;
            self.write_record(&key, MemoryRecord::Entry(old), &events, &blocks, files)?;
            self.db.execute(
                "UPDATE memory_heads SET pinned=1 WHERE kind='entry' AND id=?",
                &[text(id)],
            )?;
            self.db
                .execute("UPDATE memory_export_epoch SET epoch=epoch+1", &[])?;
            Ok(note)
        })?;
        self.refresh_memory_files()?;
        Ok(note)
    }

    pub fn memory_deny(&self, client: &str, key: &ObjectKey) -> Result<SelfNote> {
        self.db
            .transaction(|| {
                let reader = self.feedback_reader(client, "deny")?;
                let (kind, id) = object_key(key);
                if kind == "thread" {
                    return Err(invalid("deny requires an observation or entry"));
                }
                let Some((revision, row)) = self.read_current(key)? else {
                    return Err(denied("memory_target_missing"));
                };
                if !self.memory_row_visible(kind, id, revision, client, reader)? {
                    return Err(denied("memory_target_missing"));
                }
                let note =
                    self.add_self_note(client, NoteKind::Denial, Some(id.into()), "denied")?;
                if let MemoryRecord::Observation(obs) = row {
                    let roots = self.memory_revision_events(kind, id, revision)?;
                    self.db.execute(
                        "INSERT OR REPLACE INTO memory_denials VALUES(?,?,?)",
                        &[
                            text(id),
                            text(encode(&protected_claim(&obs.value.claim))?),
                            text(encode(&roots)?),
                        ],
                    )?;
                }
                self.db.execute(
                    "UPDATE memory_heads SET denied=1 WHERE kind=? AND id=?",
                    &[text(kind), text(id)],
                )?;
                self.db.execute(
                    "UPDATE memory_revisions SET unavailable=1,body=NULL,file_hash=NULL
                    WHERE kind='change' AND EXISTS(SELECT 1 FROM json_each(body,'$.note.changed')
                    WHERE json_extract(value,'$.id')=?)",
                    &[text(id)],
                )?;
                self.db
                    .execute("UPDATE memory_export_epoch SET epoch=epoch+1", &[])?;
                Ok(note)
            })
            .and_then(|note| {
                self.refresh_memory_files()?;
                Ok(note)
            })
    }

    pub fn memory_audience(&self, client: &str, key: &ObjectKey, audience: Audience) -> Result<()> {
        self.db.transaction(|| {
            let reader = self.feedback_reader(client, "audience")?;
            let (kind, id) = object_key(key);
            if kind == "thread" || audience > reader && reader != Audience::Owner {
                return Err(denied("memory_audience_denied"));
            }
            let Some(revision) = self.head_at(kind, id)? else {
                return Err(denied("memory_target_missing"));
            };
            if !self.memory_row_visible(kind, id, revision, client, reader)? {
                return Err(denied("memory_target_missing"));
            }
            let level = audience_value(audience);
            if kind == "entry" && reader == Audience::Owner {
                // Only the current user-edited wording can be explicitly released by its owner.
                // Leave model-derived ceilings and the immutable Markdown revision intact.
                self.db.execute(
                    "UPDATE memory_revisions SET audience=? WHERE kind='entry' AND id=? AND revision=?
                     AND json_extract(body,'$.record.status')='edited'",
                    &[text(level), text(id), int(revision)],
                )?;
            }
            self.db.execute(
                "UPDATE memory_heads SET audience=? WHERE kind=? AND id=?",
                &[text(level), text(kind), text(id)],
            )?;
            self.db
                .execute("UPDATE memory_export_epoch SET epoch=epoch+1", &[])?;
            self.record_change("memory", id, "update")
        })
    }

    /// Append only undoable revisions. User feedback and later edits remain in place.
    pub fn undo_memory_change(&self, client: &str, id: &str) -> Result<BTreeSet<ObjectKey>> {
        let restored = publish(&self.root, &self.db.conn, |_, files| {
            let reader = self.feedback_reader(client, "undo")?;
            if !self.memory_row_visible("change", id, 1, client, reader)? {
                return Err(denied("memory_change_unavailable"));
            }
            let body = self
                .db
                .first(
                    "SELECT body FROM memory_revisions WHERE kind='change' AND id=? AND revision=1",
                    &[text(id)],
                    |r| r.text(0),
                )?
                .ok_or_else(|| denied("memory_change_unavailable"))?;
            let change: StoredChange = decode(&body)?;
            let mut restored = BTreeSet::new();
            for (key, prior, after) in change.revisions {
                let (kind, target) = object_key(&key);
                if self.db.scalar("SELECT COUNT(*) FROM memory_heads WHERE kind=? AND id=? AND revision=? AND pinned=0 AND denied=0",
                    &[text(kind),text(target),int(after)])?!=1 || !self.memory_row_visible(kind,target,after,client,reader)?{
                    continue;
                }
                if let Some(prior) = prior {
                    if !self.memory_row_visible(kind, target, prior, client, reader)? {
                        continue;
                    }
                    if let Some(row) = self.read_revision(kind, target, prior, None)? {
                        let events = self.memory_revision_events(kind, target, prior)?;
                        let blocks = self.memory_revision_blocks(kind, target, prior)?;
                        self.write_record(&key, row, &events, &blocks, files)?;
                    } else {
                        continue;
                    }
                } else {
                    self.write_version(
                        kind,
                        target,
                        None,
                        None,
                        Audience::Owner,
                        &BTreeSet::new(),
                        &BTreeSet::new(),
                    )?;
                }
                restored.insert(key);
            }
            Ok(restored)
        })?;
        self.refresh_memory_files()?;
        Ok(restored)
    }
}

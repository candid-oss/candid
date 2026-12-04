use super::{archive_manifest, decode, denied, encode, invalid, runs::Inputs, Result};
use crate::{
    context_blocks::EvidenceRef,
    db::{int, opt_text, text, RowExt},
    memory_publication::{recover, MemoryPublication, MemorySnapshot, VersionFile},
    memory_rules::*,
    uuid_v4, TimelineStore,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod selection_tests;

type Ref = EvidenceRef;
type Revisions = BTreeMap<ObjectKey, (Option<i64>, i64)>;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "record", rename_all = "snake_case")]
pub enum MemoryRecord {
    Thread(WorkThread<Ref>),
    Observation(Observation<Ref>),
    Entry(EntryVersion<Ref>),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct MemoryView {
    pub revision: i64,
    #[serde(skip)]
    pub(crate) audience: Audience,
    #[serde(flatten)]
    pub value: MemoryRecord,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct StoredChange {
    pub(super) note: ChangeNote,
    pub(super) revisions: Vec<(ObjectKey, Option<i64>, i64)>,
}

pub(super) fn object_key(key: &ObjectKey) -> (&'static str, &str) {
    match key {
        ObjectKey::Thread(id) => ("thread", id),
        ObjectKey::Observation(id) => ("observation", id),
        ObjectKey::Entry(id) => ("entry", id),
    }
}

fn audience_value(level: Audience) -> &'static str {
    match level {
        Audience::Owner => "self",
        Audience::LocalAi => "local_ai",
        Audience::External => "external",
    }
}

fn audience_from(name: &str) -> Result<Audience> {
    match name {
        "self" => Ok(Audience::Owner),
        "local_ai" => Ok(Audience::LocalAi),
        "external" => Ok(Audience::External),
        _ => Err(invalid("unknown reader scope")),
    }
}

fn take_statement<'a>(input: &mut &'a str) -> Result<&'a str> {
    let (statement, refs) = input
        .split_once(" [ref: ")
        .ok_or_else(|| invalid("missing filed citations"))?;
    let (_, rest) = refs
        .split_once(']')
        .ok_or_else(|| invalid("invalid filed citations"))?;
    *input = rest.trim_start();
    Ok(statement)
}

fn rehydrate_entry(entry: &mut EntryVersion<Ref>, bytes: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("invalid Markdown encoding"))?;
    let (_, body) = text
        .split_once("\n---\n\n")
        .ok_or_else(|| invalid("invalid entry header"))?;
    let (mut line, mut paragraph) = body
        .split_once("\n\n")
        .ok_or_else(|| invalid("invalid entry body"))?;
    entry.entry.line.statement = take_statement(&mut line)?.into();
    for sentence in &mut entry.entry.paragraph {
        sentence.statement = take_statement(&mut paragraph)?.into();
    }
    if !line.is_empty() || !paragraph.is_empty() {
        return Err(invalid("unexpected entry text"));
    }
    Ok(())
}

fn redact_entry_body(value: &mut MemoryRecord) {
    if let MemoryRecord::Entry(record) = value {
        record.entry.line.statement.clear();
        for sentence in &mut record.entry.paragraph {
            sentence.statement.clear();
        }
    }
}

#[cfg(test)]
thread_local! {
    static VERSION_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn read_version_file(pin: &MemorySnapshot, file: &VersionFile) -> Result<Vec<u8>> {
    let bytes = pin.read(file)?;
    #[cfg(test)]
    VERSION_READS.set(VERSION_READS.get() + 1);
    Ok(bytes)
}

impl TimelineStore {
    pub(crate) fn memory_epoch(&self) -> Result<i64> {
        self.db.scalar("SELECT epoch FROM memory_export_epoch", &[])
    }

    pub(crate) fn refresh_memory_after(&self, before: i64) -> Result<()> {
        if self.memory_epoch()? != before {
            self.refresh_memory_files()?;
        }
        Ok(())
    }

    pub fn refresh_memory_files(&self) -> Result<()> {
        recover(&self.root, || archive_manifest(&self.db.conn))
    }

    pub(super) fn head_at(&self, kind: &str, id: &str) -> Result<Option<i64>> {
        self.db.first(
            "SELECT revision FROM memory_heads WHERE kind=? AND id=?",
            &[text(kind), text(id)],
            |r| r.int(0),
        )
    }

    pub(super) fn memory_revision_events(
        &self,
        kind: &str,
        id: &str,
        rev: i64,
    ) -> Result<BTreeSet<String>> {
        Ok(self
            .db
            .query(
                "SELECT event_id FROM memory_inputs WHERE kind=? AND id=? AND revision=?",
                &[text(kind), text(id), int(rev)],
                |r| r.text(0),
            )?
            .into_iter()
            .collect())
    }

    pub(super) fn memory_revision_blocks(
        &self,
        kind: &str,
        id: &str,
        rev: i64,
    ) -> Result<BTreeSet<BlockRevision>> {
        Ok(self
            .db
            .query(
                "SELECT block_id,block_rev FROM memory_blocks WHERE kind=? AND id=? AND revision=?",
                &[text(kind), text(id), int(rev)],
                |r| BlockRevision {
                    id: r.text(0),
                    revision: r.int(1),
                },
            )?
            .into_iter()
            .collect())
    }

    pub(super) fn memory_row_visible(
        &self,
        kind: &str,
        id: &str,
        rev: i64,
        client: &str,
        reader: Audience,
    ) -> Result<bool> {
        Ok(self.memory_row_audience(kind, id, rev, client, reader)?.is_some())
    }

    fn memory_row_audience(
        &self,
        kind: &str,
        id: &str,
        rev: i64,
        client: &str,
        reader: Audience,
    ) -> Result<Option<Audience>> {
        let Some((ctx, false)) = self.load_client(client)? else {
            return Ok(None);
        };
        if !ctx.scope.text || !ctx.scope.derived {
            return Ok(None);
        }
        let status=self.db.first(
            "SELECT r.audience,h.audience FROM memory_revisions r JOIN memory_heads h USING(kind,id)
             WHERE r.kind=? AND r.id=? AND r.revision=? AND r.unavailable=0 AND h.denied=0",
            &[text(kind),text(id),int(rev)],|r|(r.text(0),r.opt_text(1)),
        )?;
        let Some((declared, cap)) = status else {
            return Ok(None);
        };
        let declared = audience_from(&declared)?;
        let audience = cap.as_deref().map(audience_from).transpose()?.map_or(declared, |cap| cap.min(declared));
        if reader > audience || (reader == Audience::Owner && !self.is_internal(client)?) {
            return Ok(None);
        }
        let events = self.memory_revision_events(kind, id, rev)?;
        if !self.memory_events_visible(client, &events)? {
            return Ok(None);
        }
        // A block that was recut after the entry was written (its readings changed, its events did not)
        // is checked at its current revision: the cited events were already checked above, and a first run
        // keeps recutting blocks while it reads the screenshots. A current revision whose reading is invalidated
        // (being re-read) still counts: only its events' visibility matters here, or About me blanks mid-run.
        for block in self.memory_revision_blocks(kind, id, rev)? {
            let current = self.db.first("SELECT current_rev FROM blocks WHERE block_id=?", &[text(&block.id)], |r| r.int(0))?;
            let Some(current) = current else { return Ok(None) };
            if !self.context_block_events_readable(&block.id, current, client)? {
                return Ok(None);
            }
        }
        Ok(Some(audience))
    }

    pub(super) fn read_revision_metadata(
        &self,
        kind: &str,
        id: &str,
        rev: i64,
    ) -> Result<Option<(MemoryRecord, Option<String>)>> {
        let record = self.db.first(
            "SELECT body,file_hash FROM memory_revisions WHERE kind=? AND id=? AND revision=?
            AND unavailable=0 AND body IS NOT NULL",
            &[text(kind), text(id), int(rev)],
            |r| (r.text(0), r.opt_text(1)),
        )?;
        record.map(|(body, hash)| Ok((decode(&body)?, hash))).transpose()
    }

    pub(super) fn read_revision(
        &self,
        kind: &str,
        id: &str,
        rev: i64,
        files: Option<&MemorySnapshot>,
    ) -> Result<Option<MemoryRecord>> {
        let Some((mut value, hash)) = self.read_revision_metadata(kind, id, rev)? else {
            return Ok(None);
        };
        if let MemoryRecord::Entry(ref mut entry) = value {
            let version =
                VersionFile::try_from(hash.ok_or_else(|| invalid("missing entry digest"))?)
                    .map_err(invalid)?;
            let bytes = match files {
                Some(pin) => read_version_file(pin, &version)?,
                None => read_version_file(&MemorySnapshot::open(&self.root)?, &version)?,
            };
            rehydrate_entry(entry, &bytes)?;
        }
        Ok(Some(value))
    }

    pub(super) fn read_current(&self, key: &ObjectKey) -> Result<Option<(i64, MemoryRecord)>> {
        let (kind, id) = object_key(key);
        let Some(rev) = self.head_at(kind, id)? else {
            return Ok(None);
        };
        Ok(self
            .read_revision(kind, id, rev, None)?
            .map(|row| (rev, row)))
    }

    pub(super) fn load_thread(&self, id: &str) -> Result<Option<WorkThread<Ref>>> {
        Ok(self
            .read_current(&ObjectKey::Thread(id.into()))?
            .and_then(|(_, row)| match row {
                MemoryRecord::Thread(thread) => Some(thread),
                _ => None,
            }))
    }

    /// Store projection for one authorized identity. Apply request-specific relevance and
    /// pagination in the route after this object has passed whole-object authorization.
    pub fn memory_read(
        &self,
        key: &ObjectKey,
        client: &str,
        reader: Audience,
    ) -> Result<Option<MemoryView>> {
        let _memo = crate::context_blocks::VisibilityMemo::enter();
        let pin = MemorySnapshot::open(&self.root)?;
        let (kind, id) = object_key(key);
        let Some(revision) = self.head_at(kind, id)? else {
            return Ok(None);
        };
        let Some(audience) = self.memory_row_audience(kind, id, revision, client, reader)? else {
            return Ok(None);
        };
        Ok(self
            .read_revision(kind, id, revision, Some(&pin))?
            .map(|value| MemoryView { revision, audience, value }))
    }

    pub fn memory_list(
        &self,
        kind: &str,
        client: &str,
        reader: Audience,
    ) -> Result<Vec<MemoryView>> {
        self.memory_list_through(kind, client, reader, self.memory_publication_head()?)
    }

    // Publication records each new version in the same transaction as the head. Reuse the
    // change sequence as the paging watermark, as day_blocks does for its revisions.
    pub(crate) fn memory_publication_head(&self) -> Result<i64> {
        self.db.scalar("SELECT COALESCE(MAX(seq),0) FROM changes", &[])
    }

    pub(crate) fn memory_list_through(
        &self,
        kind: &str,
        client: &str,
        reader: Audience,
        through: i64,
    ) -> Result<Vec<MemoryView>> {
        let _memo = crate::context_blocks::VisibilityMemo::enter();
        if !matches!(kind, "thread" | "observation" | "entry") {
            return Err(invalid("unsupported projection type"));
        }
        let pin = MemorySnapshot::open(&self.root)?;
        let ids = self.db.query(
            "SELECT h.id,h.revision FROM memory_heads h JOIN memory_revisions r USING(kind,id,revision)
             WHERE h.kind=? AND h.denied=0 AND r.unavailable=0 AND NOT EXISTS (
                SELECT 1 FROM changes c WHERE c.seq>? AND c.entity='memory' AND c.entity_id=h.id
             ) ORDER BY h.id",
            &[text(kind), int(through)],
            |r| (r.text(0), r.int(1)),
        )?;
        let mut out = Vec::new();
        for (id, revision) in ids {
            let Some(audience) = self.memory_row_audience(kind, &id, revision, client, reader)? else {
                continue;
            };
            if let Some(value) = self.read_revision(kind, &id, revision, Some(&pin))? {
                out.push(MemoryView { revision, audience, value });
            }
        }
        Ok(out)
    }

    pub fn memory_changes(&self, client: &str, reader: Audience) -> Result<Vec<ChangeNote>> {
        let _memo = crate::context_blocks::VisibilityMemo::enter();
        let ids = self.db.query(
            "SELECT id,revision FROM memory_heads WHERE kind='change' ORDER BY id",
            &[],
            |r| (r.text(0), r.int(1)),
        )?;
        let mut out = Vec::new();
        for (id, rev) in ids {
            if !self.memory_row_visible("change", &id, rev, client, reader)? {
                continue;
            }
            let value = self.db.first(
                "SELECT body FROM memory_revisions WHERE kind='change' AND id=? AND revision=?",
                &[text(&id), int(rev)],
                |r| r.text(0),
            )?;
            if let Some(value) = value {
                let mut note = decode::<StoredChange>(&value)?.note;
                let hash=self.db.first("SELECT file_hash FROM memory_revisions WHERE kind='change' AND id=? AND revision=?",
                    &[text(&id),int(rev)],|r|r.text(0))?.ok_or_else(||invalid("missing change digest"))?;
                let file = VersionFile::try_from(hash).map_err(invalid)?;
                let bytes = read_version_file(&MemorySnapshot::open(&self.root)?, &file)?;
                let markdown = std::str::from_utf8(&bytes)
                    .map_err(|_| invalid("invalid Markdown encoding"))?;
                let (_, statement) = markdown
                    .split_once("\n---\n\n")
                    .ok_or_else(|| invalid("invalid change header"))?;
                note.statement = statement.trim_end().into();
                out.push(note);
            }
        }
        out.sort_by_key(|note| note.at);
        Ok(out)
    }

    pub(super) fn write_version(
        &self,
        kind: &str,
        id: &str,
        body: Option<&str>,
        hash: Option<&str>,
        level: Audience,
        events: &BTreeSet<String>,
        blocks: &BTreeSet<BlockRevision>,
    ) -> Result<i64> {
        let revision = self.head_at(kind, id)?.unwrap_or(0) + 1;
        self.db.execute(
            "INSERT INTO memory_revisions(kind,id,revision,at_ms,body,file_hash,audience,unavailable)
             VALUES(?,?,?,?,?,?,?,?)",
            &[text(kind),text(id),int(revision),int(self.clock.now_ms()),opt_text(body),opt_text(hash),text(audience_value(level)),int(i64::from(body.is_none()))],
        )?;
        self.db.execute(
            "INSERT INTO memory_heads(kind,id,revision) VALUES(?,?,?) ON CONFLICT(kind,id) DO UPDATE SET revision=excluded.revision",
            &[text(kind),text(id),int(revision)],
        )?;
        for event in events {
            self.db.execute(
                "INSERT INTO memory_inputs VALUES(?,?,?,?)",
                &[text(kind), text(id), int(revision), text(event)],
            )?;
        }
        for block in blocks {
            self.db.execute(
                "INSERT INTO memory_blocks VALUES(?,?,?,?,?)",
                &[
                    text(kind),
                    text(id),
                    int(revision),
                    text(&block.id),
                    int(block.revision),
                ],
            )?;
        }
        self.record_change("memory", id, "update")?;
        Ok(revision)
    }

    pub(super) fn write_record(
        &self,
        key: &ObjectKey,
        mut value: MemoryRecord,
        events: &BTreeSet<String>,
        blocks: &BTreeSet<BlockRevision>,
        files: &MemoryPublication,
    ) -> Result<i64> {
        let (kind, id) = object_key(key);
        let (level, file) = match &mut value {
            MemoryRecord::Thread(_) => (Audience::External, None),
            MemoryRecord::Observation(row) => (row.value.audience, None),
            MemoryRecord::Entry(row) => {
                row.version = self.head_at(kind, id)?.unwrap_or(0) + 1;
                row.updated_at = self.clock.now_ms();
                (
                    row.entry.audience,
                    Some(files.stage(&row.markdown(|reference| &reference.id)?)?),
                )
            }
        };
        redact_entry_body(&mut value);
        self.write_version(
            kind,
            id,
            Some(&encode(&value)?),
            file.as_ref().map(VersionFile::digest),
            level,
            events,
            blocks,
        )
    }

    fn attach_link(&self, thread: &mut WorkThread<Ref>, link: &BlockLink<Ref>, inputs: &Inputs) {
        if !thread.blocks.contains(link) {
            thread.blocks.push(link.clone());
            thread.refs.extend(link.refs.iter().cloned());
            thread.refs.sort();
            thread.refs.dedup();
        }
        let mut dates = link
            .refs
            .iter()
            .filter_map(|reference| inputs.times.get(reference))
            .copied();
        if let Some(first) = dates.next() {
            let (start, end) = dates.fold((first, first), |(a, b), at| (a.min(at), b.max(at)));
            thread.first_seen = thread.first_seen.min(start);
            if end > thread.last_active {
                thread.state = ThreadState::Active;
            }
            thread.last_active = thread.last_active.max(end);
        }
    }

    pub(super) fn apply_memory(
        &self,
        proposals: &[MemoryProposal<Ref>],
        source_blocks: &[BlockRevision],
        inputs: &Inputs,
        files: &MemoryPublication,
    ) -> Result<Revisions> {
        let mut edits: BTreeMap<ObjectKey, MemoryRecord> = BTreeMap::new();
        let now = self.clock.now_ms();
        for proposal in proposals {
            match proposal {
                MemoryProposal::Observe { observation } => {
                    let key = ObjectKey::Observation(observation.id.clone());
                    let mut observation = observation.clone();
                    self.resolve_staged(&mut observation.refs, &edits)?;
                    if let Some(MemoryRecord::Observation(old)) = self.overlay(&key, &edits)? {
                        if old.value == observation {
                            continue;
                        }
                        let Some(confirmed) = old.confirm(&observation, now)? else {
                            continue;
                        };
                        edits.insert(key, MemoryRecord::Observation(confirmed));
                    } else if !self.duplicate_memory_event(&observation, inputs, &edits)? {
                        edits.insert(key, MemoryRecord::Observation(observation.observe(now)?));
                    }
                }
                MemoryProposal::Invalidate {
                    observation,
                    replaced_by,
                } => {
                    let key = ObjectKey::Observation(observation.clone());
                    let Some(MemoryRecord::Observation(old)) = self.overlay(&key, &edits)? else {
                        return Err(denied("memory_observation_missing"));
                    };
                    let Some(MemoryRecord::Observation(new)) =
                        self.overlay(&ObjectKey::Observation(replaced_by.clone()), &edits)?
                    else {
                        return Err(denied("memory_replacement_missing"));
                    };
                    let explicit = new.value.refs.iter().any(|r| {
                        r.kind == "note" || inputs.times.get(r) == Some(&new.value.valid_from)
                    });
                    edits.insert(
                        key,
                        MemoryRecord::Observation(old.invalidate(&new, now, explicit)?),
                    );
                }
                MemoryProposal::ThreadUpsert { thread } => {
                    self.upsert_thread(thread, inputs, &mut edits)?;
                }
                MemoryProposal::ThreadLink { thread, block } => {
                    let key = ObjectKey::Thread(thread.clone());
                    let mut row = self.overlay_thread(&key, &edits)?;
                    self.attach_link(&mut row, block, inputs);
                    edits.insert(key, MemoryRecord::Thread(row));
                }
                MemoryProposal::ThreadMerge { from, into, .. } => {
                    let from = ObjectKey::Thread(from.clone());
                    let into = ObjectKey::Thread(into.clone());
                    let mut origin = self.overlay_thread(&from, &edits)?;
                    let mut target = self.overlay_thread(&into, &edits)?;
                    if (target.first_seen, &target.id) > (origin.first_seen, &origin.id) {
                        return Err(invalid("thread merge must retain the earlier identity"));
                    }
                    for link in &origin.blocks {
                        self.attach_link(&mut target, link, inputs);
                    }
                    target.first_seen = target.first_seen.min(origin.first_seen);
                    target.last_active = target.last_active.max(origin.last_active);
                    target.refs.extend(origin.refs.iter().cloned());
                    target.refs.sort();
                    target.refs.dedup();
                    origin.state = ThreadState::Closed;
                    origin.relations.push(ThreadRelation {
                        kind: RelationKind::MergedInto,
                        thread: target.id.clone(),
                    });
                    edits.insert(from, MemoryRecord::Thread(origin));
                    edits.insert(into, MemoryRecord::Thread(target));
                }
                MemoryProposal::ThreadSplit {
                    from,
                    thread,
                    blocks,
                } => {
                    let source = ObjectKey::Thread(from.clone());
                    let mut original = self.overlay_thread(&source, &edits)?;
                    for link in blocks {
                        if !original.blocks.iter().any(|old| {
                            old.block == link.block
                                && link.refs.iter().all(|r| old.refs.contains(r))
                        }) {
                            return Err(denied("memory_split_link_missing"));
                        }
                    }
                    self.upsert_thread(thread, inputs, &mut edits)?;
                    let key = ObjectKey::Thread(thread.id.clone());
                    let mut new = self.overlay_thread(&key, &edits)?;
                    for link in blocks {
                        for prior in &mut original.blocks {
                            if prior.block == link.block {
                                prior.refs.retain(|r| !link.refs.contains(r));
                            }
                        }
                        self.attach_link(&mut new, link, inputs);
                    }
                    original.blocks.retain(|link| !link.refs.is_empty());
                    new.relations.push(ThreadRelation {
                        kind: RelationKind::SplitFrom,
                        thread: from.clone(),
                    });
                    edits.insert(source, MemoryRecord::Thread(original));
                    edits.insert(key, MemoryRecord::Thread(new));
                }
                MemoryProposal::EntryUpsert { entry } => {
                    let key = ObjectKey::Entry(entry.id.clone());
                    let mut entry = entry.clone();
                    self.resolve_staged(&mut entry.line.refs, &edits)?;
                    for sentence in &mut entry.paragraph {
                        self.resolve_staged(&mut sentence.refs, &edits)?;
                    }
                    if let Some(MemoryRecord::Entry(row)) = self.overlay(&key, &edits)? {
                        if row.entry == entry {
                            continue;
                        }
                    }
                    edits.insert(
                        key,
                        MemoryRecord::Entry(EntryVersion {
                            entry,
                            version: 1,
                            updated_at: now,
                            status: EntryStatus::Preliminary,
                        }),
                    );
                }
            }
        }

        let mut updated = BTreeMap::new();
        for (key, value) in edits {
            let (kind, id) = object_key(&key);
            let before = self.head_at(kind, id)?;
            if self
                .read_revision(kind, id, before.unwrap_or(0), None)?
                .as_ref()
                == Some(&value)
            {
                continue;
            }
            let mut events = inputs.events.clone();
            let mut blocks: BTreeSet<_> = source_blocks.iter().cloned().collect();
            // Every changed record inherits previously required inputs of edited objects, including
            // both sides of a split/merge. This deliberately prefers hiding a whole derived object.
            for affected in proposals
                .iter()
                .flat_map(mutation_targets)
                .chain(std::iter::once(key.clone()))
            {
                let (k, i) = object_key(&affected);
                if let Some(prior) = self.head_at(k, i)? {
                    events.extend(self.memory_revision_events(k, i, prior)?);
                    blocks.extend(self.memory_revision_blocks(k, i, prior)?);
                }
            }
            let after = self.write_record(&key, value, &events, &blocks, files)?;
            updated.insert(key, (before, after));
        }
        Ok(updated)
    }

    fn overlay(
        &self,
        key: &ObjectKey,
        edits: &BTreeMap<ObjectKey, MemoryRecord>,
    ) -> Result<Option<MemoryRecord>> {
        if let Some(row) = edits.get(key) {
            return Ok(Some(row.clone()));
        }
        Ok(self.read_current(key)?.map(|(_, row)| row))
    }

    fn overlay_thread(
        &self,
        key: &ObjectKey,
        edits: &BTreeMap<ObjectKey, MemoryRecord>,
    ) -> Result<WorkThread<Ref>> {
        match self.overlay(key, edits)? {
            Some(MemoryRecord::Thread(row)) => Ok(row),
            _ => Err(denied("memory_thread_missing")),
        }
    }

    fn resolve_staged(
        &self,
        refs: &mut [Ref],
        edits: &BTreeMap<ObjectKey, MemoryRecord>,
    ) -> Result<()> {
        for r in refs {
            if r.kind == "observation" && r.revision == "staged" {
                let key = ObjectKey::Observation(r.id.clone());
                let current = self.head_at("observation", &r.id)?.unwrap_or(0);
                let revision = current + i64::from(edits.contains_key(&key));
                if revision <= 0 {
                    return Err(denied("memory_staged_observation_missing"));
                }
                r.revision = revision.to_string();
            }
        }
        Ok(())
    }

    fn upsert_thread(
        &self,
        thread: &ThreadDraft<Ref>,
        inputs: &Inputs,
        edits: &mut BTreeMap<ObjectKey, MemoryRecord>,
    ) -> Result<()> {
        let key = ObjectKey::Thread(thread.id.clone());
        let mut summary = ThreadSummary {
            line: thread.line.clone(),
            paragraph: thread.paragraph.clone(),
        };
        let mut pending = thread.pending.clone();
        self.resolve_staged(&mut summary.line.refs, edits)?;
        for claim in summary.paragraph.iter_mut().chain(&mut pending) {
            self.resolve_staged(&mut claim.refs, edits)?;
        }
        let mut refs: BTreeSet<_> = summary
            .line
            .refs
            .iter()
            .chain(
                summary
                    .paragraph
                    .iter()
                    .chain(&pending)
                    .flat_map(|claim| &claim.refs),
            )
            .cloned()
            .collect();
        let dates: Vec<_> = refs
            .iter()
            .filter_map(|r| inputs.times.get(r))
            .copied()
            .collect();
        let prior = self.overlay(&key, edits)?;
        let mut row = match prior {
            Some(MemoryRecord::Thread(row)) => row,
            _ => {
                let first = dates
                    .iter()
                    .min()
                    .copied()
                    .ok_or_else(|| denied("memory_thread_time_unknown"))?;
                WorkThread {
                    id: thread.id.clone(),
                    title: thread.title.clone(),
                    state: ThreadState::Active,
                    first_seen: first,
                    last_active: first,
                    summary: summary.clone(),
                    people: vec![],
                    blocks: vec![],
                    pending: vec![],
                    relations: vec![],
                    refs: vec![],
                }
            }
        };
        if let Some(first) = dates.iter().min().copied() {
            row.first_seen = row.first_seen.min(first);
        }
        if let Some(last) = dates.iter().max().copied() {
            row.last_active = row.last_active.max(last);
        }
        if let Some(state) = thread.state {
            row.state = state;
        }
        row.title = thread.title.clone();
        row.summary = summary;
        row.people = thread.people.clone();
        row.pending = pending;
        refs.extend(row.blocks.iter().flat_map(|link| link.refs.iter().cloned()));
        row.refs = refs.into_iter().collect();
        edits.insert(key, MemoryRecord::Thread(row));
        Ok(())
    }

    pub(super) fn save_memory_change(
        &self,
        request: &FinishMemoryRun,
        statement: &str,
        changes: &Revisions,
        blocks: &[BlockRevision],
        inputs: &Inputs,
        files: &MemoryPublication,
    ) -> Result<String> {
        let id = format!("change:{}", uuid_v4());
        let note = ChangeNote {
            id: id.clone(),
            at: self.clock.now_ms(),
            changed: changes.keys().cloned().collect(),
            statement: statement.into(),
            run_id: request.run_id.clone(),
            undoable: true,
        };
        let file = files.stage(&note.markdown()?)?;
        let mut events = inputs.events.clone();
        let mut deps: BTreeSet<_> = blocks.iter().cloned().collect();
        for (key, (_, after)) in changes {
            let (kind, target) = object_key(key);
            events.extend(self.memory_revision_events(kind, target, *after)?);
            deps.extend(self.memory_revision_blocks(kind, target, *after)?);
        }
        let record = StoredChange {
            note: ChangeNote {
                statement: String::new(),
                ..note
            },
            revisions: changes
                .iter()
                .map(|(key, (before, after))| (key.clone(), *before, *after))
                .collect(),
        };
        // Keep batch summaries local unless their own authorized sentences can be projected.
        self.write_version(
            "change",
            &id,
            Some(&encode(&record)?),
            Some(file.digest()),
            Audience::Owner,
            &events,
            &deps,
        )?;
        Ok(id)
    }

    // Only the authenticated owner may open a note cited by memory. Feedback with no
    // public evidence representation remains private to the memory store.
    pub(crate) fn context_self_note(&self, id: &str) -> Result<Option<serde_json::Value>> {
        self.db.first(
            "SELECT content,created_at FROM memory_notes WHERE id=? AND kind IN ('statement','answer','correction')",
            &[text(id)], |r| serde_json::json!({
                "status":"available", "source":"note", "time":r.int(1),
                "excerpt":r.text(0).chars().take(1200).collect::<String>(),
            }),
        )
    }

    pub(super) fn memory_note_readable(&self, id: &str, client: &str) -> Result<bool> {
        let note = self.db.first(
            "SELECT n.kind,n.target FROM memory_notes n JOIN clients c ON c.client_id=?
             WHERE n.id=? AND n.kind IN ('statement','answer') AND c.transport='internal'
             AND c.revoked_ms IS NULL",
            &[text(client), text(id)], |r| (r.text(0), r.opt_text(1)),
        )?;
        match note {
            Some((_, None)) => Ok(true),
            Some((kind, Some(question))) if kind == "answer" => self.question_answer_is_recorded(&question, id),
            _ => Ok(false),
        }
    }

    pub(super) fn memory_denials(&self) -> Result<Vec<Denial>> {
        let rows = self.db.query(
            "SELECT target,claim,families FROM memory_denials",
            &[],
            |r| (r.text(0), r.text(1), r.text(2)),
        )?;
        rows.into_iter()
            .map(|(target, claim, families)| {
                Ok(Denial {
                    target,
                    claim: decode(&claim)?,
                    families: decode(&families)?,
                })
            })
            .collect()
    }
}

pub(super) fn protected_claim(claim: &ClaimKey) -> ClaimKey {
    use crate::sha256_hex;
    ClaimKey {
        about: sha256_hex(&claim.about),
        predicate: sha256_hex(&claim.predicate),
        scene: sha256_hex(&claim.scene),
        value: sha256_hex(&claim.value),
    }
}

fn mutation_targets(proposal: &MemoryProposal<Ref>) -> Vec<ObjectKey> {
    match proposal {
        MemoryProposal::ThreadMerge { from, into, .. } => vec![
            ObjectKey::Thread(from.clone()),
            ObjectKey::Thread(into.clone()),
        ],
        MemoryProposal::ThreadSplit { from, thread, .. } => vec![
            ObjectKey::Thread(from.clone()),
            ObjectKey::Thread(thread.id.clone()),
        ],
        MemoryProposal::Invalidate {
            observation,
            replaced_by,
        } => vec![
            ObjectKey::Observation(observation.clone()),
            ObjectKey::Observation(replaced_by.clone()),
        ],
        _ => vec![],
    }
}

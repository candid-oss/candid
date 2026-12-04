//! SQLite narrows and orders the candidates. Live evidence checks still decide which rows fill the page.
use super::{encode, MemoryRecord, MemorySnapshot, MemoryView, Ref};
use crate::{
    db::{int, text, RowExt, P},
    memory_rules::{Audience, ChangeNote, ThreadState, WorkThread},
    query::context_tools::ContextPage,
    Result, TimelineStore,
};
use std::{collections::BTreeSet, ops::Range};

enum Kind {
    Thread,
    Entry,
    Change,
}

impl Kind {
    fn sql(&self) -> (&'static str, &'static str) {
        match self {
            Self::Thread => ("thread", "json_extract(r.body,'$.record.last_active')"),
            Self::Entry => ("entry", "json_extract(r.body,'$.record.updated_at')"),
            Self::Change => ("change", "json_extract(r.body,'$.note.at')"),
        }
    }
}

enum Order {
    Page,
    Id,
    Oldest,
    Latest,
}

impl Order {
    fn sql(&self) -> &'static str {
        match self {
            Self::Page => "position DESC,h.id ASC",
            Self::Id => "h.id ASC",
            Self::Oldest => "position ASC,h.id ASC",
            Self::Latest => "position DESC,h.id DESC",
        }
    }

    fn after(&self, at: &str, position: i64, id: &str) -> (String, Vec<P>) {
        match self {
            Self::Page => (
                format!("({at} < ? OR ({at} = ? AND h.id > ?))"),
                vec![int(position), int(position), text(id)],
            ),
            Self::Id => ("h.id > ?".into(), vec![text(id)]),
            Self::Oldest => (
                format!("({at}, h.id) > (?, ?)"),
                vec![int(position), text(id)],
            ),
            Self::Latest => (
                format!("({at}, h.id) < (?, ?)"),
                vec![int(position), text(id)],
            ),
        }
    }
}

struct Selection<'a> {
    kind: Kind,
    order: Order,
    limit: usize,
    page: Option<&'a ContextPage>,
    ids: Option<&'a BTreeSet<String>>,
    dates: Option<Range<i64>>,
    state: Option<ThreadState>,
}

struct AuthorizedRevision {
    id: String,
    revision: i64,
    audience: Audience,
}

impl Selection<'_> {
    fn new(kind: Kind, order: Order, limit: usize) -> Self {
        Self {
            kind,
            order,
            limit,
            page: None,
            ids: None,
            dates: None,
            state: None,
        }
    }

    fn authorized(
        &self,
        store: &TimelineStore,
        client: &str,
        reader: Audience,
    ) -> Result<(Vec<AuthorizedRevision>, bool)> {
        let (kind, at) = self.kind.sql();
        let mut filters =
            vec!["h.kind=? AND h.denied=0 AND r.unavailable=0 AND r.body IS NOT NULL".to_owned()];
        let mut params = vec![text(kind)];
        if let Some(page) = self.page {
            filters.push("h.id NOT IN (SELECT c.entity_id FROM changes c WHERE c.seq>? AND c.entity='memory')".into());
            params.push(int(page.snapshot()));
        }
        if let Some(ids) = self.ids {
            // A bound JSON array keeps arbitrary ID lists within SQLite's parameter limit.
            filters.push("h.id IN (SELECT value FROM json_each(?))".into());
            params.push(text(encode(ids)?));
        }
        if let Some(dates) = &self.dates {
            filters.push(format!("{at} >= ? AND {at} < ?"));
            params.extend([int(dates.start), int(dates.end)]);
        }
        if let Some(state) = self.state {
            filters.push("json_extract(r.body,'$.record.state') = json_extract(?,'$')".into());
            params.push(text(encode(&state)?));
        }
        let select = format!(
            "SELECT h.id,h.revision,{at} AS position FROM memory_heads h JOIN memory_revisions r USING(kind,id,revision)
             WHERE {}", filters.join(" AND ")
        );
        let finish = format!("ORDER BY {} LIMIT ?", self.order.sql());
        let batch_size = self.limit.clamp(16, 128);
        let mut after = self
            .page
            .and_then(ContextPage::after)
            .map(|(at, id)| (at, id.to_owned()));
        let mut authorized = Vec::new();
        loop {
            let mut bindings = params.clone();
            let sql = if let Some((time, id)) = &after {
                let (predicate, values) = self.order.after(at, *time, id);
                bindings.extend(values);
                format!("{select} AND {predicate} {finish}")
            } else {
                format!("{select} {finish}")
            };
            bindings.push(int(batch_size as i64));
            let candidates = store
                .db
                .query(&sql, &bindings, |r| {
                    Ok((r.text(0), r.int(1), r.get::<_, i64>(2)?))
                })?
                .into_iter()
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let exhausted = candidates.len() < batch_size;
            after = candidates.last().map(|(id, _, at)| (*at, id.clone()));

            for (id, revision, _) in candidates {
                let Some(audience) =
                    store.memory_row_audience(kind, &id, revision, client, reader)?
                else {
                    continue;
                };
                // A visible extra row means more results. Its Markdown is for the next request.
                if authorized.len() == self.limit {
                    return Ok((authorized, true));
                }
                authorized.push(AuthorizedRevision {
                    id,
                    revision,
                    audience,
                });
                if self.page.is_none() && authorized.len() == self.limit {
                    return Ok((authorized, false));
                }
            }
            if exhausted {
                return Ok((authorized, false));
            }
        }
    }
}

impl TimelineStore {
    fn select_memories(
        &self,
        client: &str,
        reader: Audience,
        selection: Selection<'_>,
    ) -> Result<(Vec<MemoryView>, bool)> {
        let _memo = crate::context_blocks::VisibilityMemo::enter();
        let pin = MemorySnapshot::open(&self.root)?;
        let (kind, _) = selection.kind.sql();
        let (revisions, more) = selection.authorized(self, client, reader)?;
        let mut records = Vec::with_capacity(revisions.len());
        for AuthorizedRevision {
            id,
            revision,
            audience,
        } in revisions
        {
            if let Some(value) = self.read_revision(kind, &id, revision, Some(&pin))? {
                records.push(MemoryView {
                    revision,
                    audience,
                    value,
                });
            }
        }
        Ok((records, more))
    }

    pub(crate) fn memory_thread_page(
        &self,
        client: &str,
        reader: Audience,
        page: &ContextPage,
        state: Option<ThreadState>,
        limit: usize,
    ) -> Result<(Vec<MemoryView>, bool)> {
        self.select_memories(
            client,
            reader,
            Selection {
                page: Some(page),
                state,
                ..Selection::new(Kind::Thread, Order::Page, limit)
            },
        )
    }

    pub(crate) fn memory_entry_page(
        &self,
        client: &str,
        reader: Audience,
        page: &ContextPage,
        ids: Option<&BTreeSet<String>>,
        limit: usize,
    ) -> Result<(Vec<MemoryView>, bool)> {
        self.select_memories(
            client,
            reader,
            Selection {
                page: Some(page),
                ids,
                ..Selection::new(Kind::Entry, Order::Page, limit)
            },
        )
    }

    pub(in crate::memory_store) fn has_readable_memory_entry(
        &self,
        client: &str,
        reader: Audience,
    ) -> Result<bool> {
        let (rows, _) = self.select_memories(client, reader, Selection::new(Kind::Entry, Order::Id, 1))?;
        Ok(!rows.is_empty())
    }

    pub(crate) fn memory_day_threads(
        &self,
        client: &str,
        dates: Range<i64>,
        limit: usize,
    ) -> Result<Vec<MemoryView>> {
        // Today has always taken the first matching IDs, with no recency sort.
        let (rows, _) = self.select_memories(
            client,
            Audience::Owner,
            Selection {
                dates: Some(dates),
                ..Selection::new(Kind::Thread, Order::Id, limit)
            },
        )?;
        Ok(rows)
    }

    pub(crate) fn memory_recent_active_thread(
        &self,
        client: &str,
        dates: Range<i64>,
    ) -> Result<Option<WorkThread<Ref>>> {
        // Match the last of equal timestamps in the original ID-ordered history.
        let (rows, _) = self.select_memories(
            client,
            Audience::Owner,
            Selection {
                dates: Some(dates),
                state: Some(ThreadState::Active),
                ..Selection::new(Kind::Thread, Order::Latest, 1)
            },
        )?;
        Ok(rows.into_iter().find_map(|row| match row.value {
            MemoryRecord::Thread(thread) => Some(thread),
            _ => None,
        }))
    }

    pub(crate) fn memory_day_changes(
        &self,
        client: &str,
        dates: Range<i64>,
        limit: usize,
    ) -> Result<Vec<ChangeNote>> {
        let _memo = crate::context_blocks::VisibilityMemo::enter();
        let pin = MemorySnapshot::open(&self.root)?;
        let selection = Selection {
            dates: Some(dates),
            ..Selection::new(Kind::Change, Order::Oldest, limit)
        };
        let (rows, _) = selection.authorized(self, client, Audience::Owner)?;
        let mut notes = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some(note) = self.read_memory_change(&row.id, row.revision, &pin)? {
                notes.push(note);
            }
        }
        Ok(notes)
    }
}

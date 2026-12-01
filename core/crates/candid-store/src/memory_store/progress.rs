use super::{denied, invalid, Result};
use crate::{
    db::{int, opt_int, text, RowExt},
    memory_coldstart::{self, ColdStartState, Pass},
    memory_rules::Audience,
    TimelineStore,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MemoryBatchProgress {
    pub source: String,
    pub phase: MemoryPhase,
    pub cursor: i64,
    pub input_keys: Vec<String>,
    pub total: Option<i64>,
    pub settled: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryPhase {
    Recent,
    Older,
}
impl MemoryPhase {
    fn name(self) -> &'static str {
        match self {
            Self::Recent => "recent",
            Self::Older => "older",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct MemorySourceProgress {
    pub source: String,
    pub phase: MemoryPhase,
    pub cursor: Option<i64>,
    pub total: Option<i64>,
    pub processed: i64,
    pub settled: bool,
    pub reason: Option<String>,
    pub needs_user_action: bool,
    pub progressed_at: Option<i64>,
}

impl TimelineStore {
    pub(super) fn commit_memory_progress(
        &self,
        client: &str,
        progress: &MemoryBatchProgress,
        events: &BTreeSet<String>,
    ) -> Result<()> {
        let (ctx, false) = self
            .load_client(client)?
            .ok_or_else(|| denied("memory_client_unavailable"))?
        else {
            return Err(denied("memory_client_unavailable"));
        };
        if !ctx.allowed_sources.contains(&progress.source)
            || progress.cursor < 0
            || progress.total.is_some_and(|total| total < 0)
            || progress.input_keys.len() > 256
        {
            return Err(invalid("invalid backfill progress"));
        }
        let phase = progress.phase.name();
        self.db.execute("INSERT INTO memory_progress(source,phase,cursor,total,settled,progressed_at)
            VALUES(?,?,?,?,?,?) ON CONFLICT(source,phase) DO UPDATE SET cursor=MAX(COALESCE(cursor,0),excluded.cursor),
            total=COALESCE(total,excluded.total),settled=MAX(settled,excluded.settled),reason=NULL,needs_user_action=0,
            progressed_at=excluded.progressed_at",
            &[text(&progress.source),text(phase),int(progress.cursor),opt_int(progress.total),int(i64::from(progress.settled)),int(self.clock.now_ms())])?;
        for key in &progress.input_keys {
            if !events.contains(key)
                || self.db.scalar(
                    "SELECT COUNT(*) FROM events WHERE event_id=? AND source_id=?",
                    &[text(key), text(&progress.source)],
                )? != 1
            {
                return Err(denied("memory_progress_input_outside_run"));
            }
            self.db.execute(
                "INSERT OR IGNORE INTO memory_processed VALUES(?,?,?)",
                &[text(&progress.source), text(phase), text(key)],
            )?;
        }
        Ok(())
    }

    pub fn memory_coldstart(
        &self,
        client: &str,
        reader: Audience,
    ) -> Result<(ColdStartState, Vec<MemorySourceProgress>)> {
        let Some((ctx, false)) = self.load_client(client)? else {
            return Err(denied("memory_client_unavailable"));
        };
        let mut progress = Vec::new();
        for source in ctx.allowed_sources {
            progress.extend(self.db.query(
                "SELECT phase,cursor,total,(SELECT COUNT(*) FROM memory_processed m
                 WHERE m.source=p.source AND m.phase=p.phase),settled,reason,needs_user_action,progressed_at
                 FROM memory_progress p WHERE source=? ORDER BY phase",
                &[text(&source)],|r|MemorySourceProgress{
                    source:source.clone(),phase:if r.text(0)=="recent"{MemoryPhase::Recent}else{MemoryPhase::Older},
                    cursor:r.opt_int(1),total:r.opt_int(2),processed:r.int(3),settled:r.int(4)!=0,
                    reason:r.opt_text(5),needs_user_action:r.int(6)!=0,progressed_at:r.opt_int(7),
                })?);
        }
        let pass = |phase| {
            let mut rows = progress.iter().filter(|row| row.phase == phase).peekable();
            if rows.peek().is_none() {
                Pass::Pending
            } else if rows.all(|row| row.settled) {
                Pass::Settled
            } else {
                Pass::Processing
            }
        };
        let has_grounded = !self.memory_list("entry", client, reader)?.is_empty();
        Ok((
            memory_coldstart::state(
                pass(MemoryPhase::Recent),
                pass(MemoryPhase::Older),
                has_grounded,
            ),
            progress,
        ))
    }
}

impl TimelineStore {
    /// Persist enumeration or a recoverable wait independently of publication. The
    /// successful count and cursor can only advance in finish_memory_run.
    pub fn memory_waiting(
        &self,
        client: &str,
        source: &str,
        phase: MemoryPhase,
        total: Option<i64>,
        reason: Option<&str>,
        needs_user_action: bool,
    ) -> Result<()> {
        let (ctx, false) = self
            .load_client(client)?
            .ok_or_else(|| denied("memory_client_unavailable"))?
        else {
            return Err(denied("memory_client_unavailable"));
        };
        if !ctx
            .allowed_sources
            .iter()
            .any(|candidate| candidate == source)
            || !ctx.scope.writes.iter().any(|write| write == "memory")
            || total.is_some_and(|total| total < 0)
        {
            return Err(denied("memory_progress_source_unavailable"));
        }
        self.db.execute("INSERT INTO memory_progress(source,phase,total,reason,needs_user_action)
            VALUES(?,?,?,?,?) ON CONFLICT(source,phase) DO UPDATE SET total=COALESCE(total,excluded.total),
            reason=excluded.reason,needs_user_action=excluded.needs_user_action WHERE settled=0",
            &[text(source),text(phase.name()),opt_int(total),crate::db::opt_text(reason),int(i64::from(needs_user_action))])
    }
}

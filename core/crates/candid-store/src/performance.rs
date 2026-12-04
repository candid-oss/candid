//! Internal query accelerators and transactional invalidation for background work.
//! Revisions contain no user content; permission checks still run when work executes.
use crate::{db::{int, text, Db, RowExt}, Result, TimelineStore};
use serde_json::{json, Value};
use std::collections::HashMap;

struct QueuedJob {
    id: String,
    kind: String,
    feature: Option<String>,
    input_ms: i64,
    order_group: Option<String>,
    order_ms: i64,
    ingest_seq: i64,
    manual: i64,
}

pub(crate) fn install(db: &Db) -> Result<()> {
    db.script("CREATE INDEX events_source_key ON events(source_key);\n\
        CREATE INDEX jobs_pending ON jobs(state,next_run_ms,created_ms) WHERE state IN ('queued','running');\n\
        CREATE INDEX media_parts_recording ON media_parts(recording_id);\n\
        CREATE TABLE background_revisions(domain TEXT PRIMARY KEY,revision INTEGER NOT NULL) STRICT;\n\
        INSERT INTO background_revisions VALUES('jobs',0),('workflows',0);")?;
    for (domain, tables) in [
        ("jobs", & ["jobs", "job_checkpoints"][..]),
        ("workflows", & ["media_objects", "media_parts", "media_edits", "media_deleted", "media_recognitions", "corrections", "digests"][..]),
    ] {
        for table in tables {
            for action in ["INSERT", "UPDATE", "DELETE"] {
                db.script(&format!("CREATE TRIGGER background_{table}_{action} AFTER {action} ON {table} BEGIN UPDATE background_revisions SET revision=revision+1 WHERE domain='{domain}'; END;"))?;
            }
        }
    }
    // Sync timestamps do not change authorization. A policy/status change must invalidate immediately.
    for (action, condition) in [("INSERT", ""), ("DELETE", ""), ("UPDATE", "WHEN OLD.policy_json IS NOT NEW.policy_json OR OLD.status IS NOT NEW.status OR OLD.kind IS NOT NEW.kind OR OLD.display_name IS NOT NEW.display_name")] {
        db.script(&format!("CREATE TRIGGER background_sources_{action} AFTER {action} ON sources {condition} BEGIN UPDATE background_revisions SET revision=revision+1 WHERE domain='workflows'; END;"))?;
    }
    for (action, row) in [("INSERT", "NEW"), ("UPDATE", "NEW"), ("DELETE", "OLD")] {
        let changed = if action == "UPDATE" { "AND OLD.value IS NOT NEW.value" } else { "" };
        db.script(&format!("CREATE TRIGGER background_meta_{action} AFTER {action} ON store_meta WHEN ({row}.key GLOB 'models.*' OR {row}.key GLOB 'workflows.*' OR {row}.key GLOB 'voice*' OR {row}.key IN ('features.settings/1','automation.config/1','automation.quality/1')) {changed} BEGIN UPDATE background_revisions SET revision=revision+1 WHERE domain='workflows'; END;"))?;
    }
    Ok(())
}

/// Media projection depends on media evidence and its grants, not unrelated connector health or models.
pub(crate) fn install_media_projection(db: &Db) -> Result<()> {
    db.script("INSERT INTO background_revisions VALUES('media_projection',0);
        CREATE INDEX events_projection_owner ON events(json_extract(payload_json,'$.native_projection_owner')) WHERE kind='speech.segment';")?;
    for table in ["media_objects", "media_parts", "media_edits", "media_deleted", "media_recognitions", "corrections", "digests"] {
        for action in ["INSERT", "UPDATE", "DELETE"] {
            db.script(&format!("CREATE TRIGGER projection_{table}_{action} AFTER {action} ON {table} BEGIN UPDATE background_revisions SET revision=revision+1 WHERE domain='media_projection'; END;"))?;
        }
    }
    let media = |row: &str| format!("{row}.kind IN ('media.import','mac.microphone','mac.system_audio','mac.region')");
    for (action, condition) in [
        ("INSERT", media("NEW")),
        ("DELETE", media("OLD")),
        ("UPDATE", format!("({} OR {}) AND (OLD.policy_json IS NOT NEW.policy_json OR OLD.status IS NOT NEW.status OR OLD.kind IS NOT NEW.kind OR OLD.display_name IS NOT NEW.display_name)", media("OLD"), media("NEW"))),
    ] {
        db.script(&format!("CREATE TRIGGER projection_sources_{action} AFTER {action} ON sources WHEN {condition} BEGIN UPDATE background_revisions SET revision=revision+1 WHERE domain='media_projection'; END;"))?;
    }
    for (action, row) in [("INSERT", "NEW"), ("UPDATE", "NEW"), ("DELETE", "OLD")] {
        let changed = if action == "UPDATE" { "AND OLD.value IS NOT NEW.value" } else { "" };
        db.script(&format!("CREATE TRIGGER projection_meta_{action} AFTER {action} ON store_meta WHEN {row}.key GLOB 'voice*' {changed} BEGIN UPDATE background_revisions SET revision=revision+1 WHERE domain='media_projection'; END;"))?;
    }
    Ok(())
}

impl TimelineStore {
    pub fn background_data_revision(&self) -> Result<i64> { self.current_seq() }

    pub fn background_revision(&self, domain: &str) -> Result<i64> {
        self.db.scalar("SELECT revision FROM background_revisions WHERE domain=?", &[text(domain)])
    }

    /// Internal worker input: only due queued work and expired leases, never historical job details.
    pub fn pending_workflow_jobs(&self) -> Result<Value> {
        let jobs = self.pending_job_queue()?.iter().map(|(id, ..)| self.job_command(&json!({"action":"get","id":id}))).collect::<Result<Vec<_>>>()?;
        Ok(json!({"jobs":jobs}))
    }

    /// Due jobs as `(job_id, kind, feature)`. Explicit requests lead, then the automatic day/kind order.
    /// Ordered jobs inherit their group's best priority and remain chronological within the group.
    /// First-run groups use a separate rank for each local day.
    ///
    /// The power gate applies here first, so held work is not prepared only to be refused every round: in the
    /// manual pace only manual jobs come back; while heavy work is held, kinds registered as heavy and jobs already
    /// parked by the gate stay out. Held jobs carry the gate's reason, and the reason is cleared once it no longer
    /// applies (the job is then tried again and may wait for something else). Pausing organization keeps automatic
    /// jobs queued without preparing their inputs, independently of the power pace.
    pub fn pending_job_queue(&self) -> Result<Vec<(String, String, Option<String>)>> {
        // The first processing run admits its own jobs like Run Now (docs/specs/fresh-start.md#first-run).
        self.fresh_start_admit()?;
        let now = self.clock.now_ms();
        let kinds = crate::job_priority::kind_filter();
        let organization_gate = self.organization_queue_filter()?;
        let organization_filter = organization_gate.as_deref().unwrap_or("1");
        let organization_wait = crate::feature_settings::WAITING_ORGANIZATION;
        // Clear obsolete waits too, including retention jobs parked by an earlier core.
        self.db.execute(&format!("UPDATE jobs SET error_code=NULL WHERE state='queued' AND {kinds} AND {organization_filter} AND error_code=?"), &[text(organization_wait)])?;
        if organization_gate.is_some() {
            self.db.execute(&format!("UPDATE jobs SET error_code=? WHERE state='queued' AND NOT ({organization_filter}) AND error_code IS NOT ?"), &[text(organization_wait), text(organization_wait)])?;
        }
        let heavy = crate::job_priority::heavy_filter();
        let held = format!("COALESCE(error_code,'') IN ('{}')", crate::power::REASONS.join("','"));
        let gate = self.power_gate()?;
        let (park, reason, skip) = match (gate.all, gate.heavy) {
            (Some(r), _) => (Some(format!("{kinds}")), Some(r), "AND manual=1".to_string()),
            (None, Some(r)) => (Some(heavy.clone()), Some(r), format!("AND (manual=1 OR NOT ({heavy} OR {held}))")),
            (None, None) => (None, None, String::new()),
        };
        match (park, reason) {
            (Some(park), Some(reason)) => {
                self.db.execute(&format!("UPDATE jobs SET error_code=? WHERE state='queued' AND manual<>1 AND {park} AND (error_code IS NULL OR ({held} AND error_code<>?))"), &[text(reason), text(reason)])?;
                self.db.execute(&format!("UPDATE jobs SET error_code=NULL WHERE state='queued' AND {held} AND error_code<>? AND NOT (manual<>1 AND {park})"), &[text(reason)])?;
            }
            _ => self.db.execute(&format!("UPDATE jobs SET error_code=NULL WHERE state='queued' AND {held}"), &[])?,
        }
        let sql = format!("SELECT job_id,j.kind,feature,
                COALESCE(
                  CASE j.kind
                    WHEN 'screen.excerpt' THEN COALESCE(e.start_ms,e.ingested_ms)
                    WHEN 'screen.summarize' THEN (SELECT end_ms FROM episodes WHERE episode_id=j.input_ref ORDER BY rev DESC LIMIT 1)
                    WHEN 'items.extract' THEN (SELECT last_ms FROM conversations WHERE conversation_id=j.input_ref)
                    WHEN 'context.read' THEN (SELECT end_ms FROM blocks WHERE block_id=j.input_ref)
                    ELSE COALESCE((SELECT COALESCE(end_ms,start_ms) FROM events WHERE event_id=j.input_ref),
                       (SELECT COALESCE(end_ms,start_ms) FROM events WHERE source_key='media:'||j.input_ref
                        AND kind IN ('audio.recording','image.capture') ORDER BY ingest_seq LIMIT 1))
                  END,created_ms),
                e.app_name,e.title,CASE WHEN j.kind='items.extract' THEN j.input_ref END,
                -- Blocks queued in one scan are read in time order, not in the order of their random job ids.
                CASE WHEN j.kind='context.read' THEN COALESCE((SELECT start_ms FROM blocks WHERE block_id=j.input_ref),j.created_ms)
                     ELSE COALESCE(e.start_ms,e.ingested_ms,j.created_ms) END,
                COALESCE(e.ingest_seq,0),j.manual
             FROM jobs j INDEXED BY jobs_pending
             LEFT JOIN (SELECT event_id,start_ms,ingested_ms,app_name,title,ingest_seq FROM events) e
               ON j.kind='screen.excerpt' AND e.event_id=j.input_ref
             WHERE state IN ('queued','running') AND ((state='queued' AND (next_run_ms IS NULL OR next_run_ms<=?) AND {organization_filter} {skip})
               OR (state='running' AND lease_until_ms<=?)) AND {kinds}");
        let mut rows = self.db.query(&sql, &[int(now), int(now)], |r| QueuedJob {
            id: r.text(0),
            kind: r.text(1),
            feature: r.opt_text(2),
            input_ms: r.int(3),
            order_group: r.opt_text(6).map(|id| format!("items\u{1}{id}")).or_else(|| {
                (r.int(8) != 0).then(|| crate::screen_excerpt::excerpt_order_group(&r.text(4), &r.text(5)))
            }),
            order_ms: r.int(7),
            ingest_seq: r.int(8),
            manual: r.int(9),
        })?;
        let today = self.clock.zone.local(now).date();
        let from = self.clock.zone.day_start(today);
        let to = self.next_local_midnight();
        let today_input = |at| (from..to).contains(&at);
        // During the first processing run the newest day goes through end to end before older days start
        // (docs/specs/fresh-start.md#first-run). Within each day, append a window's frames in order.
        let newest_first = self.fresh_start_running()?;
        let rank = |row: &QueuedJob| (
            !crate::job_priority::requested_priority(&row.kind, row.manual, newest_first),
            if newest_first && crate::fresh_start::run::RUN_KINDS.contains(&row.kind.as_str()) {
                -self.clock.zone.day_start(self.clock.zone.local(row.input_ms).date())
            } else { 0 },
            !today_input(row.input_ms),
            crate::job_priority::job_priority(&row.kind),
        );
        let mut groups = HashMap::new();
        for row in &rows {
            if let Some(group) = &row.order_group {
                let priority = rank(row);
                let days = groups.entry(group.clone()).or_insert_with(HashMap::new);
                let best = days.entry(priority.1).or_insert(priority);
                *best = (*best).min(priority);
            }
        }
        rows.sort_by_cached_key(|row| {
            let own = rank(row);
            let priority = row.order_group.as_ref()
                .and_then(|group| groups.get(group))
                .and_then(|days| days.get(&own.1))
                .copied()
                .unwrap_or(own);
            (priority, row.order_ms, row.ingest_seq, row.id.clone())
        });
        Ok(rows.into_iter().map(|row| (row.id, row.kind, row.feature)).collect())
    }

    /// Abandons queued jobs only for kinds with an explicit useful-age policy.
    /// The reason stays on the job as `expired`. Returns how many.
    pub fn expire_stale_jobs(&self) -> Result<usize> {
        let now = self.clock.now_ms();
        let mut n = 0;
        for c in crate::job_priority::JOB_CLASSES {
            let Some(age) = c.max_age_ms else { continue };
            let pattern = if c.kind.ends_with('.') { format!("{}*", c.kind) } else { c.kind.to_string() };
            let ids = self.db.query("SELECT job_id FROM jobs WHERE state='queued' AND kind GLOB ? AND created_ms<?", &[text(pattern), int(now - age)], |r| r.text(0))?;
            for id in ids {
                self.workflow_invalidate(&id, "expired")?;
                n += 1;
            }
        }
        Ok(n)
    }

    pub fn next_workflow_deadline(&self) -> Result<Option<i64>> {
        let organization_gate = self.organization_queue_filter()?;
        let organization_filter = organization_gate.as_deref().unwrap_or("1");
        let sql = format!("SELECT MIN(CASE state WHEN 'queued' THEN next_run_ms ELSE lease_until_ms END) FROM jobs INDEXED BY jobs_pending WHERE state IN ('queued','running') AND (state='running' OR {organization_filter}) AND {} AND CASE state WHEN 'queued' THEN next_run_ms ELSE lease_until_ms END>?", crate::job_priority::kind_filter());
        self.db.first(&sql, &[int(self.clock.now_ms())], |r| r.opt_int(0)).map(Option::flatten)
    }
}

//! A read-time ledger over retained evidence and the existing durable queue.
use super::context_tools::ContextGap;
use super::core::ClientContext;
use crate::{
    db::{int, text, RowExt},
    sha256_hex, Result, TimelineError, TimelineStore,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LedgerRequest {
    date: Option<String>,
}

#[derive(Default, Serialize)]
struct Counts {
    incoming: i64,
    completed: i64,
    failed: i64,
    discarded: i64,
    waiting: BTreeMap<String, i64>,
    running: i64,
    unlocated_gaps: i64,
}

fn step(kind: &str) -> Option<u8> {
    Some(match kind {
        "screen.excerpt"
        | "speech.recording"
        | "speech.recognize"
        | "workflow.screenshot"
        | "workflow.transcribe"
        | "workflow.title"
        | "workflow.summary" => 1,
        "screen.summarize" => 4,
        "people.judge" | "workflow.speakers" => 6,
        "items.extract" => 7,
        _ => return None,
    })
}

fn gap(id: &str, start: i64, end: Option<i64>, step: u8, reason: &str, filled: bool) -> ContextGap {
    ContextGap {
        id: format!("gap:{}", &sha256_hex(id)[..24]),
        start,
        end,
        step,
        reason_code: reason.into(),
        filled,
        source: None,
        needs_user_action: None,
    }
}

// Only stable machine codes are exposed. Older jobs can contain free-form exception text.
fn reason(code: Option<&str>) -> &str {
    match code {
        Some(
            code @ ("expired"
            | "interrupted_unknown_charge"
            | "offline"
            | "timeout"
            | "invalid_output"
            | "bad_json"
            | "invalid_input"
            | "input_limit"
            | "output_limit"
            | "http_400"
            | "http_401"
            | "http_403"
            | "http_404"
            | "http_422"
            | "paused"
            | "permission_denied"
            | "asleep"
            | "crashed"
            | "source_offline"
            | "waiting_model"
            | "waiting_authorization"
            | "waiting_model_request_rejected"
            | "waiting_feature_remote"
            | "waiting_feature_source"
            | "waiting_feature_budget"
            | "waiting_organization"
            | "waiting_global_budget"
            | "waiting_global_budget_cost_unknown"
            | "waiting_budget"
            | "waiting_budget_cost_unknown"
            | "waiting_power"
            | "waiting_manual"
            | "waiting_thermal"
            | "waiting_low_power"
            | "waiting_recording"
            | "waiting_model_offline"
            | "waiting_model_timeout"
            | "waiting_model_rate_limit"
            | "waiting_model_unavailable"
            | "waiting_store"),
        ) => code,
        Some(_) => "other",
        None => "queued",
    }
}

impl TimelineStore {
    pub(crate) fn ledger(&self, request: &LedgerRequest, client: &str) -> Result<Value> {
        self.audited(
            "ledger",
            client,
            request,
            |r: &Value| r["steps"].as_array().map(|a| a.len() as i64),
            |ctx| {
                let date = request.date.as_deref().unwrap_or("today");
                let now = self.clock.now_ms();
                let local = self.clock.zone.local(now).date();
                let day = match date {
                    "today" => local,
                    "yesterday" => local.pred_opt().unwrap_or(local),
                    _ => chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                        .ok()
                        .filter(|d| d.format("%Y-%m-%d").to_string() == date)
                        .ok_or_else(|| {
                            TimelineError::InvalidInput(
                                "date 须为 YYYY-MM-DD、today 或 yesterday".into(),
                            )
                        })?,
                };
                let start = self.clock.zone.day_start(day);
                let end = self.clock.zone.day_start(day.succ_opt().unwrap_or(day));
                self.ledger_day(ctx, &day.to_string(), start, end)
            },
        )
    }

    fn ledger_day(
        &self,
        ctx: &ClientContext,
        date: &str,
        start: i64,
        end: i64,
    ) -> super::core::QResult<Value> {
        let local = self.db.scalar(
            "SELECT COUNT(*) FROM clients WHERE client_id=? AND transport='internal'",
            &[text(&ctx.id)],
        )? == 1;
        let mut scope = self.event_filter(ctx, None, None, None, None, None, None, None);
        scope.add("e.sensitivity<>'protected'", vec![]);
        let visible = scope.sql();
        let incoming: BTreeMap<_, _> = self.db.query(
            &format!("SELECT s.kind,COUNT(*) FROM events e JOIN sources s USING(source_id)
                      JOIN event_kinds k ON k.kind=e.kind WHERE {visible} AND e.ingested_ms>=? AND e.ingested_ms<?
                      AND k.layer='evidence' AND e.kind<>'coverage.gap'
                      GROUP BY s.kind ORDER BY s.kind"),
            &scope.with(vec![int(start), int(end)]),
            |r| (r.text(0), r.int(1)),
        )?.into_iter().collect();
        let lower = self
            .scope_lower_bound(&ctx.scope)
            .unwrap_or(start)
            .max(start);
        let upper = ctx.scope.time.to.unwrap_or(end).min(end);
        // A gap without an end lasts until the same source records anything else. Capture writes
        // moments it could not read (`text_unavailable`) this way; treating them as open forever made
        // every later day, including future ones, show the same old gaps.
        let capture = self.db.query(
            &format!(
                "SELECT id,start_ms,until,code FROM (
                   SELECT e.event_id AS id,e.start_ms,json_extract(e.payload_json,'$.reason_code') AS code,
                          COALESCE(e.end_ms,(SELECT MIN(n.start_ms) FROM events n WHERE n.source_id=e.source_id
                              AND n.start_ms>e.start_ms AND n.kind<>'coverage.gap')) AS until
                     FROM events e WHERE {visible} AND e.kind='coverage.gap' AND e.start_ms<?)
                 WHERE until IS NULL OR until>? ORDER BY start_ms,id"
            ),
            &scope.with(vec![int(upper), int(lower)]),
            |r| (r.text(0), r.int(1), r.opt_int(2), r.opt_text(3)),
        )?;
        let mut gaps = BTreeMap::<u8, Vec<ContextGap>>::new();
        const MAX_GAPS: usize = 100;
        let mut truncated = BTreeSet::new();
        let mut push_gap = |step: u8, value: ContextGap| {
            let entries = gaps.entry(step).or_default();
            if entries.len() < MAX_GAPS {
                entries.push(value);
            } else {
                truncated.insert(step);
            }
        };
        if lower < upper {
            for (id, at, until, code) in capture {
                // An older open gap can span several days. The queried slice ends at the scope boundary.
                let until = until
                    .map(|t| t.min(upper))
                    .or_else(|| (upper < end).then_some(upper));
                push_gap(
                    1,
                    gap(&id, at.max(lower), until, 1, reason(code.as_deref()), false),
                );
            }
        }

        let mut jobs = BTreeMap::<u8, BTreeMap<String, Counts>>::new();
        // Outside the App, only count jobs whose input directly identifies an authorized event.
        // Older composite jobs reference mutable conversations and episodes, not the exact input.
        if local || ctx.scope.derived {
            let job_scope = if local {
                "1=1".to_string()
            } else {
                format!("j.kind IN ('screen.excerpt','speech.recording','speech.recognize','workflow.screenshot')
                         AND e.event_id IS NOT NULL AND {visible}")
            };
            let mut params = vec![int(start), int(end)];
            if !local {
                params.extend_from_slice(&scope.params);
            }
            let rows = self.db.query(
                &format!("SELECT j.job_id,j.kind,j.state,j.error_code,j.created_ms,
                    COALESCE(e.start_ms,ep.start_ms),COALESCE(e.end_ms,e.start_ms,ep.end_ms),
                    EXISTS (SELECT 1 FROM jobs r WHERE r.kind=j.kind AND r.input_ref=j.input_ref
                        AND r.config_version<>j.config_version AND r.created_ms>=j.created_ms AND r.state='done')
                 FROM jobs j
                 LEFT JOIN events e ON e.event_id=CASE
                    WHEN j.kind GLOB 'speech.*' OR j.kind GLOB 'workflow.*' THEN COALESCE(
                        (SELECT event_id FROM events WHERE event_id=j.input_ref),
                        (SELECT event_id FROM events WHERE source_key='media:'||j.input_ref
                            AND kind IN ('audio.recording','image.capture') ORDER BY ingest_seq LIMIT 1))
                    ELSE j.input_ref END AND e.sensitivity<>'protected'
                 LEFT JOIN episodes ep ON j.kind='screen.summarize' AND ep.episode_id=j.input_ref
                     AND ep.rev=(SELECT MAX(rev) FROM episodes WHERE episode_id=ep.episode_id)
                 WHERE ((j.created_ms>=?1 AND j.created_ms<?2)
                    OR ((j.state='failed' OR j.error_code IN ('expired','interrupted_unknown_charge'))
                        AND COALESCE(e.start_ms,ep.start_ms) IS NOT NULL
                        AND COALESCE(e.start_ms,ep.start_ms)<?2
                        AND COALESCE(e.end_ms,e.start_ms,ep.end_ms)>=?1)) AND ({job_scope})
                 ORDER BY j.created_ms,j.job_id"),
                &params,
                |r| (r.text(0), r.text(1), r.text(2), r.opt_text(3), r.int(4), r.opt_int(5), r.opt_int(6), r.int(7) != 0),
            )?;
            for (id, kind, state, code, created, at, until, filled) in rows {
                let Some(step) = step(&kind) else { continue };
                let missing = state == "failed"
                    || (state == "cancelled"
                        && matches!(
                            code.as_deref(),
                            Some("expired" | "interrupted_unknown_charge")
                        ));
                if (start..end).contains(&created) {
                    let counts = jobs.entry(step).or_default().entry(kind).or_default();
                    counts.incoming += 1;
                    match state.as_str() {
                        "done" => counts.completed += 1,
                        "failed" => counts.failed += 1,
                        "cancelled" => counts.discarded += 1,
                        "queued" => {
                            *counts
                                .waiting
                                .entry(reason(code.as_deref()).into())
                                .or_default() += 1
                        }
                        "running" => counts.running += 1,
                        _ => {}
                    }
                    if missing && at.is_none() {
                        counts.unlocated_gaps += 1;
                    }
                }
                if missing {
                    if let Some(at) = at.filter(|&at| at < upper && until.unwrap_or(at) >= lower) {
                        push_gap(
                            step,
                            gap(
                                &id,
                                at.max(lower),
                                until.map(|t| t.min(upper)),
                                step,
                                if code.is_some() {
                                    reason(code.as_deref())
                                } else {
                                    "job_failed"
                                },
                                filled,
                            ),
                        );
                    }
                }
            }
        }
        let cleaned = if local {
            Some(self.db.scalar("SELECT COUNT(*) FROM tombstones WHERE entity='event' AND reason='retention' AND deleted_ms>=? AND deleted_ms<?",
                &[int(start), int(end)])?)
        } else {
            None
        };
        let steps: Vec<_> = (1..=12u8).map(|step| json!({
            "step":step,
            "sources":(step==1).then_some(&incoming),
            "jobs":((local && matches!(step, 1 | 4 | 6 | 7)) || (ctx.scope.derived && step==1))
                .then(|| jobs.remove(&step).unwrap_or_default()),
            "gaps":gaps.remove(&step).unwrap_or_default(),
            "gaps_truncated":truncated.contains(&step),
        })).collect();
        Ok(json!({"date":date,"steps":steps,"cleaned":cleaned}))
    }
}

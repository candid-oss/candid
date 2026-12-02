//! The first processing run: the user starts it once, it organizes the kept days in one go (screenshot excerpts,
//! blocks and their readings, items, people, memory) and then hands over to ordinary background work
//! (docs/specs/fresh-start.md#first-run).
//!
//! It adds no job kind and no loop of its own. Starting it turns the data layer on (the decision "a configured model
//! means the data layer is on" never reached older libraries), moves the existing automatic-processing horizons back
//! to the first kept day, and from then on admits the run's jobs the way 「现在处理」 does: the user asked for this
//! work, so it does not wait for mains power or a quiet moment, and a feature's daily call limit does not cut it
//! off half way. Jobs are still accounted (CPU, wall clock, model calls) like any other. Pausing hands the jobs back
//! to the usual rules and holds them; the run finishes when everything recorded before it started is organized.

use crate::db::{int, text, RowExt};
use crate::{Clock, Result, TimelineError, TimelineStore};
use rusqlite::Connection;
use serde_json::{json, Value};

pub const RUN_KEY: &str = "fresh_start.run/1";
/// The data-layer job kinds this run covers. Recordings and their workflows keep their own Run Now.
pub const RUN_KINDS: &[&str] = &["screen.excerpt", "context.read", "items.extract", "people.judge", "memory.organize"];
/// The data-layer features it turns on (catalog ids).
pub const FEATURES: &[&str] = &["screen-excerpt", "screen-episodes", "item-extract", "people-judge"];
/// Before the first job exists, the scans have not looked at the new data yet: do not call that "done".
const SETTLE_MS: i64 = 3 * 60_000;
const DEFAULT_LATENCY_MS: f64 = 8_000.0;
/// A screenshot read by a vision model, measured on a real-library copy (about 18 s on a cloud 8B model).
const DEFAULT_VISION_MS: f64 = 18_000.0;
const REMOTE_PARALLEL: f64 = 4.0;
const CHAT_APPS: &str = "'微信','WeChat','QQ','企业微信','WeCom','钉钉','DingTalk','飞书','Lark','Slack','Telegram','Discord','信息','Messages','WhatsApp'";

fn kinds_sql() -> String {
    format!("kind IN ('{}')", RUN_KINDS.join("','"))
}

/// When a job's input happened, in the same terms the queue orders by.
const INPUT_TIME: &str = "COALESCE(CASE j.kind
    WHEN 'screen.excerpt' THEN (SELECT COALESCE(start_ms,ingested_ms) FROM events WHERE event_id=j.input_ref)
    WHEN 'items.extract' THEN (SELECT last_ms FROM conversations WHERE conversation_id=j.input_ref)
    WHEN 'context.read' THEN (SELECT end_ms FROM blocks WHERE block_id=j.input_ref)
    WHEN 'memory.organize' THEN (SELECT end_ms FROM blocks WHERE block_id=substr(j.input_ref,1,instr(j.input_ref,'@')-1))
  END, j.created_ms)";

fn denied(code: &str) -> TimelineError {
    TimelineError::Denied(code.into())
}

/// Expected model calls and time for organizing everything from `from_ms` on, from raw records only, so the same
/// numbers can be shown before a fresh start (on the old library) and before the run (on the new one).
/// Calibrated on a real-library copy (docs/specs/fresh-start.md#first-run); it is an estimate, and the status
/// reports the actual counts as the run goes.
pub fn estimate_on(db: &Connection, schema: &str, from_ms: i64, _clock: &Clock) -> rusqlite::Result<Value> {
    let one = |q: String| db.query_row(&q, [], |r| r.get::<_, i64>(0));
    // Screenshot excerpts: after the novelty gate and the per-window rate cap about one screenshot in three is read
    // (1,741 of 5,360 on a real-library copy), and about one in four of the busiest window's. Frames of one window
    // are read in order, so the busiest window bounds the time.
    let shots = format!("FROM {schema}.events WHERE kind='screen.shot' AND sensitivity<>'protected' AND COALESCE(start_ms,ingested_ms)>={from_ms}
            AND COALESCE(app_bundle_id,'') NOT LIKE 'io.github.candid-oss.%'");
    let screen = one(format!("SELECT COUNT(*) {shots}"))? / 3;
    let serial = one(format!("SELECT COALESCE(MAX(n),0) FROM (SELECT COUNT(*) AS n {shots} GROUP BY app_name,title)"))? / 4;
    // Blocks are at most an hour; activity changes split them further.
    let hours = one(format!(
        "SELECT COUNT(DISTINCT start_ms/3600000) FROM {schema}.events WHERE start_ms>={from_ms}
          AND kind IN ('app.focus','window.focus','screen.text','mail.message','ai.prompt','ai.turn','speech.segment','calendar.event','project.file_change')"
    ))?;
    let blocks = hours * 2;
    let conversations = one(format!(
        "SELECT (SELECT COUNT(DISTINCT thread_id) FROM {schema}.events WHERE thread_id IS NOT NULL AND COALESCE(end_ms,start_ms,ingested_ms)>={from_ms})
              + (SELECT COUNT(*) FROM (SELECT DISTINCT app_name,title FROM {schema}.events WHERE kind='screen.shot'
                   AND start_ms>={from_ms} AND app_name IN ({CHAT_APPS})))"
    ))?;
    let people = conversations / 8 + 1;
    let memory = blocks;
    let calls = screen + blocks + conversations + people + memory;
    // Where each role's model runs decides how many calls go at once and how long each takes.
    let config: Value = db
        .query_row(&format!("SELECT value FROM {schema}.store_meta WHERE key='models.config/1'"), [], |r| r.get::<_, String>(0))
        .ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let role = |name: &str| {
        let model = config["roles"].as_array().into_iter().flatten().find(|a| a["role"] == name && a["model"].is_object()).map(|a| a["model"].clone());
        let provider = model.as_ref().and_then(|m| config["providers"].as_array().into_iter().flatten().find(|p| p["provider_id"] == m["provider_id"]).cloned());
        (model, provider)
    };
    let (vision_model, vision_provider) = role("vision");
    let (summary_model, provider) = role("summary");
    let remote_of = |p: &Option<Value>| p.as_ref().is_some_and(|p| !crate::feature_settings::is_loopback(p["base_url"].as_str().unwrap_or("")));
    let remote = remote_of(&provider);
    // Latency measured on this role's own model (at least ten successful calls), else a typical figure.
    let latency = |model: &Option<Value>, default: f64| -> f64 {
        model.as_ref().and_then(|m| db.query_row(
            &format!("SELECT CASE WHEN COUNT(*)>=10 THEN AVG(latency_ms) END FROM {schema}.ai_calls WHERE status='ok' AND latency_ms>0
                       AND provider_id=?1 AND model_id=?2 AND feature NOT LIKE '%synthetic%'"),
            [m["provider_id"].as_str().unwrap_or(""), m["model_id"].as_str().unwrap_or("")], |r| r.get::<_, Option<f64>>(0)).ok().flatten())
            .unwrap_or(default)
    };
    let vision_ms = latency(&vision_model, DEFAULT_VISION_MS);
    let summary_ms = latency(&summary_model, DEFAULT_LATENCY_MS);
    let all = minutes_ms(screen as f64 * vision_ms, remote_of(&vision_provider)) + minutes_ms((calls - screen) as f64 * summary_ms, remote);
    Ok(json!({
        "calls": calls,
        "minutes": all.max(minutes_ms(serial as f64 * vision_ms, false)),
        "remote": remote,
        "provider": provider.as_ref().and_then(|p| p["name"].as_str()),
        "stages": {"screen": screen, "blocks": blocks, "items": conversations + people, "memory": memory},
        "latency_ms": summary_ms.round() as i64,
        "vision_ms": vision_ms.round() as i64,
    }))
}

/// Minutes for `total_ms` of model time: remote providers take up to four calls at once, a model on this Mac one.
fn minutes_ms(total_ms: f64, remote: bool) -> i64 {
    let parallel = if remote { REMOTE_PARALLEL } else { 1.0 };
    ((total_ms.max(0.0) / parallel) / 60_000.0).ceil() as i64
}

/// Minutes for `calls` model calls: remote providers take up to four at once, a model on this Mac one at a time.
fn minutes(calls: i64, latency_ms: f64, remote: bool) -> i64 {
    let parallel = if remote { REMOTE_PARALLEL } else { 1.0 };
    ((calls.max(0) as f64 * latency_ms / parallel) / 60_000.0).ceil() as i64
}

impl TimelineStore {
    fn run_state(&self) -> Result<Value> {
        self.automation_get(RUN_KEY)
    }

    fn put_run(&self, v: &Value) -> Result<()> {
        // A `workflows.`-style key wakes the worker through the settings revision.
        self.wf_put(RUN_KEY, v)
    }

    /// The run is going (not paused, not finished).
    pub(crate) fn fresh_start_running(&self) -> Result<bool> {
        Ok(self.run_state()?["state"] == "running")
    }

    /// Screenshots taken before the first run started are history. Of those only chat clients get a vision
    /// reading: the stored OCR already feeds block cutting and block readings for every other window
    /// (docs/specs/fresh-start.md#first-run). `None` until a run was started on this library.
    pub(crate) fn fresh_start_history_cutoff(&self) -> Result<Option<i64>> {
        Ok(self.run_state()?["started_ms"].as_i64())
    }

    pub(crate) fn fresh_start_paused(&self) -> Result<bool> {
        Ok(self.run_state()?["state"] == "paused")
    }

    /// Whether a job of `kind` created now is part of the run (it is then admitted like Run Now).
    pub(crate) fn fresh_start_claims(&self, kind: &str) -> Result<bool> {
        Ok(RUN_KINDS.contains(&kind) && self.fresh_start_running()?)
    }

    /// Queue condition while the run is paused: its automatic jobs stay queued.
    pub(crate) fn fresh_start_queue_filter(&self) -> Result<Option<String>> {
        Ok(self.fresh_start_paused()?.then(|| format!("NOT (manual=0 AND {})", kinds_sql())))
    }

    /// Called by the worker before it reads the queue: marks the run's waiting jobs as user-requested, and notices
    /// when the run has finished.
    pub(crate) fn fresh_start_admit(&self) -> Result<()> {
        if !self.fresh_start_running()? {
            return Ok(());
        }
        self.db.execute(&format!("UPDATE jobs SET manual=1,error_code=NULL WHERE state='queued' AND manual=0 AND {}", kinds_sql()), &[])?;
        self.fresh_start_settle()?;
        Ok(())
    }

    /// `POST /local/fresh_start`: `status`, `start` (`days` when the library was not made by a fresh start),
    /// `pause`, `resume`.
    pub fn fresh_start_command(&self, v: &Value) -> Result<Value> {
        match v["action"].as_str().unwrap_or("status") {
            "status" => self.fresh_start_status(),
            "start" => self.fresh_start_start(v["days"].as_u64().map(|d| d as u32)),
            "plan" => super::plan(self.db.raw(), v["days"].as_u64().map_or(super::DEFAULT_DAYS, |d| d as u32), &self.clock),
            "pause" => self.fresh_start_pause(),
            "resume" => self.fresh_start_resume(),
            _ => Err(TimelineError::InvalidInput("未知的首次整理操作".into())),
        }
    }

    fn role_provider(&self, config: &Value, role: &str) -> Option<Value> {
        let a = config["roles"].as_array()?.iter().find(|a| a["role"] == role && a["model"].is_object())?;
        config["providers"].as_array()?.iter().find(|p| p["provider_id"] == a["model"]["provider_id"] && p["enabled"] == true).cloned()
    }

    /// The window the run covers: what a fresh start kept, or the last `days` days of an older library.
    fn run_window(&self, days: Option<u32>) -> Result<(i64, u32)> {
        if let Some(archive) = self.fresh_start_archive()? {
            if let (Some(from), Some(days)) = (archive["from_ms"].as_i64(), archive["days"].as_u64()) {
                return Ok((from, days as u32));
            }
        }
        let days = days.unwrap_or(super::DEFAULT_DAYS).clamp(1, super::MAX_DAYS);
        Ok((super::window_start(&self.clock, days), days))
    }

    pub fn fresh_start_start(&self, days: Option<u32>) -> Result<Value> {
        let state = self.run_state()?;
        if ["running", "paused"].contains(&state["state"].as_str().unwrap_or("")) {
            return self.fresh_start_status();
        }
        let config = self.model_config()?;
        let (vision, summary) = (self.role_provider(&config, "vision"), self.role_provider(&config, "summary"));
        let (Some(vision), Some(summary)) = (vision, summary) else {
            return Err(denied("waiting_model"));
        };
        let remote = |p: &Value| !crate::feature_settings::is_loopback(p["base_url"].as_str().unwrap_or(""));
        let any_remote = remote(&vision) || remote(&summary);
        let (from, days) = self.run_window(days)?;
        let now = self.clock.now_ms();
        let estimate = estimate_on(self.db.raw(), "main", from, &self.clock)?;
        // Each step below is atomic on its own (they use their own transactions); the run is recorded last, so a
        // failure half way leaves no run and starting again repeats the idempotent steps.
        {
            // The user started organizing: the switch, the four data-layer features, and the configured cloud
            // service (decision 2026-12-01: a configured model means the data layer is on and may use it).
            self.set_organization_enabled(true)?;
            let catalog: Value = serde_json::from_str(crate::workflows::CATALOG)?;
            let mut settings = self.feature_settings()?;
            for id in FEATURES {
                let role = catalog["features"].as_array().into_iter().flatten().find(|f| f["id"] == *id)
                    .and_then(|f| f["role"].as_str()).unwrap_or("summary");
                let provider = self.role_provider(&config, role).unwrap_or_else(|| summary.clone());
                let item = &mut settings["items"][*id];
                item["enabled"] = json!(true);
                if remote(&provider) {
                    item["allow_remote"] = json!(true);
                }
            }
            self.save_feature_settings(&settings)?;
            if remote(&summary) {
                let mut automation = self.automation_config()?;
                for source in self.sources()?.iter().filter(|s| s.status != "revoked") {
                    if !automation.remote_sources.contains(&source.source_id) {
                        automation.remote_sources.push(source.source_id.clone());
                    }
                }
                self.automation_save_config(&serde_json::to_value(&automation)?)?;
            }
            // Automatic processing normally starts where the user opted in; the run starts at the first kept day.
            for key in ["screen.automatic-since/1", "excerpt.automatic-since/1"] {
                let current = self.automation_get(key)?.as_i64().unwrap_or(now);
                self.automation_put(key, &json!(current.min(from)))?;
            }
            let first_shot = self.db.scalar("SELECT COALESCE(MIN(ingest_seq),0) FROM events WHERE kind='screen.shot' AND COALESCE(start_ms,ingested_ms)>=?", &[int(from)])?;
            if first_shot > 0 {
                let cursor = self.automation_get("excerpt.cursor/1")?.as_i64().unwrap_or(0);
                self.automation_put("excerpt.cursor/1", &json!(cursor.min(first_shot - 1)))?;
            }
            let floor = self.db.scalar("SELECT COALESCE(MAX(seq),0) FROM messages WHERE sent_ms<?", &[int(from)])?;
            let current_floor = self.automation_get("items.floor/1")?.as_i64().unwrap_or(floor);
            self.automation_put("items.floor/1", &json!(current_floor.min(floor)))?;
            self.put_run(&json!({
                "state": "running", "from_ms": from, "days": days, "started_ms": now, "remote": any_remote,
                "provider": summary["name"], "estimate": estimate,
            }))?;
        }
        self.fresh_start_admit()?;
        self.fresh_start_status()
    }

    fn fresh_start_pause(&self) -> Result<Value> {
        let mut state = self.run_state()?;
        if state["state"] == "running" {
            self.db.transaction(|| {
                state["state"] = json!("paused");
                state["paused_ms"] = json!(self.clock.now_ms());
                self.put_run(&state)?;
                self.db.execute(&format!("UPDATE jobs SET manual=0 WHERE state='queued' AND manual=1 AND {}", kinds_sql()), &[])
            })?;
        }
        self.fresh_start_status()
    }

    fn fresh_start_resume(&self) -> Result<Value> {
        let mut state = self.run_state()?;
        if state["state"] == "paused" {
            let paused = state["paused_ms"].as_i64().unwrap_or(self.clock.now_ms());
            state["state"] = json!("running");
            state["paused_total_ms"] = json!(state["paused_total_ms"].as_i64().unwrap_or(0) + self.clock.now_ms() - paused);
            state.as_object_mut().map(|o| o.remove("paused_ms"));
            self.put_run(&state)?;
            self.fresh_start_admit()?;
        }
        self.fresh_start_status()
    }

    /// Pending work for inputs recorded before `cutoff`, per local day of the window: queued jobs, blocks not
    /// read yet, readings not yet given to memory, and screenshots the excerpt scan has not looked at.
    fn pending_times(&self, from: i64, cutoff: i64) -> Result<Vec<i64>> {
        let features = self.feature_settings()?;
        let on = |id: &str| features["items"][id]["enabled"] == true;
        let mut times = self.db.query(
            &format!("SELECT {INPUT_TIME} FROM jobs j WHERE state IN ('queued','running') AND j.{}", kinds_sql()),
            &[], |r| r.int(0))?;
        times.retain(|t| *t < cutoff);
        let block = "FROM blocks b JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev
            WHERE r.invalidated=0 AND b.end_ms>? AND b.end_ms<=?";
        if on("screen-episodes") {
            times.extend(self.db.query(&format!(
                "SELECT b.start_ms {block} AND r.reading_json IS NULL AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.kind='context.read'
                   AND j.input_ref=b.block_id AND j.state IN ('done','failed','cancelled'))"), &[int(from), int(cutoff)], |r| r.int(0))?);
            times.extend(self.db.query(&format!(
                "SELECT b.start_ms {block} AND r.reading_json IS NOT NULL AND NOT EXISTS(SELECT 1 FROM jobs j WHERE j.kind='memory.organize'
                   AND j.input_ref=b.block_id||'@'||r.rev AND j.state IN ('done','failed','cancelled'))"), &[int(from), int(cutoff)], |r| r.int(0))?);
            times.extend(self.db.query("SELECT first_ms FROM block_dirty WHERE first_ms<? AND last_ms>?", &[int(cutoff), int(from)], |r| r.int(0))?);
        }
        if on("screen-excerpt") {
            let cursor = self.automation_get("excerpt.cursor/1")?.as_i64().unwrap_or(0);
            times.extend(self.db.query(
                "SELECT MIN(COALESCE(start_ms,ingested_ms)) FROM events WHERE kind='screen.shot' AND ingest_seq>?
                   AND COALESCE(start_ms,ingested_ms)>=? AND COALESCE(start_ms,ingested_ms)<?",
                &[int(cursor), int(from), int(cutoff)], |r| r.opt_int(0))?.into_iter().flatten());
        }
        Ok(times)
    }

    /// Marks the run finished once nothing recorded before it started is waiting, and hands later jobs back to
    /// the usual rules.
    fn fresh_start_settle(&self) -> Result<bool> {
        let mut state = self.run_state()?;
        if state["state"] != "running" {
            return Ok(false);
        }
        let (from, started) = (state["from_ms"].as_i64().unwrap_or(0), state["started_ms"].as_i64().unwrap_or(0));
        let now = self.clock.now_ms();
        if now - started < SETTLE_MS || !self.pending_times(from, started)?.is_empty() {
            return Ok(false);
        }
        self.db.transaction(|| {
            state["state"] = json!("done");
            state["finished_ms"] = json!(now);
            state["spent"] = self.run_spent(started, now)?;
            self.put_run(&state)?;
            self.db.execute(&format!("UPDATE jobs SET manual=0 WHERE state='queued' AND manual=1 AND {}", kinds_sql()), &[])
        })?;
        Ok(true)
    }

    /// Minutes left: only once the run has done enough to measure, pending work at the measured pace; else 0.
    fn run_remaining(&self, pending: &[i64], started: i64, elapsed: i64) -> Result<i64> {
        let done = self.db.scalar(&format!(
            "SELECT COUNT(*) FROM jobs WHERE state IN ('done','failed') AND updated_ms>=? AND {}", kinds_sql()), &[int(started)])?;
        if done >= 20 && elapsed >= 5 * 60_000 {
            let per_minute = done as f64 / (elapsed as f64 / 60_000.0);
            return Ok((pending.len() as f64 / per_minute).ceil() as i64);
        }
        // Nothing measured yet: no number is better than a made-up one.
        Ok(0)
    }

    fn run_spent(&self, started: i64, until: i64) -> Result<Value> {
        let calls = self.db.scalar("SELECT COUNT(*) FROM ai_calls WHERE started_ms>=? AND started_ms<=?", &[int(started), int(until)])?;
        let cpu = self.db.scalar(&format!(
            "SELECT COALESCE(SUM(cpu_ms),0) FROM jobs WHERE updated_ms>=? AND ({} OR kind='context.cut')", kinds_sql()), &[int(started)])?;
        let cost = self.db.first("SELECT SUM(cost) FROM ai_calls WHERE started_ms>=? AND started_ms<=?", &[int(started), int(until)], |r| r.opt_int(0).map(|_| r.double(0)))?.flatten();
        Ok(json!({"calls": calls, "cpu_ms": cpu, "cost": cost}))
    }

    /// What the App shows while the run goes and on About me: state, days read, the four stages, the estimate and
    /// what was actually spent, and why it waits if it does.
    pub fn fresh_start_status(&self) -> Result<Value> {
        self.fresh_start_settle()?;
        let state = self.run_state()?;
        let archive = self.fresh_start_archive()?;
        let config = self.model_config()?;
        let model_ready = self.role_provider(&config, "vision").is_some() && self.role_provider(&config, "summary").is_some();
        let now = self.clock.now_ms();
        let phase = state["state"].as_str().unwrap_or("not_started").to_string();
        let (from, days) = match (state["from_ms"].as_i64(), state["days"].as_u64()) {
            (Some(f), Some(d)) => (f, d as u32),
            _ => self.run_window(None)?,
        };
        let started = state["started_ms"].as_i64().unwrap_or(now);
        let cutoff = if phase == "not_started" { now } else { started };
        // Day boundaries of the window, local time.
        let mut bounds = vec![from];
        let mut day = self.clock.zone.local(from).date();
        for _ in 0..days {
            day = day.succ_opt().unwrap_or(day);
            bounds.push(self.clock.zone.day_start(day));
        }
        let pending = if phase == "not_started" { vec![] } else { self.pending_times(from, cutoff)? };
        let busy: Vec<bool> = bounds.windows(2).map(|w| pending.iter().any(|t| *t >= w[0] && *t < w[1])).collect();
        let days_read = if phase == "done" { days as usize } else if phase == "not_started" { 0 } else { busy.iter().rev().take_while(|b| !**b).count() };
        let current_day = busy.iter().position(|b| *b).map(|i| i + 1);
        let stage = |kind: &str| -> Result<Value> {
            let (done, total) = self.db.first(&format!(
                "SELECT COALESCE(SUM(state IN ('done','failed','cancelled')),0),COUNT(*) FROM jobs j WHERE j.kind=? AND {INPUT_TIME}>=? AND {INPUT_TIME}<?"),
                &[text(kind), int(from), int(cutoff)], |r| (r.int(0), r.int(1)))?.unwrap_or((0, 0));
            Ok(json!({"done": done, "total": total}))
        };
        let blocks = self.db.first(
            "SELECT COALESCE(SUM(r.reading_json IS NOT NULL),0),COUNT(*) FROM blocks b JOIN block_revisions r ON r.block_id=b.block_id AND r.rev=b.current_rev
             WHERE r.invalidated=0 AND b.end_ms>? AND b.end_ms<=?", &[int(from), int(cutoff)], |r| (r.int(0), r.int(1)))?.unwrap_or((0, 0));
        let items = stage("items.extract")?;
        let people = stage("people.judge")?;
        let stages = json!([
            {"id": "screen", "done": stage("screen.excerpt")?["done"], "total": stage("screen.excerpt")?["total"]},
            {"id": "blocks", "done": blocks.0, "total": blocks.1},
            {"id": "items", "done": items["done"].as_i64().unwrap_or(0) + people["done"].as_i64().unwrap_or(0),
             "total": items["total"].as_i64().unwrap_or(0) + people["total"].as_i64().unwrap_or(0)},
            {"id": "memory", "done": stage("memory.organize")?["done"], "total": blocks.0.max(stage("memory.organize")?["total"].as_i64().unwrap_or(0))},
        ]);
        let estimate = if state["estimate"].is_object() { state["estimate"].clone() } else { estimate_on(self.db.raw(), "main", from, &self.clock)? };
        let summary = self.role_provider(&config, "summary");
        let remote = state["remote"].as_bool().unwrap_or_else(|| summary.as_ref().is_some_and(|p| !crate::feature_settings::is_loopback(p["base_url"].as_str().unwrap_or(""))));
        let latency = estimate["latency_ms"].as_f64().unwrap_or(DEFAULT_LATENCY_MS);
        let calls = estimate["calls"].as_i64().unwrap_or(0);
        let planned = estimate["minutes"].as_f64().unwrap_or_else(|| minutes(calls, latency, remote) as f64);
        let spent = if phase == "not_started" { json!({"calls": 0, "cpu_ms": 0, "cost": null}) }
            else if phase == "done" { state["spent"].clone() } else { self.run_spent(started, now)? };
        let elapsed = match phase.as_str() {
            "not_started" => 0,
            "done" => state["finished_ms"].as_i64().unwrap_or(now) - started,
            "paused" => state["paused_ms"].as_i64().unwrap_or(now) - started,
            _ => now - started,
        } - state["paused_total_ms"].as_i64().unwrap_or(0);
        let waiting = if phase == "running" {
            self.db.first(&format!(
                "SELECT error_code FROM jobs WHERE state='queued' AND error_code LIKE 'waiting%' AND {} GROUP BY error_code ORDER BY COUNT(*) DESC LIMIT 1", kinds_sql()),
                &[], |r| r.text(0))?
        } else { None };
        Ok(json!({
            "state": phase,
            "fresh_start": archive.as_ref().map(|a| json!({"days": a["days"], "from_ms": a["from_ms"], "archived_ms": a["archived_ms"], "kept": a["kept"]["events"]})),
            "days": days,
            "from_ms": from,
            "days_read": days_read,
            "current_day": current_day,
            "stages": stages,
            "model_ready": model_ready,
            "organization": self.organization_enabled()?,
            "data_layer": FEATURES.iter().all(|id| self.feature_settings().map(|s| s["items"][*id]["enabled"] == true).unwrap_or(false)),
            "remote": remote,
            "provider": state["provider"].clone().as_str().map(str::to_string).or_else(|| summary.and_then(|p| p["name"].as_str().map(str::to_string))),
            "estimate": {"calls": calls, "minutes": planned as i64, "stages": estimate["stages"], "provider": estimate["provider"]},
            "spent": {"calls": spent["calls"], "cpu_ms": spent["cpu_ms"], "cost": spent["cost"], "elapsed_ms": elapsed.max(0)},
            "remaining_minutes": if phase == "done" { 0 } else { self.run_remaining(&pending, started, elapsed)? },
            "waiting": waiting,
            "started_ms": state["started_ms"],
            "finished_ms": state["finished_ms"],
        }))
    }
}

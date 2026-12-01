//! Ended screen episodes and per-episode summaries in the existing derived layer.
use crate::screen_cleanup::{clean_objects, ScreenEpisode, ScreenFrame};
use crate::{
    db::{int, text, RowExt},
    sha256_hex, uuid_v4, Result, TimelineError, TimelineStore,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
fn bad(s: &str) -> TimelineError {
    TimelineError::InvalidInput(s.into())
}
impl TimelineStore {
    fn screen_allowed_sources(&self) -> Result<Vec<String>> {
        let config = self.feature_settings()?;
        let p = &config["items"]["screen-episodes"];
        if p["enabled"] != true {
            return Ok(vec![]);
        }
        let allowed = p["sources"].as_array().cloned().unwrap_or_default();
        Ok(self
            .sources()?
            .into_iter()
            .filter(|s| {
                s.policy.agent_visible
                    && s.policy.store_text
                    && s.status != "revoked"
                    && s.kind == "mac.desktop"
                    && allowed.iter().any(|id| *id == "*" || *id == s.source_id)
            })
            .map(|s| s.source_id)
            .collect())
    }
    pub fn screen_scan(&self) -> Result<Value> {
        let config = self.feature_settings()?;
        let policy = &config["items"]["screen-episodes"];
        if policy["enabled"] != true { return Ok(json!({"changed":false,"disabled":true})); }
        // Opting in starts automatic work from this point; historical records are available for explicit runs.
        let automatic_since = self.automation_get("screen.automatic-since/1")?.as_i64().unwrap_or(self.clock.now_ms());
        if self.automation_get("screen.automatic-since/1")?.is_null() {
            self.automation_put("screen.automatic-since/1", &json!(automatic_since))?;
        }
        let sources = self.screen_allowed_sources()?;
        let scope: Vec<_> = self
            .sources()?
            .into_iter()
            .map(|s| json!([s.source_id, s.status, s.policy]))
            .collect();
        // Summaries read the AI-readable layer, which changes without new events (screenshot excerpts, re-projection),
        // so its revision is part of what the throttle compares.
        let curated = self.db.query(
            "SELECT (SELECT COALESCE(MAX(seq),0) FROM messages),(SELECT COUNT(*) FROM messages),(SELECT COALESCE(MAX(seq),0) FROM excerpts),(SELECT COUNT(*) FROM excerpts)",
            &[],
            |r| [r.int(0), r.int(1), r.int(2), r.int(3)],
        )?;
        let configuration = sha256_hex(&serde_json::to_vec(&json!([
            scope,
            policy,
            self.model_config()?,
            curated
        ]))?);
        let previous = self.automation_get("screen.scan/1")?;
        if previous["configuration"] == configuration
            && previous["at_ms"]
                .as_i64()
                .is_some_and(|at| self.clock.now_ms() - at < 60000)
        {
            return Ok(json!({"changed":false,"next_due_ms":previous["at_ms"].as_i64().map(|at| at + 60000)}));
        }
        let stamp = sha256_hex(&serde_json::to_vec(&json!([
            self.current_seq()?,
            self.clock.now_ms() / 60000,
            &configuration
        ]))?);
        let rows=self.db.query("SELECT e.event_id,e.source_id,e.event_id,COALESCE(shot.start_ms,e.start_ms),COALESCE(shot.end_ms,shot.start_ms,e.end_ms,e.start_ms),COALESCE(NULLIF(p.app_name,''),NULLIF(e.app_name,''),p.app_bundle_id,e.app_bundle_id,''),COALESCE(NULLIF(p.title,''),NULLIF(shot.title,''),e.title,''),e.kind,e.payload_json,COALESCE(NULLIF(json_extract(e.payload_json,'$.record_evidence.object.key'),''),NULLIF(e.url,''),NULLIF(json_extract(p.payload_json,'$.record_evidence.object.key'),''),NULLIF(shot.url,'')) FROM events e LEFT JOIN events shot ON e.parent_event_id=shot.event_id AND shot.kind='screen.shot' LEFT JOIN events p ON COALESCE(shot.parent_event_id,e.parent_event_id)=p.event_id
            WHERE (e.kind IN ('screen.text','image.text') OR (e.kind='screen.shot'
              AND (EXISTS (SELECT 1 FROM message_sources ms WHERE ms.event_id=e.event_id) OR EXISTS (SELECT 1 FROM excerpt_sources xs WHERE xs.event_id=e.event_id))
              AND NOT EXISTS (SELECT 1 FROM events o JOIN event_text t ON t.event_id=o.event_id
                WHERE o.parent_event_id=e.event_id AND o.kind='image.text' AND o.sensitivity<>'protected' AND t.field='ocr'))) AND e.start_ms>=? AND e.sensitivity<>'protected' AND COALESCE(shot.sensitivity,'')<>'protected' AND COALESCE(p.sensitivity,'')<>'protected' ORDER BY e.start_ms DESC,e.event_id DESC LIMIT 20000",&[int(self.clock.now_ms()-7*86400000)],|r|(r.text(0),r.text(1),r.text(2),r.int(3),r.int(4),r.text(5),r.text(6),r.text(7),r.text(8),r.opt_text(9)))?;
        let mut bounded = rows.len() == 20000;
        let mut frames = Vec::new();
        let mut objects = HashMap::new();
        let mut text_bytes = 0;
        let all = self.sources()?;
        for (id, source, _revision, start, end, app, window, kind, payload, object) in rows {
            if !sources.contains(&source) {
                continue;
            }
            let payload: Value = serde_json::from_str(&payload)?;
            if kind == "image.text" && payload["method"] != "ocr" {
                continue;
            }
            let Some(sp) = all.iter().find(|s| s.source_id == source) else {
                continue;
            };
            if sp.policy.exclude.apps.contains(&app) || !sp.policy.exclude.threads.is_empty() {
                continue;
            }
            let (field, body) = self.screen_frame_body(&id)?;
            if (body.trim().is_empty() && kind != "screen.shot")
                || sp
                    .policy
                    .exclude
                    .patterns
                    .iter()
                    .any(|p| !p.is_empty() && (body.contains(p) || window.contains(p)))
            {
                continue;
            }
            text_bytes += body.len();
            if text_bytes > 16 * 1024 * 1024 {
                bounded = true;
                break;
            }
            let revision = self.fingerprint_stored(&id)?;
            let window = if window.is_empty() {
                format!("无标题:{id}")
            } else {
                window
            };
            if let Some(object) = object.filter(|o| o.starts_with("https://") || o.starts_with("http://") || o.starts_with("file://")) {
                objects.insert(id.clone(), object);
            }
            frames.push(ScreenFrame {
                event_id: id,
                source_id: source,
                revision,
                start_ms: start,
                end_ms: end.max(start),
                app,
                window,
                text: body,
                field,
            });
        }
        let important:HashSet<String>=self.db.query("SELECT target_id FROM corrections WHERE target_type='event_label' AND action='relabel' AND json_extract(value_json,'$.screen_important')=1",&[],|r|r.text(0))?.into_iter().collect();
        let episodes = clean_objects(frames, &important, &objects);
        let ended_frame_owners: HashMap<_, _> = episodes.iter()
            .filter(|ep| ep.end_ms <= self.clock.now_ms() - 600000)
            .flat_map(|ep| ep.frames.iter().map(|f| (f.event_id.as_str(), ep.id.as_str())))
            .collect();
        let mut changed = 0;
        let mut raw = 0;
        let mut input = 0;
        let mut ended = 0;
        self.db.transaction(||{
            // Revocation/deletion invalidates old draft episodes; raw evidence stays with its original owner.
            let stale=self.db.query("SELECT DISTINCT p.episode_id FROM episodes p JOIN episode_evidence e USING(episode_id,rev) LEFT JOIN events v USING(event_id) WHERE p.producer LIKE 'screen-%' AND p.status='draft'",&[],|r|r.text(0))?;
            for id in stale {
                let data = self.automation_get(&format!("screen.input/1:{id}"))?;
                let mut owners = data["episode"]["frames"].as_array().into_iter().flatten()
                    .map(|f| f["event_id"].as_str().and_then(|event| ended_frame_owners.get(event)));
                let replaced = owners.next().flatten().is_some_and(|owner| *owner != id && owners.all(|other| other == Some(owner)));
                if replaced || self.screen_validate(&data).is_err() {
                    self.db.execute("UPDATE episodes SET status='superseded' WHERE episode_id=? AND status='draft'", &[text(id)])?;
                }
            }
            for ep in &episodes {
                raw+=ep.raw_chars;input+=ep.input_chars;
                if ep.end_ms>self.clock.now_ms()-600000 {continue;}
                ended+=1;
                let value=serde_json::to_value(ep)?;
                let policies:Vec<_>=all.iter().filter(|s|ep.frames.iter().any(|f|f.source_id==s.source_id)).map(|s|json!([s.source_id,s.policy])).collect();
                let digest=sha256_hex(&serde_json::to_vec(&json!([&value,&policies,"screen-cleanup/1"]))?);
                let old=self.automation_get(&format!("screen.input/1:{}",ep.id))?;
                if old["digest"]==digest {continue;}
                let revision=self.db.scalar("SELECT COALESCE(MAX(rev),0) FROM episodes WHERE episode_id=?",&[text(&ep.id)])?+1;
                let existing=self.db.first("SELECT title,summary,status,producer,model_ref,prompt_version FROM episodes WHERE episode_id=? ORDER BY rev DESC LIMIT 1",&[text(&ep.id)],|r|(r.opt_text(0),r.opt_text(1),r.text(2),r.text(3),r.opt_text(4),r.opt_text(5)))?;
                let keep=existing.as_ref().is_some_and(|r|["confirmed","edited","rejected"].contains(&r.2.as_str()));
                // A model draft survives a rebuild (the frames can change without the curated input changing); the
                // job rewrites it when the input did. Otherwise the rule text from the statistics stands.
                let model_draft=existing.as_ref().is_some_and(|r|r.3=="screen-summary/1");
                let (title,summary,status,producer,model_ref,prompt)=if keep||model_draft {let e=existing.unwrap();(e.0,e.1,if keep{e.2}else{"draft".into()},if keep{"screen-cleanup/1".into()}else{e.3},e.4,e.5)}else{
                    let (t,s)=self.activity_rule_text(ep,&self.activity_input(ep)?);
                    (Some(t),Some(s),"draft".into(),"screen-cleanup/1".to_string(),None,Some(crate::activity::PROMPT_VERSION.to_string()))};
                self.db.execute("UPDATE episodes SET status='superseded' WHERE episode_id=? AND status='draft'",&[text(&ep.id)])?;
                self.db.execute("INSERT INTO episodes VALUES(?,?,?,?,?,?,'activity',?,?,?,?,NULL,?)",&[text(&ep.id),int(revision),int(ep.start_ms),int(ep.end_ms),crate::db::opt_text(title),crate::db::opt_text(summary),text(status),text(producer),crate::db::opt_text(model_ref),crate::db::opt_text(prompt),int(self.clock.now_ms())])?;
                for f in &ep.frames {self.db.execute("INSERT INTO episode_evidence VALUES(?,?,?,'primary',?)",&[text(&ep.id),int(revision),text(&f.event_id),text(screen_selector(f,&ep.lines).to_string())])?;}
                let data=json!({"format":"screen-cleanup/1","episode":value,"policies":policies,"digest":digest,"revision":revision});
                // Schema 9: the text is in the paragraph table already; the input keeps only references.
                self.automation_put(&format!("screen.input/1:{}",ep.id),&slim_screen_input(data))?;changed+=1;
            }
            let report=json!({"format":"screen-scan/1","stamp":stamp,"configuration":configuration,"changed":changed>0,"raw_chars":raw,"input_chars":input,"episodes":episodes.len(),"ended":ended,"bounded":bounded,"at_ms":self.clock.now_ms()});
            self.automation_put("screen.scan/1",&report)
        })?;
        // A block counts as ended ten minutes after its last frame: the worker sleeps until the next one does.
        let next_due = episodes.iter().filter(|ep| ep.end_ms > self.clock.now_ms() - 600000).map(|ep| ep.end_ms + 600000).min();
        // Queue outside the transaction: job_command owns its atomic insert.
        if policy["enabled"] == true {
            for ep in &episodes {
                if ep.end_ms >= automatic_since && ep.end_ms <= self.clock.now_ms() - 600000 {
                    // Only blocks with curated content reach the model, and only when its input is new.
                    let Ok(input) = self.activity_input(ep) else { continue };
                    if !input.has_curated { continue; }
                    if self.activity_cache_key(&input).is_ok_and(|k| self.automation_get(&format!("screen.cache/1:{}", ep.id)).is_ok_and(|v| v["key"] == json!(k))) { continue; }
                    let _ = self.screen_enqueue(&ep.id, None);
                }
            }
        }
        let mut report = self.automation_get("screen.scan/1")?;
        report["next_due_ms"] = json!(next_due);
        Ok(report)
    }
    /// The frame text of one `screen.text` / `image.text` event, rebuilt from its paragraphs in character order.
    pub(crate) fn screen_frame_body(&self, id: &str) -> Result<(String, String)> {
        let chunks=self.db.query("SELECT t.field,t.char_start,c.text FROM event_text t JOIN text_chunks c USING(chunk_id) WHERE t.event_id=? AND t.field IN ('body','selection','ocr') ORDER BY CASE t.field WHEN 'body' THEN 0 WHEN 'ocr' THEN 1 ELSE 2 END,t.ord",&[text(id)],|r|(r.text(0),r.opt_int(1).unwrap_or(0),r.text(2)))?;
        let field = chunks
            .first()
            .map(|v| v.0.clone())
            .unwrap_or_else(|| "body".into());
        let mut chars = Vec::new();
        for (_, start, chunk) in chunks.iter().filter(|r| r.0 == field) {
            let start = (*start).max(0) as usize;
            if start > 128000 {
                continue;
            }
            for (offset, ch) in chunk.chars().take(128000 - start).enumerate() {
                let pos = start + offset;
                if chars.len() <= pos {
                    chars.resize(pos + 1, '�');
                }
                chars[pos] = ch;
            }
        }
        let body: String = chars.into_iter().collect();
        Ok((field, body))
    }
    /// The stored input with frame and line text filled back in from the paragraph table.
    fn screen_episode(&self, data: &Value) -> Result<ScreenEpisode> {
        let mut episode = data["episode"].clone();
        // Schema 10: lines name their frame by index (`f`) instead of repeating the event id.
        let ids: Vec<Value> = episode["frames"].as_array().into_iter().flatten().map(|f| f["event_id"].clone()).collect();
        for l in episode["lines"].as_array_mut().into_iter().flatten() {
            if let Some(i) = l.get("f").and_then(Value::as_u64) {
                l["event_id"] = ids.get(i as usize).cloned().unwrap_or(Value::Null);
                if let Some(o) = l.as_object_mut() { o.remove("f"); }
            }
        }
        let mut ep: ScreenEpisode = serde_json::from_value(episode)?;
        let mut bodies: std::collections::HashMap<String, Vec<char>> = std::collections::HashMap::new();
        for f in ep.frames.iter_mut().filter(|f| f.text.is_empty()) {
            let (_, body) = self.screen_frame_body(&f.event_id)?;
            f.text = body.clone();
            bodies.insert(f.event_id.clone(), body.chars().collect());
        }
        for l in ep.lines.iter_mut().filter(|l| l.text.is_empty()) {
            let chars = match bodies.get(&l.event_id) {
                Some(c) => c.clone(),
                None => { let c: Vec<char> = self.screen_frame_body(&l.event_id)?.1.chars().collect(); bodies.insert(l.event_id.clone(), c.clone()); c }
            };
            l.text = chars.get(l.start.min(chars.len())..l.end.min(chars.len())).map(|c| c.iter().collect()).unwrap_or_default();
        }
        Ok(ep)
    }
    /// The stored episode without frame or line text: ids, times, app and window are all the activity input needs.
    pub(crate) fn screen_episode_light(&self, data: &Value) -> Result<ScreenEpisode> {
        let mut episode = data["episode"].clone();
        episode["lines"] = json!([]);
        Ok(serde_json::from_value(episode)?)
    }
    pub(crate) fn screen_validate(&self, data: &Value) -> Result<()> {
        if data["format"] != "screen-cleanup/1" {
            return Err(bad("屏幕片段版本无效"));
        }
        let allowed = self.screen_allowed_sources()?;
        let all = self.sources()?;
        for p in data["policies"].as_array().into_iter().flatten() {
            if !all.iter().any(|s| {
                json!(s.source_id) == p[0]
                    && serde_json::to_value(&s.policy).ok().as_ref() == Some(&p[1])
            }) {
                return Err(TimelineError::Denied("source_policy_changed".into()));
            }
        }
        for f in data["episode"]["frames"].as_array().into_iter().flatten() {
            if !allowed.iter().any(|s| json!(s) == f["source_id"]) {
                return Err(TimelineError::Denied("source_unavailable".into()));
            }
            let current = self.db.first(
                "SELECT event_id FROM events WHERE event_id=? AND sensitivity<>'protected'",
                &[text(f["event_id"].as_str().unwrap_or(""))],
                |r| r.text(0),
            )?;
            if current
                .map(|id| self.fingerprint_stored(&id))
                .transpose()?
                .as_deref()
                != f["revision"].as_str()
            {
                return Err(TimelineError::Denied("source_changed".into()));
            }
        }
        Ok(())
    }
    fn screen_enqueue(&self, id: &str, restart_for: Option<&[&str]>) -> Result<Value> {
        let data = self.automation_get(&format!("screen.input/1:{id}"))?;
        self.screen_validate(&data)?;
        let config = self.model_config()?;
        let input = self.activity_input(&self.screen_episode_light(&data)?)?;
        let version = sha256_hex(&serde_json::to_vec(&json!([
            data["digest"],
            config,
            self.feature_settings()?["items"]["screen-episodes"],
            self.activity_cache_key(&input)?
        ]))?);
        self.enqueue_organization_job("screen.summarize", id, &version, Some("screen-episodes".into()), restart_for)
    }
    pub fn screen_prepare(&self, job: &Value) -> Result<Value> {
        let id = job["input_ref"].as_str().ok_or_else(|| bad("缺少片段"))?;
        let data = self.automation_get(&format!("screen.input/1:{id}"))?;
        self.screen_validate(&data)?;
        let current = self.screen_enqueue(id, None)?;
        if current["id"] != job["id"] {
            return Err(bad("source_or_configuration_changed"));
        }
        let latest = self.db.first(
            "SELECT status FROM episodes WHERE episode_id=? ORDER BY rev DESC LIMIT 1",
            &[text(id)],
            |r| r.text(0),
        )?;
        if latest.is_some_and(|s| ["edited", "confirmed", "rejected", "superseded"].contains(&s.as_str())) {
            return Err(bad("user_edited"));
        }
        let c = self.model_config()?;
        let blocked = self.automation_get("screen.request-block/1")?;
        if blocked["config_revision"] == sha256_hex(&serde_json::to_vec(&c)?)
            && blocked["feature_revision"] == self.feature_settings()?["items"]["screen-episodes"] {
            return Err(bad("waiting_model_request_rejected"));
        }
        let a = ["episode", "summary", "title"]
            .iter()
            .find_map(|role| {
                c["roles"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|a| a["role"] == *role && a["model"].is_object())
            })
            .ok_or_else(|| bad("waiting_model"))?;
        let provider = c["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["provider_id"] == a["model"]["provider_id"] && p["enabled"] == true)
            .ok_or_else(|| bad("waiting_model"))?;
        let ep = self.screen_episode(&data)?;
        for source in ep
            .frames
            .iter()
            .map(|f| &f.source_id)
            .collect::<HashSet<_>>()
        {
            self.feature_check("screen-episodes", &json!({"source":source}), Some(provider))?;
        }
        if !crate::feature_settings::is_loopback(provider["base_url"].as_str().unwrap_or("")) {
            let approvals = self.automation_config()?;
            if ep
                .frames
                .iter()
                .any(|f| !approvals.remote_sources.contains(&f.source_id))
            {
                return Err(TimelineError::Denied("waiting_authorization".into()));
            }
        }
        // Cite structured records when present and bounded visible OCR when they are absent.
        let input = self.activity_input(&ep)?;
        if !input.has_curated {
            return Err(bad("no_curated_content"));
        }
        let cache_key = self.activity_cache_key(&input)?;
        if self.automation_get(&format!("screen.cache/1:{id}"))?["key"] == json!(cache_key) {
            return Err(bad("cache_hit"));
        }
        self.workflow_budget(&c, a, input.content.len())?;
        let ownership_evidence = input.evidence.iter().cloned()
            .chain(ep.frames.iter().map(|f|f.event_id.clone()))
            .collect::<std::collections::BTreeSet<_>>();
        self.context_legacy_preflight(&ownership_evidence)?;
        let prompt = self.activity_prompt();
        Ok(
            json!({"job":job,"speech":false,"step":"screen-episodes","provider":provider,"assignment":a,"content":input.content,"prompt":prompt,"json_mode":true,"response_schema":{"type":"object","properties":{"title":{"type":"string"},"summary":{"type":"string"},"citations":{"type":"array","items":{"type":"string"}}},"required":["title","summary","citations"],"additionalProperties":false},"refs":input.refs,"evidence":input.evidence,"ownership_evidence":ownership_evidence,"cache_key":cache_key,"source_revision":data["digest"],"config_revision":sha256_hex(&serde_json::to_vec(&c)?),"feature_revision":self.feature_settings()?["items"]["screen-episodes"]}),
        )
    }
    /// A deterministic provider rejection blocks this configuration instead of charging every queued episode.
    pub fn screen_request_rejected(&self, request: &Value, code: &str) -> Result<()> {
        if request["step"] == "screen-episodes" && ["http_400", "http_401", "http_403", "http_404", "http_422"].contains(&code) {
            self.automation_put("screen.request-block/1", &json!({"config_revision":request["config_revision"],"feature_revision":request["feature_revision"],"error":code}))?;
        }
        Ok(())
    }

    pub fn screen_reply_allowed(&self, r: &Value) -> Result<()> {
        let id = r["job"]["input_ref"].as_str().unwrap_or("");
        let data = self.automation_get(&format!("screen.input/1:{id}"))?;
        self.screen_validate(&data)?;
        if data["digest"] != r["source_revision"]
            || sha256_hex(&serde_json::to_vec(&self.model_config()?)?) != r["config_revision"]
            || self.feature_settings()?["items"]["screen-episodes"] != r["feature_revision"]
        {
            return Err(bad("source_or_configuration_changed"));
        }
        let input = self.activity_input(&self.screen_episode_light(&data)?)?;
        if self.activity_cache_key(&input)? != r["cache_key"] {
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
    pub fn screen_complete(&self, r: &Value, output: &Value) -> Result<Value> {
        self.screen_reply_allowed(r)?;
        let raw = output.as_str().ok_or_else(|| bad("invalid_output"))?;
        let output: Value = serde_json::from_str(raw).map_err(|_| bad("invalid_output"))?;
        let title = output["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.chars().count() <= 120)
            .ok_or_else(|| bad("invalid_title"))?;
        let summary = output["summary"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.chars().count() <= 4000)
            .ok_or_else(|| bad("invalid_summary"))?;
        let id = r["job"]["input_ref"].as_str().unwrap();
        let data = self.automation_get(&format!("screen.input/1:{id}"))?;
        let ep = self.screen_episode_light(&data)?;
        // Citations are the short references of the input; map them back to message and excerpt ids.
        let mut cited = Vec::new();
        for c in output["citations"].as_array().ok_or_else(|| bad("invalid_citations"))? {
            let real = c.as_str().and_then(|k| r["refs"][k].as_str()).ok_or_else(|| bad("invalid_citations"))?;
            cited.push(real.to_string());
        }
        let key = r["cache_key"].as_str().unwrap_or("").to_string();
        self.db.transaction(||{
            let old=self.db.first("SELECT rev,status FROM episodes WHERE episode_id=? ORDER BY rev DESC LIMIT 1",&[text(id)],|r|(r.int(0),r.text(1)))?.ok_or_else(||bad("source_changed"))?;
            if ["confirmed","edited","rejected"].contains(&old.1.as_str()){return Err(bad("user_edited"));}
            let rev=old.0+1;
            self.db.execute("UPDATE episodes SET status='superseded' WHERE episode_id=? AND status='draft'",&[text(id)])?;
            self.db.execute("INSERT INTO episodes VALUES(?,?,?,?,?,?,'activity','draft','screen-summary/1',?,?,NULL,?)",&[text(id),int(rev),int(ep.start_ms),int(ep.end_ms),text(title),text(summary),text(r["assignment"]["model"].to_string()),text(crate::activity::PROMPT_VERSION),int(self.clock.now_ms())])?;
            self.db.execute("INSERT INTO episode_evidence SELECT episode_id,?,event_id,role,selector_json FROM episode_evidence WHERE episode_id=? AND rev=?",&[int(rev),text(id),int(old.0)])?;
            for evidence in r["evidence"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                self.db.execute("INSERT OR IGNORE INTO episode_evidence VALUES(?,?,?,'supporting','{}')",
                    &[text(id), int(rev), text(evidence)])?;
            }
            let result=json!({"format":"screen-summary/1","episode_id":id,"revision":rev,"title":title,"summary":summary,"citations":cited,"producer":r["assignment"]["model"],"source_revision":r["source_revision"],"prompt_version":crate::activity::PROMPT_VERSION,"cache_key":key});
            self.automation_put(&format!("screen.summary/1:{id}:{rev}"),&result)?;
            self.automation_put(&format!("screen.cache/1:{id}"),&json!({"key":key,"rev":rev}))?;
            self.db.execute("UPDATE jobs SET state='done',lease_until_ms=NULL,output_ref=? WHERE job_id=?",&[text(format!("episode:{id}:{rev}")),text(r["job"]["id"].as_str().unwrap())])?;
            Ok(result)
        })
    }
    pub fn screen_command(&self, v: &Value) -> Result<Value> {
        match v["action"].as_str().unwrap_or("status") {
            "status" => {
                let allowed = self.screen_allowed_sources()?;
                let rows=self.db.query("SELECT episode_id,rev,start_ms,end_ms,title,summary,model_ref,status FROM episodes WHERE episode_id LIKE 'screen:%' AND status IN ('draft','edited','confirmed') AND rev=(SELECT MAX(p.rev) FROM episodes p WHERE p.episode_id=episodes.episode_id) ORDER BY start_ms DESC LIMIT 100",&[],|r|json!({"id":r.text(0),"revision":r.int(1),"start_ms":r.int(2),"end_ms":r.int(3),"title":r.opt_text(4),"summary":r.opt_text(5),"model":r.opt_text(6),"status":r.text(7)}))?;
                let mut visible = Vec::new();
                for r in rows {
                    let data = self
                        .automation_get(&format!("screen.input/1:{}", r["id"].as_str().unwrap()))?;
                    if self.screen_validate(&data).is_ok() {
                        visible.push(r);
                    }
                }
                Ok(
                    json!({"report":self.automation_get("screen.scan/1")?,"episodes":visible,"sources":allowed}),
                )
            }
            "detail" => {
                let data = self.automation_get(&format!(
                    "screen.input/1:{}",
                    v["id"].as_str().unwrap_or("")
                ))?;
                self.screen_validate(&data)?;
                let mut data = data;
                data["episode"] = serde_json::to_value(self.screen_episode(&data)?)?;
                Ok(data)
            }
            "run" => {
                let job = self.screen_enqueue(v["id"].as_str().unwrap_or(""), Some(&["failed", "cancelled"]))?;
                self.automation_put("screen.request-block/1", &Value::Null)?;
                Ok(job)
            },
            "rebuild" => {
                self.automation_put("screen.scan/1", &Value::Null)?;
                self.screen_scan()
            }
            "edit" => self.screen_edit(v),
            "important" => {
                let family = v["family"]
                    .as_str()
                    .filter(|v| v.len() == 64)
                    .ok_or_else(|| bad("段落族无效"))?;
                self.db.execute(
                    "INSERT INTO corrections VALUES(?,'event_label',?,'relabel',?,?)",
                    &[
                        text(uuid_v4()),
                        text(family),
                        text(json!({"screen_important":true}).to_string()),
                        int(self.clock.now_ms()),
                    ],
                )?;
                self.automation_put("screen.scan/1", &Value::Null)?;
                Ok(json!({"saved":true}))
            }
            _ => Err(bad("未知屏幕整理操作")),
        }
    }
}

impl TimelineStore {
    fn screen_edit(&self, v: &Value) -> Result<Value> {
        let id = v["id"].as_str().ok_or_else(|| bad("缺少片段"))?;
        let data = self.automation_get(&format!("screen.input/1:{id}"))?;
        self.screen_validate(&data)?;
        let title = v["title"]
            .as_str()
            .filter(|s| s.chars().count() <= 120)
            .ok_or_else(|| bad("标题过长"))?;
        let summary = v["summary"]
            .as_str()
            .filter(|s| s.chars().count() <= 4000)
            .ok_or_else(|| bad("摘要过长"))?;
        self.db.transaction(||{
            let rev=self.db.scalar("SELECT MAX(rev) FROM episodes WHERE episode_id=?",&[text(id)])?;
            self.db.execute("INSERT INTO episodes SELECT episode_id,rev+1,start_ms,end_ms,?, ?,kind,'edited','user',NULL,NULL,NULL,? FROM episodes WHERE episode_id=? AND rev=?",&[text(title),text(summary),int(self.clock.now_ms()),text(id),int(rev)])?;
            self.db.execute("UPDATE episodes SET status='superseded' WHERE episode_id=? AND status='draft' AND rev<=?",&[text(id),int(rev)])?;
            self.db.execute("INSERT INTO episode_evidence SELECT episode_id,?,event_id,role,selector_json FROM episode_evidence WHERE episode_id=? AND rev=?",&[int(rev+1),text(id),int(rev)])?;
            self.db.execute("INSERT INTO corrections VALUES(?,'episode',?,'edit_text',?,?)",&[text(uuid_v4()),text(id),text(json!({"title":title,"summary":summary,"from_rev":rev}).to_string()),int(self.clock.now_ms())])?;
            Ok(json!({"saved":true}))
        })
    }
}

/// Drops frame and line text from a stored screen input (schema 9); `screen_episode` rebuilds it.
pub(crate) fn slim_screen_input(mut data: Value) -> Value {
    let ids: Vec<Value> = data["episode"]["frames"].as_array().into_iter().flatten().map(|f| f["event_id"].clone()).collect();
    for key in ["frames", "lines"] {
        if let Some(items) = data["episode"][key].as_array_mut() {
            for item in items {
                let Some(o) = item.as_object_mut() else { continue };
                o.remove("text");
                if key == "lines" {
                    // Schema 10: the family hash is recomputed on every scan and never read back from storage.
                    o.remove("family");
                    if let Some(i) = o.get("event_id").and_then(|e| ids.iter().position(|id| id == e)) {
                        o.remove("event_id");
                        o.insert("f".into(), json!(i));
                    }
                }
            }
        }
    }
    data
}

/// Evidence selector for one frame (schema 10): `[start, end, is_new, weight]` per line. The event, field and text
/// come from the evidence row and the paragraph table; `hydrate_screen_selector` restores the public shape.
pub(crate) fn screen_selector(frame: &crate::screen_cleanup::ScreenFrame, lines: &[crate::screen_cleanup::ScreenLine]) -> Value {
    let lines: Vec<Value> = lines.iter().filter(|l| l.event_id == frame.event_id)
        .map(|l| json!([l.start, l.end, u8::from(l.is_new), l.weight])).collect();
    json!({"format":"screen-selector/2","source_revision":frame.revision,"lines":lines})
}

impl TimelineStore {
    /// `screen-selector/2` → the `screen-selector/1` shape clients read (lines with event, field and text).
    pub(crate) fn hydrate_screen_selector(&self, event_id: &str, selector: Value) -> Value {
        if selector["format"] != "screen-selector/2" { return selector; }
        let Ok((field, body)) = self.screen_frame_body(event_id) else { return selector };
        let chars: Vec<char> = body.chars().collect();
        let lines: Vec<Value> = selector["lines"].as_array().into_iter().flatten().map(|l| {
            let (start, end) = (l[0].as_u64().unwrap_or(0) as usize, l[1].as_u64().unwrap_or(0) as usize);
            let text: String = chars.get(start.min(chars.len())..end.min(chars.len())).map(|c| c.iter().collect()).unwrap_or_default();
            json!({"event_id":event_id,"field":field,"start":start,"end":end,"text":text,"is_new":l[2]==1,"weight":l[3]})
        }).collect();
        json!({"format":"screen-selector/1","source_revision":selector["source_revision"],"lines":lines})
    }
}

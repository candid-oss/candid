//! Fixed workflows reuse jobs and ai_calls. Versioned configuration lives in store_meta; outputs go to the
//! derived layer (see `derived.rs`). No secrets are persisted.
use crate::{
    db::{int, text, RowExt},
    sha256_hex, uuid_v4, Result, TimelineError, TimelineStore,
};
use serde_json::{json, Value};
pub const CATALOG: &str = include_str!("../../../workflows/catalog.json");
pub const OUTPUT_SCHEMA: &str = include_str!("../../../workflows/outputs.schema.json");
pub const PROMPTS: &str = include_str!("../../../workflows/prompts.json");

/// What `workflow_scan` remembers between passes: which recordings it last saw in which state.
#[derive(Default)]
pub(crate) struct RecordingScan {
    retired: bool,
    global: String,
    seen: std::collections::HashMap<String, String>,
}
fn bad(s: &str) -> TimelineError {
    TimelineError::InvalidInput(s.into())
}

/// The first assigned model in the caller's role order. Provider checks stay separate so callers that
/// borrow another role only when the preferred provider is unavailable can keep that policy.
pub(crate) fn model_assignment<'a>(config: &'a Value, roles: &[&str]) -> Option<&'a Value> {
    let assignments = config["roles"].as_array()?;
    roles.iter().find_map(|role| {
        assignments.iter().find(|a| a["role"] == *role && a["model"].is_object())
    })
}

pub(crate) fn enabled_provider<'a>(config: &'a Value, model: &Value) -> Option<&'a Value> {
    config["providers"].as_array()?.iter()
        .find(|p| p["provider_id"] == model["provider_id"] && p["enabled"] == true)
}

impl TimelineStore {
    pub(crate) fn wf_get(&self, key: &str) -> Result<Value> {
        Ok(self
            .db
            .first(
                "SELECT value FROM store_meta WHERE key=?",
                &[text(key)],
                |r| r.text(0),
            )?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null))
    }
    pub(crate) fn wf_put(&self, key: &str, v: &Value) -> Result<()> {
        self.db.execute(
            "INSERT INTO store_meta VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value IS NOT excluded.value",
            &[text(key), text(v.to_string())],
        )
    }
    pub fn workflow_invalidate(&self, id: &str, reason: &str) -> Result<()> {
        self.db.execute("UPDATE jobs SET state='cancelled',lease_until_ms=NULL,error_code=?,updated_ms=? WHERE job_id=? AND state IN ('queued','running')",&[text(reason),int(self.clock.now_ms()),text(id)])
    }
    pub fn workflow_wait(&self, id: &str, reason: &str) -> Result<()> {
        self.db.execute(
            "UPDATE jobs SET error_code=? WHERE job_id=? AND state='queued' AND error_code IS NOT ?",
            &[text(reason), text(id), text(reason)],
        )
    }
    fn retry_route_key(provider: &Value) -> String {
        format!("retry.route/1:{}", sha256_hex(provider.to_string().as_bytes()))
    }

    /// One deadline per route. After the deadline only the first job probes the route.
    pub fn workflow_route_retry(&self, provider: &Value) -> Result<Value> {
        self.wf_get(&Self::retry_route_key(provider))
    }

    pub fn workflow_probe_route(&self, provider: &Value, until: i64, mut retry: Value) -> Result<()> {
        retry["until_ms"] = json!(until);
        retry["probing"] = json!(true);
        self.wf_put(&Self::retry_route_key(provider), &retry)
    }

    pub fn workflow_route_failed(&self, provider: &Value, reason: &str, probe: bool) -> Result<()> {
        let retry = self.workflow_route_retry(provider)?;
        let now = self.clock.now_ms();
        // Other calls that were already in flight when the route failed share its deadline.
        if !probe && retry["until_ms"].as_i64().is_some_and(|until| until > now) {
            return Ok(());
        }
        let delays = [30_000, 120_000, 600_000];
        let failures = retry["failures"].as_u64().unwrap_or(0).min(2) as usize;
        self.wf_put(&Self::retry_route_key(provider), &json!({
            "reason": reason, "until_ms": now + delays[failures], "failures": failures + 1,
        }))
    }

    pub fn workflow_route_recovered(&self, provider: &Value) -> Result<()> {
        self.db.execute("DELETE FROM store_meta WHERE key=?", &[text(Self::retry_route_key(provider))])
    }

    pub fn workflow_recheck_routes(&self) -> Result<()> {
        self.db.execute("DELETE FROM store_meta WHERE key GLOB 'retry.route/1:*'", &[])
    }

    pub(crate) fn workflow_budget(&self, c: &Value, a: &Value, input_bytes: usize) -> Result<()> {
        if let Some(max) = a["limits_json"]["max_input_tokens"].as_u64() {
            if input_bytes as u64 > max {
                return Err(bad("input_limit"));
            }
        }
        let Some(budget) = a["limits_json"]["daily_budget"].as_f64() else {
            return Ok(());
        };
        if !budget.is_finite() || budget < 0.0 {
            return Err(bad("invalid_budget"));
        }
        let model = c["models"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| {
                m["provider_id"] == a["model"]["provider_id"]
                    && m["model_id"] == a["model"]["model_id"]
            })
            .ok_or_else(|| bad("waiting_budget_cost_unknown"))?;
        let prices = &model["cost_json"]["per_mtok"];
        let (Some(input), Some(output)) = (prices["input"].as_f64(), prices["output"].as_f64())
        else {
            return Err(bad("waiting_budget_cost_unknown"));
        };
        if input < 0.0 || output < 0.0 || !input.is_finite() || !output.is_finite() {
            return Err(bad("invalid_prices"));
        }
        let from = self.clock.now_ms() - self.clock.now_ms().rem_euclid(86400000);
        let rows = self.db.query(
            "SELECT cost,currency FROM ai_calls WHERE started_ms>=? AND provider_id=? AND model_id=?",
            &[int(from),text(a["model"]["provider_id"].as_str().unwrap_or("")),text(a["model"]["model_id"].as_str().unwrap_or(""))],
            |r| {
                (
                    if r.is_null(0) {
                        None
                    } else {
                        Some(r.double(0))
                    },
                    r.opt_text(1),
                )
            },
        )?;
        let currency = model["cost_json"]["currency"].as_str();
        if rows
            .iter()
            .any(|(cost, c)| cost.is_none() || c.as_deref() != currency)
        {
            return Err(bad("waiting_budget_cost_unknown"));
        }
        let spent: f64 = rows.iter().filter_map(|r| r.0).sum();
        let cap = a["limits_json"]["max_output_tokens"]
            .as_u64()
            .unwrap_or(1024)
            .min(4096);
        // UTF-8 bytes conservatively bound text tokens. Images/audio require explicit unknown-cost handling.
        let reserve = (input_bytes as f64 * input + cap as f64 * output) / 1_000_000.0;
        if spent + reserve > budget {
            return Err(bad("waiting_budget"));
        }
        Ok(())
    }
    pub fn model_prepare(&self, v: &Value) -> Result<Value> {
        let c = self.model_config()?;
        let model = &v["model"];
        let provider = enabled_provider(&c, model).ok_or_else(|| bad("waiting_model"))?;
        let assignments: Vec<_> = c["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["model"] == *model)
            .collect();
        let role = assignments
            .iter()
            .find(|a| a["role"] == v["role"])
            .or_else(|| assignments.first())
            .map(|a| (*a).clone())
            .unwrap_or(json!({"model":model}));
        for assignment in &assignments {
            self.workflow_budget(&c, assignment, v["messages"].to_string().len())?;
        }
        self.workflow_budget(&c, &role, v["messages"].to_string().len())?;
        Ok(
            json!({"provider":provider,"assignment":role,"step":v["feature"],"messages":v["messages"],"max_tokens":v["max_tokens"],"temperature":v["temperature"],"json_mode":v["json_mode"],"response_schema":v["response_schema"],"client":"app","speech":false,"job":{"id":v["run_id"]}}),
        )
    }
    pub fn import_usage(&self, v: &Value) -> Result<Value> {
        for call in v["calls"].as_array().into_iter().flatten() {
            let id = call["call_id"]
                .as_str()
                .ok_or_else(|| bad("缺少调用编号"))?;
            self.db.execute("INSERT OR IGNORE INTO ai_calls(call_id,started_ms,ended_ms,feature,client,run_id,provider_id,model_id,destination,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,cost,currency,cost_source,latency_ms,status,error_code,request_bytes,response_bytes) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",&[
                text(id),int(call["started_ms"].as_i64().unwrap_or(0)),crate::db::opt_int(call["ended_ms"].as_i64()),text(call["feature"].as_str().unwrap_or("legacy")),text(call["client"].as_str().unwrap_or("app")),crate::db::opt_text(call["run_id"].as_str()),text(call["provider_id"].as_str().unwrap_or("")),text(call["model_id"].as_str().unwrap_or("")),text(call["destination"].as_str().unwrap_or("")),crate::db::opt_int(call["input_tokens"].as_i64()),crate::db::opt_int(call["output_tokens"].as_i64()),crate::db::opt_int(call["cache_read_tokens"].as_i64()),crate::db::opt_int(call["cache_write_tokens"].as_i64()),call["cost"].as_f64().map(crate::db::P::Real).unwrap_or(crate::db::P::Null),crate::db::opt_text(call["currency"].as_str()),text(call["cost_source"].as_str().unwrap_or("unknown")),crate::db::opt_int(call["latency_ms"].as_i64()),text(call["status"].as_str().unwrap_or("error")),crate::db::opt_text(call["error_code"].as_str()),crate::db::opt_int(call["request_bytes"].as_i64()),crate::db::opt_int(call["response_bytes"].as_i64())])?;
        }
        Ok(json!({"imported":true}))
    }
    pub fn model_config(&self) -> Result<Value> {
        let v = self.wf_get("models.config/1")?;
        Ok(if v.is_null() {
            json!({"version":1,"providers":[],"models":[],"roles":[]})
        } else {
            v
        })
    }
    pub fn model_command(&self, v: &Value) -> Result<Value> {
        match v["action"].as_str().unwrap_or("get") {
            "get" => self.model_config(),
            "budget" => self.daily_budget_setting(None),
            "set_budget" => self.daily_budget_setting(Some(
                v.get("limit_usd").ok_or_else(|| bad("limit_usd 必须是非负数或 null"))?,
            )),
            "import_usage" => self.import_usage(v),
            "save" => {
                let c = &v["config"];
                if c["version"] != 1 || !c["providers"].is_array() || !c["roles"].is_array() {
                    return Err(bad("不支持的模型配置版本"));
                }
                for p in c["providers"].as_array().unwrap() {
                    if p.as_object().is_none_or(|o| {
                        o.keys().any(|k| {
                            ![
                                "provider_id",
                                "name",
                                "api",
                                "base_url",
                                "secret_ref",
                                "destination",
                                "enabled",
                                "headers_json",
                                "created_ms",
                                "updated_ms",
                            ]
                            .contains(&k.as_str())
                        })
                    }) {
                        return Err(bad("模型配置含未知字段"));
                    }
                    if p["secret_ref"]
                        .as_str()
                        .is_some_and(|r| r.starts_with("sk-") || r.len() > 80)
                    {
                        return Err(bad("只允许保存钥匙串引用"));
                    }
                    let url = p["base_url"].as_str().unwrap_or("");
                    if !(url.starts_with("http://") || url.starts_with("https://"))
                        || url.contains('@')
                        || url.contains('?')
                        || url.contains('#')
                    {
                        return Err(bad("模型地址无效或含凭据"));
                    }
                    for (k, _) in p["headers_json"].as_object().into_iter().flatten() {
                        if [
                            "authorization",
                            "proxy-authorization",
                            "x-api-key",
                            "api-key",
                            "cookie",
                            "x-goog-api-key",
                        ]
                        .contains(&k.to_lowercase().as_str())
                        {
                            return Err(bad("凭据必须存入钥匙串"));
                        }
                    }
                }
                if self.model_config()? != *c {
                    self.db.transaction(||{
                self.db.execute("DELETE FROM ai_roles",&[])?;self.db.execute("DELETE FROM ai_models",&[])?;self.db.execute("DELETE FROM ai_providers",&[])?;
                for p in c["providers"].as_array().unwrap(){self.db.execute("INSERT INTO ai_providers(provider_id,name,api,base_url,secret_ref,destination,enabled,headers_json,created_ms,updated_ms) VALUES(?,?,?,?,?,?,?,?,?,?)",&[text(p["provider_id"].as_str().unwrap_or("")),text(p["name"].as_str().unwrap_or("")),text(p["api"].as_str().unwrap_or("other")),text(p["base_url"].as_str().unwrap_or("")),crate::db::opt_text(p["secret_ref"].as_str()),text(p["destination"].as_str().unwrap_or("on_device")),int(if p["enabled"]==true{1}else{0}),text(p.get("headers_json").unwrap_or(&json!({})).to_string()),int(self.clock.now_ms()),int(self.clock.now_ms())])?;}
                for m in c["models"].as_array().into_iter().flatten(){self.db.execute("INSERT INTO ai_models(provider_id,model_id,modalities_json,cost_json) VALUES(?,?,?,?)",&[text(m["provider_id"].as_str().unwrap_or("")),text(m["model_id"].as_str().unwrap_or("")),text(m.get("modalities_json").unwrap_or(&json!(["text"])).to_string()),crate::db::opt_text(m.get("cost_json").filter(|v|!v.is_null()).map(Value::to_string))])?;}
                for a in c["roles"].as_array().unwrap(){let model=&a["model"];if model.is_object()&&self.db.scalar("SELECT COUNT(*) FROM ai_models WHERE provider_id=? AND model_id=?",&[text(model["provider_id"].as_str().unwrap_or("")),text(model["model_id"].as_str().unwrap_or(""))])?==0{self.db.execute("INSERT INTO ai_models(provider_id,model_id) VALUES(?,?)",&[text(model["provider_id"].as_str().unwrap_or("")),text(model["model_id"].as_str().unwrap_or(""))])?;}
                self.db.execute("INSERT INTO ai_roles(role,provider_id,model_id,fallback_json,limits_json) VALUES(?,?,?,?,?)",&[text(a["role"].as_str().unwrap_or("")),crate::db::opt_text(model["provider_id"].as_str()),crate::db::opt_text(model["model_id"].as_str()),text(a.get("fallback_json").unwrap_or(&json!([])).to_string()),text(a.get("limits_json").unwrap_or(&json!({})).to_string())])?;}
                self.wf_put("models.config/1",c)
                })?;
                    self.db.execute("UPDATE jobs SET state='cancelled',lease_until_ms=NULL,error_code='configuration_changed' WHERE state IN ('queued','running') AND (kind LIKE 'workflow.%' OR kind GLOB 'speech.*')",&[])?;
                }
                Ok(c.clone())
            }
            "usage" => Ok(
                json!({"calls":self.db.query("SELECT call_id,started_ms,ended_ms,feature,run_id,provider_id,model_id,destination,input_tokens,output_tokens,cost,currency,cost_source,status,error_code,client,cache_read_tokens,cache_write_tokens,latency_ms,request_bytes,response_bytes FROM ai_calls ORDER BY started_ms",&[],|r|json!({"call_id":r.text(0),"started_ms":r.int(1),"ended_ms":r.opt_int(2),"feature":r.text(3),"run_id":r.opt_text(4),"provider_id":r.text(5),"model_id":r.text(6),"destination":r.text(7),"input_tokens":r.opt_int(8),"output_tokens":r.opt_int(9),"cost":r.get::<_,Option<f64>>(10).ok().flatten(),"currency":r.opt_text(11),"cost_source":r.opt_text(12),"status":r.text(13),"error_code":r.opt_text(14),"client":r.text(15),"cache_read_tokens":r.opt_int(16),"cache_write_tokens":r.opt_int(17),"latency_ms":r.opt_int(18),"request_bytes":r.opt_int(19),"response_bytes":r.opt_int(20)}))?}),
            ),
            _ => Err(bad("未知模型操作")),
        }
    }
    fn workflow_approvals(&self) -> Result<Value> {
        let c = self.model_config()?;
        let mut result = json!({});
        for p in c["providers"].as_array().into_iter().flatten() {
            for source in ["import", "mac_microphone", "mac_system_audio", "mac_region"] {
                let key = format!("{}:{}", source, p["provider_id"].as_str().unwrap_or(""));
                result[&key] = json!(
                    self.wf_get(&format!("workflows.approval/1:{key}"))?
                        == sha256_hex(&serde_json::to_vec(p)?)
                );
            }
        }
        Ok(result)
    }
    pub fn workflow_command(&self, v: &Value) -> Result<Value> {
        match v["action"].as_str().unwrap_or("status") {
            "organization" => Ok(json!({"enabled": self.organization_enabled()?})),
            "set_organization" => self.set_organization_enabled(v["enabled"].as_bool().ok_or_else(|| bad("enabled 必须为布尔值"))?),
            "status" => {
                let mut status = json!({
                    "catalog": serde_json::from_str::<Value>(CATALOG)?,
                    "features": self.feature_settings()?,
                    "settings": self.wf_get("workflows.settings/1")?,
                    "approvals": self.workflow_approvals()?
                });
                if v["include_activity"] != false {
                    status["output_schema"] = serde_json::from_str::<Value>(OUTPUT_SCHEMA)?;
                    status["jobs"] = self.job_command(&json!({"action":"list"}))?["jobs"].take();
                    status["usage"] = self.model_command(&json!({"action":"usage"}))?;
                }
                Ok(status)
            }
            "features" => self.save_feature_settings(&v["config"]),
            "authorize" => {
                let source = v["source"].as_str().unwrap_or("");
                if !["import", "mac_microphone", "mac_system_audio", "mac_region"].contains(&source) {
                    return Err(bad("来源无效"));
                }
                let c = self.model_config()?;
                let provider = c["providers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|p| p["provider_id"] == v["provider_id"])
                    .ok_or_else(|| bad("缺少模型来源"))?;
                let key = format!(
                    "workflows.approval/1:{}:{}",
                    source,
                    v["provider_id"].as_str().unwrap_or("")
                );
                self.wf_put(
                    &key,
                    &if v["allowed"] == true {
                        json!(sha256_hex(&serde_json::to_vec(provider)?))
                    } else {
                        Value::Null
                    },
                )?;
                Ok(json!({"saved":true}))
            }
            "speaker_policy" => self.save_recording_speaker_policy(v["id"].as_str().unwrap_or(""), &v["policy"]),
            "speakers" => self.rerun_recording(v["id"].as_str().unwrap_or(""), None),
            "settings" => {
                let c = &v["settings"];
                if c["version"] != 1 {
                    return Err(bad("不支持的流程设置版本"));
                }
                self.wf_put("workflows.settings/1", c)?;
                if c["automatic"] == false {
                    self.db.execute("UPDATE jobs SET state='cancelled',lease_until_ms=NULL,error_code='automatic_disabled' WHERE kind GLOB 'speech.*' AND state IN ('queued','running')",&[])?;
                }
                if c["summary"] == false {
                    self.db.execute("UPDATE jobs SET state='cancelled',lease_until_ms=NULL,error_code='automatic_disabled' WHERE kind='workflow.summary' AND state IN ('queued','running')",&[])?;
                }
                if c["titles"] == false {
                    self.db.execute("UPDATE jobs SET state='cancelled',lease_until_ms=NULL,error_code='automatic_disabled' WHERE kind='workflow.title' AND state IN ('queued','running')",&[])?;
                }
                Ok(c.clone())
            }
            "enqueue" => {
                let id = v["id"].as_str().ok_or_else(|| bad("缺少资料"))?;
                let step = v["step"].as_str().unwrap_or("title");
                if !["title", "summary", "decisions", "tags", "screenshot"].contains(&step) {
                    return Err(bad("此流程尚不可执行"));
                }
                let item = self.workflow_source(id)?;
                if step != "screenshot" && item["segments"].as_array().is_none_or(|s| s.is_empty())
                {
                    return Err(bad("请先完成转写"));
                }
                self.workflow_enqueue(id, step, &item, Some(&["done", "failed", "cancelled"]))
            }
            "daily" => {
                let day = v["day"].as_str().ok_or_else(|| bad("缺少日期"))?;
                chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
                    .map_err(|_| bad("日期格式无效"))?;
                let start = v["start_ms"].as_str().and_then(|s| s.parse::<i64>().ok());
                let end = v["end_ms"].as_str().and_then(|s| s.parse::<i64>().ok());
                let items = self.media_command(&json!({"action":"list","limit":1000}))?;
                let sources: Vec<_> = items["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|i| {
                        i["kind"] == "audio"
                            && i["occurred_at"]
                                .as_str()
                                .is_some_and(|s| match (start, end) {
                                    (Some(a), Some(b)) => chrono::DateTime::parse_from_rfc3339(s)
                                        .is_ok_and(|t| {
                                            t.timestamp_millis() >= a && t.timestamp_millis() < b
                                        }),
                                    _ => s.starts_with(day),
                                })
                    })
                    .map(|i| i["id"].clone())
                    .collect();
                if sources.is_empty() {
                    return Err(bad("当天没有录音"));
                }
                let id = format!("workflow-day:{day}");
                self.wf_put(&format!("workflow.sources/1:{id}"), &json!(sources))?;
                let item = self.workflow_source(&id)?;
                self.workflow_enqueue(&id, "daily", &item, Some(&[]))
            }
            "drafts" => {
                let id = v["id"].as_str().unwrap_or("");
                let item = self.workflow_source(id)?;
                let revision = crate::speakers::segments_revision(&item["segments"]);
                let mut drafts = self.workflow_drafts(id)?;
                if let Some(o) = drafts.as_object_mut() {
                    o.retain(|_, d| d["source_revision"] == revision);
                }
                Ok(drafts)
            }
            _ => Err(bad("未知流程操作")),
        }
    }
    fn workflow_source(&self, id: &str) -> Result<Value> {
        if id.starts_with("workflow-day:") {
            let sources = self.wf_get(&format!("workflow.sources/1:{id}"))?;
            let mut segments = Vec::new();
            for (index, source) in sources
                .as_array()
                .ok_or_else(|| bad("缺少回顾来源"))?
                .iter()
                .enumerate()
            {
                let source = source.as_str().ok_or_else(|| bad("无效来源"))?;
                let item = self.workflow_source(source)?;
                for segment in item["segments"].as_array().into_iter().flatten() {
                    let mut segment = segment.clone();
                    segment["text"] = json!(format!(
                        "[录音{}：{}] {}",
                        index + 1,
                        item["title"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .unwrap_or("未命名"),
                        segment["text"].as_str().unwrap_or("")
                    ));
                    segment["source_id"] = json!(source);
                    segments.push(segment);
                }
            }
            return Ok(
                json!({"id":id,"kind":"day","segments":segments,"content_revision":sources}),
            );
        }
        let item = self.media_item(id)?;
        if !self.media_text_allowed(id, item["source"].as_str().unwrap_or(""))? {
            return Err(TimelineError::Denied("media_text_storage_disabled".into()));
        }
        Ok(item)
    }
    fn workflow_enqueue(&self, id: &str, step: &str, item: &Value, restart_for: Option<&[&str]>) -> Result<Value> {
        self.feature_check(step, item, None)?;
        let config = self.model_config()?;
        let version = sha256_hex(&serde_json::to_vec(&json!([
            config,
            crate::speakers::transcript(&item["segments"]),
            item["content_revision"]
        ]))?);
        self.enqueue_organization_job(&format!("workflow.{step}"), id, &format!("fixed/1:{version}"), None, restart_for)
    }
    /// Queues what recordings need: one transcription job after a recording stops, then title and summary.
    /// Only recordings whose fingerprint changed since the last scan are loaded; a change of settings, model setup
    /// or sources re-examines all of them. Nothing is queued while a recording is still running.
    pub fn workflow_scan(&self) -> Result<()> {
        let stamp = (self.background_revision("workflows")?, 0);
        let forced = self.workflow_scan_stamp.get().is_none();
        if self.workflow_scan_stamp.get() == Some(stamp) { return Ok(()); }
        let mut scan = self.recording_scan.borrow_mut();
        if !scan.retired {
            let retired = self.retire_recording_jobs()?;
            if retired > 0 { eprintln!("录音：取消旧版分段与说话人作业 {retired} 个，改为每条录音一个作业"); }
            scan.retired = true;
        }
        let settings = self.wf_get("workflows.settings/1")?;
        // New recordings are transcribed with speakers unless turned off (user decision 2026-11-13: matching and
        // naming happen on their own; every automatic step stays switchable).
        let automatic = settings["automatic"] != false;
        // Titles for transcribed recordings are on unless turned off (user decision 2026-11-12).
        let titles = settings["titles"] != false;
        let summary = settings["summary"] == true;
        if !automatic && !titles && !summary {
            self.workflow_scan_stamp.set(Some(stamp));
            return Ok(());
        }
        let global = sha256_hex(&serde_json::to_vec(&json!([settings, self.model_config()?, self.speech_settings()?, self.speech_installed()?, self.feature_settings()?,
            self.db.query("SELECT kind,status,policy_json FROM sources ORDER BY rowid", &[], |r| json!([r.text(0), r.text(1), r.text(2)]))?]))?);
        if forced || scan.global != global {
            scan.global = global;
            scan.seen.clear();
        }
        let mode = settings["mode"].as_str().filter(|m| ["quick", "conversation"].contains(m)).unwrap_or("conversation");
        for (id, fingerprint) in self.recording_fingerprints(None)? {
            if scan.seen.get(&id) == Some(&fingerprint) { continue; }
            if self.workflow_scan_recording(&id, mode, automatic, titles, summary).is_ok() {
                // What this pass queued is part of the fingerprint; record the state after it.
                if let Some((_, after)) = self.recording_fingerprints(Some(&id))?.pop() { scan.seen.insert(id, after); }
            }
        }
        self.workflow_scan_stamp.set(Some((self.background_revision("workflows")?, 0)));
        Ok(())
    }
    /// `(recording id, fingerprint)` from indexed columns only: files, edit state, deletion, the recording's jobs
    /// and its stored result. No transcript or metadata is decoded.
    fn recording_fingerprints(&self, only: Option<&str>) -> Result<Vec<(String, String)>> {
        let sql = format!("WITH rec(id) AS (SELECT id FROM media_objects WHERE id NOT IN (SELECT id FROM media_parts) AND json_extract(metadata,'$.kind')='audio' UNION SELECT DISTINCT recording_id FROM media_parts)
            SELECT r.id, concat_ws('|',
                (SELECT COUNT(*)||'.'||COALESCE(MAX(rowid),0) FROM media_parts WHERE recording_id=r.id),
                (SELECT length(metadata)||'.'||digest FROM media_objects WHERE id=r.id),
                (SELECT state||'.'||length(title) FROM media_edits WHERE id=r.id),
                (SELECT 1 FROM media_deleted WHERE id=r.id),
                (SELECT group_concat(kind||'.'||state||'.'||config_version) FROM jobs WHERE input_ref=r.id AND kind IN ('{}','workflow.title','workflow.summary')),
                (SELECT length(value) FROM store_meta WHERE key='workflows.speakers.result/1:'||r.id))
            FROM rec r {}", crate::RECORDING_JOB, if only.is_some() { "WHERE r.id=?" } else { "" });
        let params = only.map(|id| vec![text(id)]).unwrap_or_default();
        self.db.query(&sql, &params, |r| (r.text(0), r.text(1)))
    }
    fn workflow_scan_recording(&self, id: &str, mode: &str, automatic: bool, titles: bool, summary: bool) -> Result<()> {
        let item = self.workflow_source(id)?;
        if item["kind"] != "audio" || item["recording_state"] == "recording" { return Ok(()); }
        // The app links a capture file before it reports the recording's state; until it says stopped or
        // interrupted, a recording made of capture files counts as still running.
        if item["recording_parts"].as_array().is_some_and(|p| !p.is_empty())
            && self.db.first("SELECT state FROM media_edits WHERE id=?", &[text(id)], |r| r.text(0))?.is_none() { return Ok(()); }
        if item["processing_status"] != "ready" {
            if automatic && self.feature_source_allowed("transcribe", &item) {
                self.enqueue_recording(id, mode)?;
            }
            return Ok(());
        }
        if item["segments"].as_array().is_none_or(|s| s.is_empty()) { return Ok(()); }
        if titles
            && self.feature_source_allowed("title", &item)
            && self.workflow_drafts(id)?["title"]["source_revision"] != json!(crate::speakers::segments_revision(&item["segments"]))
        {
            self.workflow_enqueue(id, "title", &item, None)?;
        }
        if summary && self.feature_source_allowed("summary", &item) {
            self.workflow_enqueue(id, "summary", &item, None)?;
        }
        Ok(())
    }
    /// Returns a short-lived immutable request; the caller releases the database mutex before HTTP.
    /// While it runs, `feature_check` knows the job's kind and manual flag and asks the power gate with them.
    pub fn workflow_prepare(&self, job: &Value) -> Result<Value> {
        self.organization_job_allows(job)?;
        let previous = self.preparing.replace(Some((job["kind"].as_str().unwrap_or("").to_string(), job["manual"] == true)));
        let result = self.workflow_prepare_inner(job);
        *self.preparing.borrow_mut() = previous;
        result
    }

    fn workflow_prepare_inner(&self, job: &Value) -> Result<Value> {
        if job["kind"] == crate::retention::RETENTION_JOB {
            self.power_allows(crate::job_priority::job_cost(crate::retention::RETENTION_JOB), job["manual"] == true)?;
            return Ok(json!({"job": job}));
        }
        if job["kind"] == crate::context_blocks::reader::JOB_KIND { return self.context_read_prepare(job); }
        if job["kind"] == crate::RECORDING_JOB {return self.recording_prepare(job);}
        if job["kind"] == "screen.summarize" { return self.screen_prepare(job); }
        if job["kind"] == crate::screen_excerpt::JOB_KIND { return self.excerpt_prepare(job); }
        if job["kind"] == "people.judge" { return self.people_judge_prepare(job); }
        if job["kind"] == crate::item_extract::JOB_KIND { return self.items_prepare(job); }
        if job["kind"] == "memory.organize" { return self.memory_flow_prepare(job); }
        let id = job["input_ref"].as_str().unwrap_or("");
        let item = self.workflow_source(id)?;
        let kind = job["kind"].as_str().unwrap_or("");
        if ![
                "workflow.title",
                "workflow.summary",
                "workflow.decisions",
                "workflow.tags",
                "workflow.screenshot",
                "workflow.daily",
            ]
            .contains(&kind)
        {
            return Err(bad("未知固定流程"));
        }
        let step = kind.strip_prefix("workflow.").unwrap_or("title");
        let role = if step == "screenshot" {
            "vision"
        } else if ["summary", "decisions", "daily"].contains(&step) {
            "summary"
        } else {
            "title"
        };
        let c = self.model_config()?;
        self.feature_check(step, &item, None)?;
        // A text step without its own model borrows another text-capable role's model, with the step's prompt.
        let order: &[&str] = match role {
            "title" => &["title", "summary", "vision"],
            "summary" => &["summary", "title", "vision"],
            _ => std::slice::from_ref(&role),
        };
        let (a, p, borrowed) = order
            .iter()
            .enumerate()
            .find_map(|(i, r)| {
                let a = model_assignment(&c, &[r])?;
                Some((a, enabled_provider(&c, &a["model"])?, i > 0))
            })
            .ok_or_else(|| bad("waiting_model"))?;
        self.feature_check(step, &item, Some(p))?;
        // External destinations require an explicit per-source approval. Loopback is the deployed local service.
        // A model server on this Mac (loopback) needs no per-source approval, whatever its label: it is the
        // user's own choice (user decision 2026-11-13). Other hosts keep the one-time approval per source.
        let url = p["base_url"].as_str().unwrap_or("");
        let loopback = [
            "http://127.0.0.1:",
            "http://localhost:",
            "https://localhost:",
            "https://127.0.0.1:",
            "http://[::1]:",
        ]
        .iter()
        .any(|prefix| url.starts_with(prefix));
        if p["destination"] != "on_device" && !loopback {
            let mut sources = vec![item["source"].as_str().unwrap_or("").to_string()];
            if id.starts_with("workflow-day:") {
                sources.clear();
                for source in self
                    .wf_get(&format!("workflow.sources/1:{id}"))?
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    sources.push(
                        self.media_item(source.as_str().unwrap_or(""))?["source"]
                            .as_str()
                            .unwrap_or("")
                            .into(),
                    );
                }
            }
            for source in sources {
                let approval = self.wf_get(&format!(
                    "workflows.approval/1:{}:{}",
                    source,
                    p["provider_id"].as_str().unwrap_or("")
                ))?;
                if approval != sha256_hex(&serde_json::to_vec(p)?) {
                    return Err(TimelineError::Denied("waiting_authorization".into()));
                }
            }
        }
        if p["destination"] == "on_device"
            && !(url.starts_with("http://127.0.0.1:")
                || url.starts_with("http://localhost:")
                || url.starts_with("https://localhost:"))
        {
            return Err(bad("waiting_authorization"));
        }
        let revision = crate::speakers::segments_revision(&item["segments"]);
        let current = self.workflow_enqueue(id, step, &item, None)?;
        if current["id"] != job["id"] {
            return Err(bad("source_or_configuration_changed"));
        }
        let prompt = a["prompt"]
            .as_str()
            .filter(|_| !borrowed)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or(
                serde_json::from_str::<Value>(PROMPTS)?[step]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
            );
        let content = item["segments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if content.len() > 32000 {
            return Err(bad("input_limit"));
        }
        if step == "screenshot" && a["limits_json"]["daily_budget"].is_number() {
            return Err(bad("waiting_budget_cost_unknown"));
        }
        let messages = if step == "screenshot" {
            if item["kind"] != "image" {
                return Err(bad("需要图片来源"));
            }
            use base64::Engine;
            let bytes = std::fs::read(self.media_path(id)?)?;
            if bytes.len() > 16 * 1024 * 1024 {
                return Err(bad("input_limit"));
            }
            let (bytes, mime) = crate::webp::for_model(bytes, item["mime_type"].as_str().unwrap_or("image/png"), crate::feature_settings::is_loopback(p["base_url"].as_str().unwrap_or("")));
            Some(
                json!([{"role":"system","content":prompt},{"role":"user","content":[{"type":"image_url","image_url":{"url":format!("data:{mime};base64,{}",base64::engine::general_purpose::STANDARD.encode(bytes))}}]}]),
            )
        } else {
            None
        };
        self.workflow_budget(&c, a, prompt.len() + content.len())?;
        Ok(
            json!({"job":job,"provider":p,"assignment":a,"config_revision":sha256_hex(&serde_json::to_vec(&c)?),"source_revision":revision,"feature_revision":sha256_hex(&serde_json::to_vec(&self.feature_settings()?["items"][step])?),"step":step,"speech":false,"prompt":prompt,"content":content,"messages":messages}),
        )
    }
    fn workflow_feature_reply_allowed(&self, r: &Value, item: &Value) -> Result<()> {
        let step = r["step"].as_str().unwrap_or("");
        if sha256_hex(&serde_json::to_vec(
            &self.feature_settings()?["items"][step],
        )?) != r["feature_revision"]
        {
            return Err(bad("source_or_configuration_changed"));
        }
        self.feature_check(step, item, None)?;
        Ok(())
    }
    pub fn workflow_reply_allowed(&self, r: &Value) -> Result<()> {
        if r["job"]["kind"] == crate::context_blocks::reader::JOB_KIND { return self.context_read_allowed(r); }
        if r["step"] == "screen-episodes" { return self.screen_reply_allowed(r); }
        if r["step"] == crate::screen_excerpt::FEATURE { return self.excerpt_reply_allowed(r); }
        if r["step"] == "people-judge" { return self.people_judge_reply_allowed(r); }
        if r["step"] == crate::item_extract::FEATURE { return self.items_reply_allowed(r); }
        if r["step"] == crate::memory_store::flow::STEP { return self.memory_flow_reply_allowed(r); }
        let job = &r["job"];
        let item = self.workflow_source(job["input_ref"].as_str().unwrap_or(""))?;
        if sha256_hex(&serde_json::to_vec(&self.model_config()?)?) != r["config_revision"] {
            return Err(bad("configuration_changed"));
        }
        // The recording job depends on the audio, not on the transcript it produces.
        let revision = if r["recording"] == true {
            self.recording_input(job["input_ref"].as_str().unwrap_or(""))?["revision"].clone()
        } else {
            json!(crate::speakers::segments_revision(&item["segments"]))
        };
        if revision != r["source_revision"] {
            return Err(bad("source_changed"));
        }
        self.workflow_feature_reply_allowed(r, &item)?;
        if r["recording"] == true && r["provider"]["speech"] == "external" {
            self.speech_export_allowed(&r["provider"], item["source"].as_str().unwrap_or(""))?;
        }
        self.require_active_job_lease(job)
    }

    pub(crate) fn model_config_matches(&self, request: &Value, feature: &str) -> Result<bool> {
        Ok(sha256_hex(&serde_json::to_vec(&self.model_config()?)?) == request["config_revision"]
            && self.feature_settings()?["items"][feature] == request["feature_revision"])
    }

    pub fn workflow_call_start(&self, request: &Value) -> Result<String> {
        self.db.transaction(|| {
            if request["client"] != "app" && request["job"]["id"].is_string() {
                self.organization_job_allows(&request["job"])?;
            }
            if request["job"]["kind"]==crate::context_blocks::reader::JOB_KIND {
                self.context_read_allowed(request)?;
            }
            self.reserve_activity_model_input(request)?;
            let id = uuid_v4();
            let p = &request["provider"];
            let model = &request["assignment"]["model"]["model_id"];
            let snapshot = self.workflow_call_prices(request)?;
            self.db.execute("INSERT INTO ai_calls(call_id,started_ms,feature,client,run_id,provider_id,model_id,destination,status,error_code,cost_source) VALUES(?,?,?,?,?,?,?,?,'error','interrupted_unknown_charge','unknown')",&[text(&id),int(self.clock.now_ms()),text(request["step"].as_str().unwrap_or("model")),text(if request["client"]=="app"{"app"}else{"worker"}),text(request["job"]["id"].as_str().unwrap_or("")),text(p["provider_id"].as_str().unwrap_or("")),text(model.as_str().unwrap_or("")),text(p["destination"].as_str().unwrap_or(""))])?;
            self.wf_put(&format!("models.call-prices/1:{id}"), &snapshot)?;
            Ok(id)
        })
    }
    pub fn workflow_call_finish(
        &self,
        id: &str,
        status: &str,
        error: Option<&str>,
        usage: &Value,
    ) -> Result<()> {
        let model = self.wf_get(&format!("models.call-prices/1:{id}"))?;
        let prices = &model["cost_json"]["per_mtok"];
        let estimate = match (
            usage["prompt_tokens"].as_f64(),
            usage["completion_tokens"].as_f64(),
            prices["input"].as_f64(),
            prices["output"].as_f64(),
        ) {
            (Some(i), Some(o), Some(pi), Some(po)) => {
                let read = usage["cache_read_tokens"].as_f64()
                    .or_else(|| usage["prompt_tokens_details"]["cached_tokens"].as_f64()).unwrap_or(0.0);
                let write = usage["cache_write_tokens"].as_f64().unwrap_or(0.0);
                // Anthropic reports the uncached input separately. OpenAI includes it all in prompt_tokens.
                let uncached = if model["api"] == "anthropic-messages" { i } else { (i - read - write).max(0.0) };
                Some((uncached * pi + o * po
                    + read * prices["cache_read"].as_f64().unwrap_or(pi)
                    + write * prices["cache_write"].as_f64().unwrap_or(pi)) / 1_000_000.0)
            }
            _ => None,
        };
        let provider_cost = usage["cost"].as_f64().filter(|n| n.is_finite() && *n >= 0.0);
        let cost = provider_cost.or(estimate).filter(|n| n.is_finite() && *n >= 0.0);
        let currency = cost.and_then(|_| {
            if provider_cost.is_some() { usage["currency"].as_str() } else { None }
                .or_else(|| model["cost_json"]["currency"].as_str())
        });
        let source = if provider_cost.is_some() {
            "provider"
        } else if estimate.is_some() {
            "estimated"
        } else {
            "unknown"
        };
        self.db.execute("UPDATE ai_calls SET ended_ms=?,latency_ms=?-started_ms,status=?,error_code=?,input_tokens=?,output_tokens=?,cost=?,currency=?,cost_source=? WHERE call_id=?",&[int(self.clock.now_ms()),int(self.clock.now_ms()),text(status),crate::db::opt_text(error),crate::db::opt_int(usage["prompt_tokens"].as_i64()),crate::db::opt_int(usage["completion_tokens"].as_i64()),cost.map(crate::db::P::Real).unwrap_or(crate::db::P::Null),crate::db::opt_text(currency),text(source),text(id)])
    }
    pub fn workflow_complete(&self, r: &Value, output: &Value) -> Result<Value> {
        if r["job"]["kind"] == crate::context_blocks::reader::JOB_KIND { return self.context_read_complete(r, output); }
        if r["step"] == "screen-episodes" { return self.screen_complete(r, output); }
        if r["step"] == crate::screen_excerpt::FEATURE { return self.excerpt_complete(r, output); }
        if r["step"] == "people-judge" { return self.people_judge_complete(r, output); }
        if r["step"] == crate::item_extract::FEATURE { return self.items_complete(r, output); }
        if r["step"] == crate::memory_store::flow::STEP { return self.memory_flow_complete(r, output); }
        let job = &r["job"];
        let id = job["input_ref"].as_str().unwrap_or("");
        let item = self.workflow_source(id)?;
        self.workflow_feature_reply_allowed(r, &item)?;
        if sha256_hex(&serde_json::to_vec(&self.model_config()?)?) != r["config_revision"] {
            return Err(bad("configuration_changed"));
        }
        if r["recording"] == true {
            return self.recording_complete(r, output);
        }
        if crate::speakers::segments_revision(&item["segments"]) != r["source_revision"] {
            return Err(bad("source_changed"));
        }
        let text_value = output
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 16000)
            .ok_or_else(|| bad("invalid_output"))?;
        let draft = json!({"format":"draft/1","text":text_value,"source_revision":r["source_revision"],"producer":r["assignment"]["model"],"prompt_version":1,"job_id":job["id"]});
        let drafts=self.db.transaction(||{
            let mut drafts=self.workflow_drafts(id)?;
            let step=r["step"].as_str().unwrap_or("title");
            let completed=self.db.scalar("SELECT COUNT(*) FROM jobs j JOIN job_checkpoints c USING(job_id) WHERE j.job_id=? AND j.state='done' AND j.attempts=? AND c.owner=?",&[text(job["id"].as_str().unwrap_or("")),int(job["attempt"].as_i64().unwrap_or(-1)),text(job["owner"].as_str().unwrap_or(""))])?==1;
            if completed&&drafts[step]==draft{return Ok(drafts);}
            if self.db.scalar("SELECT COUNT(*) FROM jobs j JOIN job_checkpoints c USING(job_id) WHERE j.job_id=? AND j.state='running' AND j.attempts=? AND c.owner=? AND j.lease_until_ms>?",&[text(job["id"].as_str().unwrap_or("")),int(job["attempt"].as_i64().unwrap_or(-1)),text(job["owner"].as_str().unwrap_or("")),int(self.clock.now_ms())])?!=1{return Err(TimelineError::Denied("stale_job_lease".into()));}
            self.workflow_draft_put(id,step,&draft)?;drafts[step]=draft;
            self.db.execute("UPDATE jobs SET state='done',lease_until_ms=NULL,output_ref=?,updated_ms=? WHERE job_id=?",&[text(format!("draft/1:{id}")),int(self.clock.now_ms()),text(job["id"].as_str().unwrap_or(""))])?;Ok(drafts)
        })?;
        self.project_native_media()?;
        Ok(drafts)
    }
}

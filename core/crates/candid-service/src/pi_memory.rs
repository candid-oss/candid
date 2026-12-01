//! One private Pi memory attempt. The dispatcher supplies an authorized batch and a publication backend.
//! The App can request queue admission; only the core constructs the batch, backend and launch ticket.

use crate::{
    http::{HttpRequest, HttpResponse},
    local::Core,
    router::{bearer, lock, store_error},
};
use candid_store::{Result, SourcePolicy, TimelineError, TimelineStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

const PATH: &str = "/local/pi/memory/";
const TOKEN_PREFIX: &str = "pi-memory-";
const SKILL: &str = include_str!("../../../../agents/memory/skills/memory-organize/SKILL.md");
const LIMITS: &str = include_str!("../../../workflows/memory-runtime.json");
const TOOL_BYTES: usize = 18_000;
mod model;
mod production;

/// I1b supplies an authorized, revision-bound projection and owns all staging and publication semantics.
/// The service holds the store lock during these calls. Keep them local and do not acquire it again.
pub trait MemoryBackend: Send + Sync {
    /// Revalidate the lease, input revisions, references and granted destination against current access.
    fn validate(&self, store: &TimelineStore, grant: &MemoryGrant) -> Result<()>;
    /// Read the prepared batch, stage a permitted write or ask I1b to publish. A successful finish result
    /// is a committed receipt containing only publication IDs and counts. If publication is
    /// unavailable it must return an error.
    fn tool(
        &self,
        store: &TimelineStore,
        grant: &MemoryGrant,
        tool: MemoryTool,
        args: &Value,
    ) -> Result<Value>;
    /// Remove uncommitted staging for this exact attempt. Make cleanup idempotent for recovery.
    fn discard(&self, store: &TimelineStore, grant: &MemoryGrant) -> Result<()>;
    fn terminal(&self, store: &TimelineStore, grant: &MemoryGrant, _reason: &str) -> Result<()> {
        self.discard(store, grant)
    }
    fn account(&self, _store: &TimelineStore, _usage: &MemoryUsage) -> Result<()> {
        Ok(())
    }
    fn process_usage(
        &self,
        _store: &TimelineStore,
        _cpu: Option<i64>,
        _wall: Option<i64>,
    ) -> Result<()> {
        Ok(())
    }
    fn can_dispatch(&self) -> bool {
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryTool {
    MemoryBatch,
    Observe,
    Invalidate,
    ThreadUpsert,
    ThreadLink,
    ThreadMerge,
    ThreadSplit,
    EntryUpsert,
    FinishMemoryRun,
}

/// The dispatcher authorizes the actual destination. A loopback URL alone does not attest to on-device inference.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MemoryDestination {
    VerifiedOnDevice,
    AuthorizedRemote,
}

#[derive(Clone, Copy, Deserialize)]
pub struct MemoryBudget {
    pub model_calls: u64,
    pub tool_calls: u64,
    pub output_tokens: u64,
    pub request_bytes: usize,
    pub wall_seconds: u64,
}

impl Default for MemoryBudget {
    fn default() -> Self {
        let catalog: Value = serde_json::from_str(LIMITS).expect("bundled I2 workflow catalog");
        serde_json::from_value(catalog["memory_organize"]["ceilings"].clone())
            .expect("bundled I2 budgets")
    }
}

impl MemoryBudget {
    fn bounded(self) -> Self {
        let limit = Self::default();
        Self {
            model_calls: self.model_calls.min(limit.model_calls),
            tool_calls: self.tool_calls.min(limit.tool_calls),
            output_tokens: self.output_tokens.min(limit.output_tokens),
            request_bytes: self.request_bytes.min(limit.request_bytes),
            wall_seconds: self.wall_seconds.min(limit.wall_seconds),
        }
    }
}

/// Counters for the batch, including prior attempts. Missing provider output usage consumes its reservation.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryUsage {
    pub model_calls: u64,
    pub tool_calls: u64,
    pub output_tokens: u64,
    pub request_bytes: usize,
    pub unknown_model_calls: u64,
    pub core_cpu_ms: i64,
}

impl MemoryUsage {
    fn with_prior(self, prior: Self) -> Self {
        Self {
            model_calls: self.model_calls.max(prior.model_calls),
            tool_calls: self.tool_calls.max(prior.tool_calls),
            output_tokens: self.output_tokens.max(prior.output_tokens),
            request_bytes: self.request_bytes.max(prior.request_bytes),
            unknown_model_calls: self.unknown_model_calls.max(prior.unknown_model_calls),
            core_cpu_ms: self.core_cpu_ms.max(prior.core_cpu_ms),
        }
    }
}

#[derive(Clone)]
pub struct MemoryGrant {
    pub run_id: String,
    pub attempt: u64,
    pub input_revision: String,
    pub lease_expires_ms: i64,
    pub user_requested: bool,
    pub scheduled: bool,
    pub sources: Vec<String>,
    pub provider_id: String,
    pub model_id: String,
    pub base_url: String,
    pub destination: MemoryDestination,
    pub budget: MemoryBudget,
    pub prior_usage: MemoryUsage,
    pub tools: Vec<MemoryTool>,
}

struct Offer {
    ticket: String,
    grant: MemoryGrant,
    backend: Arc<dyn MemoryBackend>,
}

enum SchedulingPermit {
    Core { _lane: crate::workflows::Execution },
    Remote { _slot: crate::workflows::RemoteSlot },
}

impl SchedulingPermit {
    fn acquire(core: &Core, grant: &MemoryGrant) -> Result<Option<Self>> {
        use crate::workflows::{Execution, Lane, RemoteSlot};
        if !grant.scheduled {
            return Ok(None);
        }
        let permit = if grant.user_requested {
            Execution::acquire_within(&core.store, Lane::Interactive, Duration::from_millis(800))
                .map(|lane| Self::Core { _lane: lane })
        } else if grant.destination == MemoryDestination::VerifiedOnDevice {
            Execution::acquire_within(&core.store, Lane::Background, Duration::from_millis(800))
                .map(|lane| Self::Core { _lane: lane })
        } else {
            RemoteSlot::acquire().map(|slot| Self::Remote { _slot: slot })
        };
        permit.map(Some).ok_or_else(|| denied("waiting_model_slot"))
    }
}

struct Session {
    grant: MemoryGrant,
    backend: Arc<dyn MemoryBackend>,
    token: Option<String>,
    status: &'static str,
    receipt: Option<Value>,
    deadline: Instant,
    provider: Value,
    model: String,
    config: Value,
    source_policies: BTreeMap<String, SourcePolicy>,
    per_call_tokens: u64,
    provider_timeout_ms: u64,
    usage: MemoryUsage,
    in_flight: bool,
    permit: Option<SchedulingPermit>,
}

#[derive(Clone, Copy)]
struct AttemptUsage {
    attempt: u64,
    usage: MemoryUsage,
    finished: bool,
}

impl From<&Session> for AttemptUsage {
    fn from(run: &Session) -> Self {
        Self {
            attempt: run.grant.attempt,
            usage: run.usage,
            finished: run.status == "finished",
        }
    }
}

#[derive(Default)]
pub(crate) struct Runtime {
    offer: Option<Offer>,
    run: Option<Session>,
    history: BTreeMap<String, AttemptUsage>,
    starting: bool,
    closed: bool,
}

impl Runtime {
    fn prior(&self, run_id: &str) -> Option<AttemptUsage> {
        self.run
            .as_ref()
            .filter(|run| run.grant.run_id == run_id)
            .map(AttemptUsage::from)
            .or_else(|| self.history.get(run_id).copied())
    }
}

fn runtime(core: &Core) -> std::sync::MutexGuard<'_, Runtime> {
    core.pi_memory.lock().unwrap_or_else(|e| e.into_inner())
}

impl Core {
    /// Only the trusted dispatcher can offer a grant.
    pub fn offer_pi_memory(
        &self,
        grant: MemoryGrant,
        backend: Arc<dyn MemoryBackend>,
    ) -> Result<String> {
        if grant.run_id.is_empty()
            || grant.run_id.len() > 80
            || !grant
                .run_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b':' | b'.'))
            || grant.attempt == 0
            || grant.attempt > i64::MAX as u64
            || grant.input_revision.is_empty()
            || grant.sources.is_empty()
            || !grant.tools.contains(&MemoryTool::MemoryBatch)
            || !grant.tools.contains(&MemoryTool::FinishMemoryRun)
        {
            return Err(TimelineError::InvalidInput("记忆批次授权无效".into()));
        }
        let store = lock(&self.store);
        let mut runtime = runtime(self);
        if runtime.closed {
            return Err(denied("service_stopped"));
        }
        if runtime.starting {
            return Err(denied("agent_busy"));
        }
        if runtime
            .offer
            .as_ref()
            .is_some_and(|offer| offer.grant.lease_expires_ms > store.clock.now_ms())
        {
            return Err(denied("agent_busy"));
        }
        if runtime
            .run
            .as_ref()
            .is_some_and(|r| r.token.is_some() || r.in_flight)
        {
            return Err(denied("agent_busy"));
        }
        if runtime
            .prior(&grant.run_id)
            .is_some_and(|r| r.attempt >= grant.attempt || r.finished)
        {
            return Err(denied("stale_attempt"));
        }
        let ticket = candid_store::uuid_v4();
        runtime.offer = Some(Offer {
            ticket: ticket.clone(),
            grant,
            backend,
        });
        Ok(ticket)
    }
}

fn denied(code: &str) -> TimelineError {
    TimelineError::Denied(code.into())
}

fn policies(store: &TimelineStore, grant: &MemoryGrant) -> Result<BTreeMap<String, SourcePolicy>> {
    let allowed: BTreeMap<_, _> = store
        .sources()?
        .into_iter()
        .filter(|s| {
            s.status != "revoked"
                && s.policy.store_text
                && s.policy.agent_visible
                && grant.sources.contains(&s.source_id)
        })
        .map(|s| (s.source_id, s.policy))
        .collect();
    if grant.sources.iter().any(|id| !allowed.contains_key(id)) {
        return Err(denied("source_unavailable"));
    }
    if grant.destination == MemoryDestination::AuthorizedRemote {
        let approval = store.automation_config()?;
        if grant
            .sources
            .iter()
            .any(|id| !approval.remote_sources.contains(id))
        {
            return Err(denied("waiting_authorization"));
        }
    }
    Ok(allowed)
}

impl Session {
    fn remaining_ms(&self, store: &TimelineStore) -> u64 {
        let lease = self
            .grant
            .lease_expires_ms
            .saturating_sub(store.clock.now_ms())
            .max(0) as u64;
        let wall = self
            .deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        lease.min(wall)
    }

    fn validate(&self, store: &TimelineStore) -> Result<()> {
        if self.remaining_ms(store) == 0 {
            return Err(denied("timeout"));
        }
        if policies(store, &self.grant)? != self.source_policies
            || store.model_command(&json!({"action":"get"}))? != self.config
        {
            return Err(denied("source_or_configuration_changed"));
        }
        if self.provider["secret_ref"]
            .as_str()
            .is_some_and(|reference| crate::workflows::secret(reference).is_none())
        {
            return Err(denied("waiting_authorization"));
        }
        store.organization_allows(self.grant.user_requested)?;
        let cost = candid_store::power::resolve(
            candid_store::job_priority::job_cost("agent.skill"),
            Some(self.grant.destination == MemoryDestination::VerifiedOnDevice),
        );
        store.power_allows(cost, self.grant.user_requested)?;
        self.backend.validate(store, &self.grant)
    }

    fn end(&mut self, store: &TimelineStore, status: &'static str) {
        let was_live = self.token.take().is_some();
        self.status = status;
        if !self.in_flight {
            self.permit = None;
        }
        if was_live
            && status != "finished"
            && self.backend.terminal(store, &self.grant, status).is_err()
        {
            self.status = "cleanup_failed";
        }
    }

    fn state(&self, store: &TimelineStore) -> Value {
        let receipt = self.receipt.as_ref().filter(|_| {
            policies(store, &self.grant).is_ok_and(|current| current == self.source_policies)
        });
        json!({"run_id":self.grant.run_id,"attempt":self.grant.attempt,"state":self.status,
            "usage":self.usage,"in_flight":self.in_flight,"receipt":receipt})
    }
}

pub(crate) fn occupied(core: &Core) -> bool {
    let store = lock(&core.store);
    let mut runtime = runtime(core);
    if runtime.starting {
        return true;
    }
    if let Some(run) = runtime.run.as_mut().filter(|r| r.token.is_some()) {
        if run.remaining_ms(&store) == 0 {
            run.end(&store, "timeout");
        } else {
            return true;
        }
    }
    false
}

pub(crate) fn shutdown(core: &Core) {
    let store = lock(&core.store);
    let mut runtime = runtime(core);
    runtime.closed = true;
    runtime.offer = None;
    if let Some(run) = runtime.run.as_mut().filter(|r| r.token.is_some()) {
        run.end(&store, "cancelled");
    }
}

pub(crate) fn is_memory_token(token: &str) -> bool {
    token.starts_with(TOKEN_PREFIX)
}

fn ok(value: Value) -> HttpResponse {
    HttpResponse {
        status: 200,
        body: serde_json::to_vec(&value).expect("JSON value to bytes"),
    }
}

fn unauthorized() -> HttpResponse {
    HttpResponse::error(401, "unauthorized", "本次记忆运行的令牌无效。")
}

pub(crate) fn route(core: &Core, req: &HttpRequest) -> Option<HttpResponse> {
    let path = req.path.split('?').next().unwrap_or("");
    let token = bearer(req);
    let action = if let Some(action) = path.strip_prefix(PATH) {
        action
    } else if is_memory_token(&token) && path == "/local/pi/model" {
        "model"
    } else if is_memory_token(&token) {
        return Some(unauthorized());
    } else {
        return None;
    };
    if req.method != "POST" {
        return Some(HttpResponse::error(405, "method", "请使用 POST。"));
    }
    let body: Value = match serde_json::from_slice(&req.body) {
        Ok(v) => v,
        Err(_) => return Some(HttpResponse::error(400, "json", "请求无效。")),
    };
    Some(match action {
        "claim" if token.is_empty() => production::claim(core, &body),
        "start" if token.is_empty() => start(core, &body),
        "status" | "stop" if token.is_empty() => status(core, &body, action == "stop"),
        "model" => model::invoke(core, &token, &body, req.body.len()),
        action if action.starts_with("tool/") => {
            tool(core, &token, &action[5..], &body, req.body.len())
        }
        _ => unauthorized(),
    })
}

fn start(core: &Core, body: &Value) -> HttpResponse {
    let _start = crate::pi::start_lock();
    if crate::pi::occupied() || occupied(core) {
        return store_error(&denied("agent_busy"));
    }
    let store = lock(&core.store);
    let mut runtime = runtime(core);
    if !runtime
        .offer
        .as_ref()
        .is_some_and(|o| body["ticket"].as_str() == Some(o.ticket.as_str()))
    {
        return unauthorized();
    }
    if runtime.run.as_ref().is_some_and(|r| r.in_flight) {
        return store_error(&denied("agent_busy"));
    }
    let Offer {
        mut grant, backend, ..
    } = runtime.offer.take().unwrap();
    grant.budget = grant.budget.bounded();
    runtime.starting = true;
    drop(runtime);
    drop(store);
    let permit = SchedulingPermit::acquire(core, &grant);
    let store = lock(&core.store);
    let mut runtime = self::runtime(core);
    runtime.starting = false;
    let result = (|| -> Result<Session> {
        if runtime.closed {
            return Err(denied("service_stopped"));
        }
        let permit = permit?;
        let config = store.model_command(&json!({"action":"get"}))?;
        let assignment = config["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["role"] == "summary" && a["model"].is_object())
            .ok_or_else(|| denied("waiting_model"))?;
        let model = assignment["model"]["model_id"]
            .as_str()
            .ok_or_else(|| denied("waiting_model"))?
            .to_owned();
        if assignment["model"]["provider_id"] != grant.provider_id || model != grant.model_id {
            return Err(denied("model_configuration_changed"));
        }
        let provider = config["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["provider_id"] == grant.provider_id && p["enabled"] == true)
            .ok_or_else(|| denied("waiting_model"))?
            .clone();
        if provider["base_url"] != grant.base_url {
            return Err(denied("model_configuration_changed"));
        }
        if !matches!(provider["api"].as_str(), Some("openai-chat" | "ollama")) {
            return Err(denied("unsupported_model_api"));
        }
        let url = provider["base_url"]
            .as_str()
            .and_then(|s| reqwest::Url::parse(s).ok())
            .ok_or_else(|| denied("waiting_destination"))?;
        let loopback = url
            .host_str()
            .is_some_and(|h| matches!(h, "localhost" | "127.0.0.1" | "[::1]"));
        let good_destination = match grant.destination {
            MemoryDestination::VerifiedOnDevice => {
                provider["destination"] == "on_device"
                    && loopback
                    && matches!(url.scheme(), "http" | "https")
            }
            MemoryDestination::AuthorizedRemote => {
                !loopback
                    && url.host_str().is_some()
                    && url.scheme() == "https"
                    && matches!(
                        provider["destination"].as_str(),
                        Some("remote" | "cloud" | "self_hosted")
                    )
            }
        };
        if !good_destination
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(denied("waiting_destination"));
        }
        let source_policies = policies(&store, &grant)?;
        let per_call_tokens = assignment["limits_json"]["max_output_tokens"]
            .as_u64()
            .unwrap_or(4096)
            .min(16_384);
        let provider_timeout_ms = assignment["limits_json"]["timeout_ms"]
            .as_u64()
            .unwrap_or(120_000);
        let deadline = Instant::now() + Duration::from_secs(grant.budget.wall_seconds);
        let mut usage = grant.prior_usage;
        if let Some(prior) = runtime.prior(&grant.run_id) {
            usage = usage.with_prior(prior.usage);
        }
        if usage.model_calls >= grant.budget.model_calls
            || usage.tool_calls >= grant.budget.tool_calls
            || usage.output_tokens >= grant.budget.output_tokens
            || usage.request_bytes >= grant.budget.request_bytes
            || per_call_tokens == 0
            || provider_timeout_ms == 0
        {
            return Err(denied("budget_exhausted"));
        }
        let session = Session {
            grant: grant.clone(),
            backend: backend.clone(),
            token: Some(format!("{TOKEN_PREFIX}{}", candid_store::uuid_v4())),
            status: "running",
            receipt: None,
            deadline,
            provider,
            model,
            config,
            source_policies,
            per_call_tokens,
            provider_timeout_ms,
            usage,
            in_flight: false,
            permit,
        };
        session.validate(&store)?;
        Ok(session)
    })();
    let run = match result {
        Ok(r) => r,
        Err(e) => {
            let why = if e.code() == "waiting_model_slot" {
                "waiting_model_slot"
            } else {
                "invalidated"
            };
            let _ = backend.terminal(&store, &grant, why);
            return store_error(&e);
        }
    };
    let skill = SKILL
        .splitn(3, "---\n")
        .nth(2)
        .expect("bundled skill front matter");
    let prompt = format!("{skill}\n运行编号 {}，尝试号 {}。先调用 pv_memory_batch 读取本次获准资料；工具名使用 pv_ 前缀。", run.grant.run_id, run.grant.attempt);
    let answer = ok(
        json!({"run_id":run.grant.run_id,"client_id":"candid-pi-memory","token":run.token,
        "model":{"provider_id":run.grant.provider_id,"model_id":run.model,"destination":run.provider["destination"],"role":"summary"},
        "tools":run.grant.tools,"writes":[],"memory":{"attempt":run.grant.attempt,"timeout_ms":run.remaining_ms(&store),"background":!run.grant.user_requested,"prompt":prompt}}),
    );
    if let Some(previous) = runtime.run.replace(run) {
        runtime
            .history
            .insert(previous.grant.run_id.clone(), AttemptUsage::from(&previous));
    }
    answer
}

fn announce(core: &Core) {
    core.wake_background();
    core.feed.announce("pi_memory");
}

fn revalidate(run: &mut Session, store: &TimelineStore) -> Result<()> {
    if let Err(e) = run.validate(store) {
        run.end(
            store,
            if e.code() == "timeout" {
                "timeout"
            } else {
                "invalidated"
            },
        );
        return Err(e);
    }
    Ok(())
}

fn status(core: &Core, body: &Value, stop: bool) -> HttpResponse {
    let store = lock(&core.store);
    let mut runtime = runtime(core);
    let Some(run) = runtime
        .run
        .as_mut()
        .filter(|r| body["run_id"] == r.grant.run_id && body["attempt"] == r.grant.attempt)
    else {
        return HttpResponse::error(404, "run_not_found", "没有这个记忆运行。");
    };
    let was_running = run.token.is_some();
    if was_running {
        if stop {
            let reason = match body["reason"].as_str() {
                Some("timeout") => "timeout",
                Some("missing_completion") => "missing_completion",
                Some("process_failed") => "process_failed",
                Some("core_unavailable") => "core_unavailable",
                _ => "cancelled",
            };
            run.end(&store, reason);
        } else {
            let _ = revalidate(run, &store);
        }
    }
    if stop {
        let cpu = body["cpu_ms"]
            .as_i64()
            .filter(|ms| (0..=10_000_000).contains(ms));
        let wall = body["wall_ms"]
            .as_i64()
            .filter(|ms| (0..=180_000).contains(ms));
        if let Err(error) = run.backend.process_usage(&store, cpu, wall) {
            return store_error(&error);
        }
    }
    let changed = was_running && run.token.is_none();
    let reply = ok(run.state(&store));
    drop(runtime);
    drop(store);
    if changed {
        announce(core);
    }
    reply
}

fn permitted_run<'a>(runtime: &'a mut Runtime, token: &str) -> Option<&'a mut Session> {
    runtime
        .run
        .as_mut()
        .filter(|r| r.token.as_deref() == Some(token))
}

fn limit(code: &str) -> HttpResponse {
    HttpResponse::error(429, "budget_exhausted", code)
}

fn tool(core: &Core, token: &str, name: &str, args: &Value, bytes: usize) -> HttpResponse {
    let store = lock(&core.store);
    let mut runtime = runtime(core);
    let Some(run) = permitted_run(&mut runtime, token) else {
        return unauthorized();
    };
    let response = (|| {
        if let Err(e) = revalidate(run, &store) {
            return store_error(&e);
        }
        if run.usage.tool_calls >= run.grant.budget.tool_calls {
            run.end(&store, "budget_exhausted");
            return limit("本批工具次数已用完。");
        }
        run.usage.tool_calls += 1;
        if let Err(e) = run.backend.account(&store, &run.usage) {
            run.end(&store, "accounting_failed");
            return store_error(&e);
        }
        let target = serde_json::from_value::<MemoryTool>(json!(name))
            .ok()
            .filter(|t| run.grant.tools.contains(t));
        let Some(target) = target else {
            return HttpResponse::error(403, "tool_not_permitted", "此工具不在本批范围内。");
        };
        if bytes > TOOL_BYTES {
            return HttpResponse::error(413, "too_large", "本次工具参数过长。");
        }
        if target == MemoryTool::MemoryBatch && !args.as_object().is_some_and(|v| v.is_empty()) {
            return HttpResponse::error(400, "invalid_input", "本批读取不接受范围参数。");
        }
        if target == MemoryTool::FinishMemoryRun
            && (args["run_id"] != run.grant.run_id
                || args["attempt"] != run.grant.attempt
                || !args
                    .get("change_note")
                    .is_some_and(|v| v.is_null() || v.is_string())
                || !args.as_object().is_some_and(|v| v.len() == 3))
        {
            return HttpResponse::error(403, "stale_attempt", "完成请求与本批授权不匹配。");
        }
        if target == MemoryTool::FinishMemoryRun && run.in_flight {
            return HttpResponse::error(409, "call_in_flight", "请等模型调用结算后再完成。");
        }
        let cpu = crate::scheduling::thread_cpu_ms();
        let output = run.backend.tool(&store, &run.grant, target, args);
        run.usage.core_cpu_ms += (crate::scheduling::thread_cpu_ms() - cpu).max(0);
        let accounted = run.backend.account(&store, &run.usage);
        let output = match output {
            Ok(value) => value,
            Err(e) => return store_error(&e),
        };
        if let Err(error) = accounted {
            if target == MemoryTool::FinishMemoryRun {
                run.receipt = Some(output);
                run.end(&store, "finished");
            } else {
                run.end(&store, "accounting_failed");
            }
            return store_error(&error);
        }
        if target == MemoryTool::FinishMemoryRun {
            run.receipt = Some(output.clone());
            run.end(&store, "finished");
        }
        let reply = ok(output);
        if reply.body.len() > TOOL_BYTES {
            return HttpResponse::error(413, "too_large", "本次工具结果过长。");
        }
        reply
    })();
    let ended = run.token.is_none();
    drop(runtime);
    drop(store);
    if ended {
        announce(core);
    }
    response
}

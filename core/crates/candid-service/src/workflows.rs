//! One serial consumer of the existing jobs queue. HTTP never holds the shared store mutex.
use crate::router::{lock, SharedStore};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
/// Model calls run in two lanes that never wait for each other. The interactive lane (`complete()`, compose,
/// Pi) is for something a person is waiting on; the background lane is the serial job worker.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Lane {
    Interactive,
    Background,
}
type ExecutionKey = (usize, Lane);
static EXECUTIONS: OnceLock<(Mutex<std::collections::HashSet<ExecutionKey>>, std::sync::Condvar)> = OnceLock::new();
pub(crate) struct Execution(ExecutionKey);
impl Execution {
    fn key(store: &SharedStore, lane: Lane) -> ExecutionKey {
        (std::sync::Arc::as_ptr(store) as usize, lane)
    }

    pub(crate) fn acquire(store: &SharedStore, lane: Lane) -> Option<Self> {
        let key = Self::key(store, lane);
        let (active, _) = EXECUTIONS.get_or_init(Default::default);
        let acquired = active.lock().unwrap().insert(key);
        if acquired { Some(Self(key)) } else { None }
    }
}
impl Drop for Execution {
    fn drop(&mut self) {
        let (active, released) = EXECUTIONS.get_or_init(Default::default);
        active.lock().unwrap().remove(&self.0);
        released.notify_all();
    }
}
static SECRETS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
static AUTHORIZATION_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn authorize(v: &Value) {
    let mut secrets = SECRETS.get_or_init(Default::default).lock().unwrap();
    secrets.clear();
    if let Some(values) = v["secrets"].as_object() {
        for (k, v) in values {
            if let Some(s) = v.as_str() {
                secrets.insert(k.clone(), s.into());
            }
        }
    }
    AUTHORIZATION_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}
/// Moves whenever model secrets are (re)authorized: jobs waiting for authorization are checked again.
pub(crate) fn authorization_revision() -> u64 {
    AUTHORIZATION_REVISION.load(std::sync::atomic::Ordering::Relaxed)
}
pub(crate) fn secret(reference: &str) -> Option<String> {
    SECRETS.get_or_init(Default::default).lock().unwrap().get(reference).cloned()
}
struct Completion {
    text: String,
    usage: Value,
    finish_reason: Option<String>,
    served_model: Option<String>,
}

fn execute_http(r: &Value) -> Result<Completion, String> {
    let p = &r["provider"];
    let raw = p["base_url"]
        .as_str()
        .ok_or("waiting_model")?
        .trim_end_matches('/');
    let ollama = if p["api"] == "ollama" && !raw.ends_with("/v1") {
        format!("{raw}/v1")
    } else {
        raw.into()
    };
    let base = ollama.as_str();
    let anthropic = p["api"] == "anthropic-messages";
    let url = match p["api"].as_str() {
        Some("openai-chat" | "ollama") => format!("{base}/chat/completions"),
        Some("anthropic-messages") => format!("{}/v1/messages", base.trim_end_matches("/v1")),
        _ => return Err("unsupported_model_api".into()),
    };
    let timeout = r["assignment"]["limits_json"]["timeout_ms"]
        .as_u64()
        .unwrap_or(120000)
        .clamp(50, 120000);
    let mut builder = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(timeout))
        .redirect(reqwest::redirect::Policy::none());
    let env = std::env::vars().collect();
    let mode = crate::proxy::ProxyMode::current(&env);
    let route = crate::proxy::route_for(mode, &url);
    let proxy = match route {
        crate::proxy::Route::Direct => None,
        crate::proxy::Route::Http { host, port } => Some(format!("http://{host}:{port}")),
        crate::proxy::Route::Socks { host, port } => Some(format!("socks5h://{host}:{port}")),
    };
    if let Some(proxy) = proxy {
        builder = builder.proxy(reqwest::Proxy::all(&proxy).map_err(|_| "proxy_configuration")?);
    }
    let client = builder.build().map_err(|_| "transport")?;
    let mut req = client.post(url);
    if let Some(reference) = p["secret_ref"].as_str() {
        let secret = SECRETS
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .get(reference)
            .cloned()
            .ok_or("waiting_authorization")?;
        req = if anthropic {
            req.header("x-api-key", secret)
        } else {
            req.bearer_auth(secret)
        };
    }
    if let Some(headers) = p["headers_json"].as_object() {
        for (k, v) in headers {
            if let Some(s) = v.as_str() {
                req = req.header(k, s);
            }
        }
    }
    {
        let mut messages=r.get("messages").filter(|v|!v.is_null()).cloned().unwrap_or(json!([{"role":"system","content":r["prompt"]},{"role":"user","content":r["content"]}]));
        // Each step states what its answer needs (`max_tokens`); a role limit only lowers it. A fixed 1024 default
        // cut multi-frame chat JSON short, and a thinking model spends part of the budget before it answers.
        let cap = candid_store::TimelineStore::workflow_output_cap(r);
        let mut body = json!({"model":r["assignment"]["model"]["model_id"],"messages":messages,"max_tokens":cap,"temperature":r["temperature"].as_f64().unwrap_or(0.0)});
        if anthropic {
            let mut systems = Vec::new();
            let mut converted = Vec::new();
            for m in messages.as_array_mut().ok_or("invalid_messages")? {
                if m["role"] == "system" {
                    systems.push(message_text(&m["content"]));
                    continue;
                }
                let mut content = Vec::new();
                if let Some(parts) = m["content"].as_array() {
                    for part in parts {
                        if part["type"] == "text" {
                            content.push(part.clone());
                        } else if let Some(url) = part["image_url"]["url"].as_str() {
                            let (head, data) = url.split_once(',').ok_or("invalid_image")?;
                            let media = head
                                .strip_prefix("data:")
                                .and_then(|s| s.strip_suffix(";base64"))
                                .ok_or("invalid_image")?;
                            content.push(json!({"type":"image","source":{"type":"base64","media_type":media,"data":data}}));
                        }
                    }
                } else {
                    content.push(json!({"type":"text","text":m["content"]}));
                }
                converted.push(json!({"role":m["role"],"content":content}));
            }
            body["system"] = json!(systems.join("\n\n"));
            body["messages"] = json!(converted);
            req = req.header("anthropic-version", "2023-06-01");
        } else {
            if r["response_schema"].is_object() {
                body["response_format"] = json!({"type":"json_schema","json_schema":{"name":"candid_screen_summary","strict":true,"schema":r["response_schema"]}});
            } else if r["json_mode"] == true {
                body["response_format"] = json!({"type":"json_object"});
            }
            if base.starts_with("https://api.openai.com") {
                body.as_object_mut().unwrap().remove("max_tokens");
                body["max_completion_tokens"] = json!(cap);
            }
        }
        req = req.json(&body);
    }
    let response = req
        .send()
        .map_err(|e| {
            if e.is_connect() && !e.is_timeout() { "offline" }
            else if e.is_timeout() { "timeout" }
            else if e.is_builder() { "invalid_model_request" }
            else { "transport" }
        })?;
    if !response.status().is_success() {
        return Err(format!("http_{}", response.status().as_u16()));
    }
    let bytes = std::io::Read::take(response, 4 * 1024 * 1024 + 1);
    use std::io::Read;
    let mut b = Vec::new();
    let mut bytes = bytes;
    bytes.read_to_end(&mut b).map_err(|_| "response_read")?;
    if b.len() > 4 * 1024 * 1024 {
        return Err("output_limit".into());
    }
    let v: Value = serde_json::from_slice(&b).map_err(|_| "bad_json")?;
    let (text, usage, finish_reason) = if anthropic {
        let text = v["content"]
            .as_array()
            .ok_or("invalid_output")?
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("");
        (
            text,
            json!({"prompt_tokens":v["usage"]["input_tokens"],"completion_tokens":v["usage"]["output_tokens"],"cache_read_tokens":v["usage"]["cache_read_input_tokens"],"cache_write_tokens":v["usage"]["cache_creation_input_tokens"]}),
            v["stop_reason"].as_str(),
        )
    } else {
        let text = v["choices"][0]["message"]["content"]
            .as_str()
            .ok_or("invalid_output")?;
        (text.into(), v["usage"].clone(), v["choices"][0]["finish_reason"].as_str())
    };
    Ok(Completion {
        text,
        usage,
        finish_reason: finish_reason.map(str::to_owned),
        served_model: v["model"].as_str().map(str::to_owned),
    })
}
/// One full pass without any gating: voice cleanup, every scan, then at most one job. Tests drive the worker with it;
/// the service runs [`crate::background::Background`], which only runs what changed or came due.
pub fn tick(store: &SharedStore, on_start: &dyn Fn()) {
    let Some(_execution) = Execution::acquire(store, Lane::Background) else {
        return;
    };
    crate::voiceprints::reconcile(store);
    {
        let s = lock(store);
        for scan in candid_store::background::SCANS {
            if (scan.run)(&s).is_ok_and(|v| v["changed"] == true) {
                on_start();
            }
        }
    }
    run_queue(store, on_start);
}

/// What one look at the job queue found.
#[derive(Default)]
pub(crate) struct QueueOutcome {
    /// A job was claimed and run (its result is stored).
    pub ran: bool,
    /// Some kind hit its daily limit or budget: it waits for the next UTC day.
    pub budget_blocked: bool,
    /// The global amount limit uses the library's local day.
    pub global_budget_blocked: bool,
    pub next_retry_ms: Option<i64>,
}

/// Prepares due jobs in priority order and runs the first runnable one. The caller holds the background lane.
pub(crate) fn run_queue(store: &SharedStore, on_start: &dyn Fn()) -> QueueOutcome {
    let mut outcome = QueueOutcome::default();
    let request = {
        let s = lock(store);
        // Kinds that hit their daily limit this round; their remaining jobs are skipped without preparing.
        let mut blocked: std::collections::HashSet<String> = Default::default();
        // A fixed job kind selects one model route under this store lock. Once that route needs an
        // unavailable remote slot, avoid preparing the rest of that kind while looking for local work.
        let mut remote_blocked = std::collections::HashSet::new();
        let mut held_groups = std::collections::HashSet::new();
        let queue = match s.pending_job_queue() {
            Ok(v) => v,
            Err(_) => return outcome,
        };
        let mut prepared = None;
        for (id, kind, _) in queue {
            let kind = kind.as_str();
            if blocked.contains(kind) {
                let _ = s.workflow_wait(&id, "waiting_feature_budget");
                continue;
            }
            if remote_blocked.contains(kind) {
                continue;
            }
            let Ok(j) = s.job_command(&json!({"action":"get","id":id})) else { continue };
            let j = &j;
            if j["state"] == "running" {
                if j["lease_until_ms"].as_i64().unwrap_or(i64::MAX) <= s.clock.now_ms() {
                    let _ = s.workflow_invalidate(&id, "interrupted_unknown_charge");
                }
                continue;
            }
            if j["state"] != "queued" {
                continue;
            }
            let group = order_key(&s, j);
            if group.as_ref().is_some_and(|key| {
                held_groups.contains(key) || ORDERED_IN_FLIGHT.get_or_init(Default::default).lock().unwrap().contains(key)
            }) {
                continue;
            }
            // "About Me" shares an execution slot, but a block waiting for its own source's
            // consent does not prevent another authorized block from being processed.
            let ordered = group.as_ref().filter(|_| kind != "memory.organize");
            // Check route/permissions before claiming. Waiting remains explicitly queued with a reason.
            match s.workflow_prepare(j).and_then(|r| {
                s.workflow_spending_check(&r)?;
                Ok(r)
            }) {
                Ok(r) => {
                    if let Some(reference) = r["provider"]["secret_ref"].as_str() {
                        if !SECRETS
                            .get_or_init(Default::default)
                            .lock()
                            .unwrap()
                            .contains_key(reference)
                        {
                            let _ = s.workflow_wait(
                                j["id"].as_str().unwrap_or(""),
                                "waiting_authorization",
                            );
                            held_groups.extend(ordered.cloned());
                            continue;
                        }
                    }
                    let retry = s.workflow_route_retry(&r["provider"]).unwrap_or_default();
                    if let Some(until) = retry["until_ms"].as_i64().filter(|until| *until > s.clock.now_ms()) {
                        let _ = s.workflow_wait(&id, retry["reason"].as_str().unwrap_or("waiting_model_offline"));
                        outcome.next_retry_ms = Some(outcome.next_retry_ms.map_or(until, |other| other.min(until)));
                        held_groups.extend(ordered.cloned());
                        continue;
                    }
                    // Reserve only for remote work, and before claiming to respect the limit shared with Pi.
                    let permit = if runs_remote(&r) {
                        let Some(permit) = RemoteSlot::acquire() else {
                            remote_blocked.insert(kind.to_string());
                            held_groups.extend(ordered.cloned());
                            continue;
                        };
                        Some(permit)
                    } else {
                        None
                    };
                    let Ok(claimed) = s.job_command(&json!({"action":"claim","id":j["id"],"kind":kind,"owner":"fixed-workflow/1","lease_ms":180000})) else {
                        held_groups.extend(ordered.cloned());
                        continue;
                    };
                    if claimed.is_null() { continue; }
                    let mut r = r;
                    if retry.is_object() {
                        let _ = s.workflow_probe_route(&r["provider"], claimed["lease_until_ms"].as_i64().unwrap(), retry);
                        r["retry_probe"] = json!(true);
                    }
                    r["job"] = claimed;
                    prepared = Some((r, group, permit));
                    break;
                }
                Err(e) => {
                    let reason = e.message();
                    if reason.contains("waiting_global_budget") {
                        outcome.global_budget_blocked = true;
                    } else if reason.contains("waiting_budget") || reason.contains("waiting_feature_budget") {
                        outcome.budget_blocked = true;
                    }
                    if reason.contains("waiting_feature_budget") {
                        blocked.insert(kind.to_string());
                    }
                    if reason.contains("waiting_") {
                        log_waiting(kind, reason.split('：').next_back().unwrap_or(&reason));
                        let _ = s.workflow_wait(
                            j["id"].as_str().unwrap_or(""),
                            reason.split('：').next_back().unwrap_or(&reason),
                        );
                        held_groups.extend(ordered.cloned());
                    } else if matches!(e, candid_store::TimelineError::Database(_) | candid_store::TimelineError::Io(_)) {
                        log_waiting(kind, "waiting_store");
                        let _ = s.workflow_wait(&id, "waiting_store");
                        let deadline = s.clock.now_ms() + candid_store::background::RETRY_FAILED_MS;
                        outcome.next_retry_ms = Some(outcome.next_retry_ms.map_or(deadline, |other| other.min(deadline)));
                        held_groups.extend(ordered.cloned());
                    } else {
                        eprintln!("任务：{kind} 作废 {}", code_only(&reason));
                        let _ = s.workflow_invalidate(&id, &reason);
                    }
                }
            }
        }
        prepared
    };
    let Some((r, group, permit)) = request else { return outcome };
    outcome.ran = true;
    if let Some(permit) = permit {
        spawn_remote(store, r, group, on_start, permit);
    } else {
        run_job(store, r, on_start, || {});
    }
    outcome
}

/// Background jobs whose model is remote run on their own threads, this many at once: they spend no power on this
/// Mac, so only the provider's rate limit argues for waiting. Jobs on a model on this Mac (loopback) and recordings
/// (the local voice service) stay one at a time on the worker thread. See docs/specs/models.md#lanes.
pub const REMOTE_PARALLEL: usize = 4;
static REMOTE_IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The remote limit in effect: `REMOTE_PARALLEL`, unless `CANDID_REMOTE_PARALLEL` (1–32) raises or lowers it. Runs on
/// copies of a library (smoke runs, candid-lab, cold-start trials) set it so a trial against a cloud model does not
/// queue for hours; the app does not set it.
pub fn remote_parallel() -> usize {
    static LIMIT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        std::env::var("CANDID_REMOTE_PARALLEL").ok().and_then(|v| v.trim().parse().ok())
            .map_or(REMOTE_PARALLEL, |n: usize| n.clamp(1, 32))
    })
}

pub(crate) struct RemoteSlot;
impl RemoteSlot {
    pub(crate) fn acquire() -> Option<Self> {
        use std::sync::atomic::Ordering::SeqCst;
        let limit = remote_parallel();
        REMOTE_IN_FLIGHT.fetch_update(SeqCst, SeqCst, |running| {
            (running < limit).then_some(running + 1)
        }).ok().map(|_| Self)
    }
}
impl Drop for RemoteSlot {
    fn drop(&mut self) {
        let (count, signal) = REMOTE_DONE.get_or_init(Default::default);
        let mut done = count.lock().unwrap();
        REMOTE_IN_FLIGHT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        *done += 1;
        signal.notify_all();
    }
}

/// Remote background jobs currently running on their own threads.
pub fn remote_in_flight() -> usize {
    REMOTE_IN_FLIGHT.load(std::sync::atomic::Ordering::SeqCst)
}

/// Signalled whenever a remote job finishes.
static REMOTE_DONE: OnceLock<(Mutex<u64>, std::sync::Condvar)> = OnceLock::new();

/// Blocks until some remote job finishes, if any is running (drivers outside the service, e.g. the lab, call it
/// instead of polling). Returns at once when none is running.
pub fn wait_remote_job() {
    let (count, signal) = REMOTE_DONE.get_or_init(Default::default);
    let mut done = count.lock().unwrap();
    let seen = *done;
    while remote_in_flight() > 0 && *done == seen {
        done = signal.wait(done).unwrap();
    }
}

fn runs_remote(r: &Value) -> bool {
    r["recording"] != true
        && r["speech"] != true
        && r["provider"]["base_url"].as_str().is_some_and(|u| !u.is_empty() && !candid_store::is_loopback(u))
}

/// Windows and conversations with a remote job running; see [`order_key`].
static ORDERED_IN_FLIGHT: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();

/// What a job's result is appended to in order: the window of a screenshot excerpt (app and title of its first
/// frame), the conversation of an item extraction. Two jobs with the same key never run at the same time.
fn order_key(s: &candid_store::TimelineStore, job: &Value) -> Option<String> {
    match job["kind"].as_str()? {
        "screen.excerpt" => s.excerpt_window(job["input_ref"].as_str()?).ok().flatten(),
        "items.extract" => Some(format!("items\u{1}{}", job["input_ref"].as_str()?)),
        // One understanding batch at a time: every batch rewrites the same four entries.
        "memory.organize" => Some("memory\u{1}".into()),
        _ => None,
    }
}

fn spawn_remote(store: &SharedStore, r: Value, key: Option<String>, on_start: &dyn Fn(), permit: RemoteSlot) {
    struct Slot { order_key: Option<String>, _permit: RemoteSlot }
    impl Drop for Slot {
        fn drop(&mut self) {
            if let Some(key) = &self.order_key {
                ORDERED_IN_FLIGHT.get_or_init(Default::default).lock().unwrap().remove(key);
            }
        }
    }
    on_start();
    if let Some(k) = &key {
        ORDERED_IN_FLIGHT.get_or_init(Default::default).lock().unwrap().insert(k.clone());
    }
    let slot = std::sync::Arc::new(Slot { order_key: key, _permit: permit });
    let worker_slot = slot.clone();
    let (thread_store, job) = (store.clone(), r.clone());
    let spawned = std::thread::Builder::new().name("candid-remote-job".into()).spawn(move || {
        crate::scheduling::background();
        run_job(&thread_store, job, &|| {}, || drop(worker_slot));
    });
    if spawned.is_err() {
        run_job(store, r, &|| {}, || drop(slot));
    }
}

fn run_job(store: &SharedStore, r: Value, on_start: &dyn Fn(), release_slot: impl FnOnce()) {
    let retention = r["job"]["kind"] == candid_store::retention::RETENTION_JOB;
    if !retention { on_start(); }
    let started = Instant::now();
    // The ledger: this thread's CPU while the job runs, plus what the voice service reports for itself.
    let cpu_started = crate::scheduling::thread_cpu_ms();
    VOICE_CPU_MS.with(|c| c.set(0));
    let power_state = lock(store).power_state_now().unwrap_or("unknown");
    let recording = r["recording"] == true;
    let result = if retention {
        let counts = crate::retention::run(store);
        on_start();
        counts
    } else if recording {
        crate::speech::recording_job(store, &r)
    } else {
        execute_workflow(store, &r)
    };
    let unused_refs=result.as_ref().ok().map(|o|o["voice_refs"].clone());
    // CPU seconds the model service reported for this job's calls (`cpu_seconds`), passed on with the result.
    let model_cpu = result.as_ref().ok().and_then(|o| o["cpu_seconds"].as_f64());
    if let Ok(output) = &result { note_voice_cpu(output); }
    let s = lock(store);
    let job = &r["job"];
    let _accounted = Accounting { store: &s, job: job["id"].as_str().unwrap_or(""), cpu_started, started, power_state };
    let error = match result {
        Ok(output) => if retention {
            s.job_command(&json!({"action":"finish","id":job["id"],"owner":job["owner"],"attempt":job["attempt"],"output_ref":output.to_string()}))
        } else if recording {
            s.recording_complete(&r, &output)
        } else {
            s.media_command(&json!({"action":"result","format":"candid-workflow-result/1","request":r,"output":output}))
        }.err().map(|e|e.message()),
        Err(e) => Some(e),
    };
    let kind = job["kind"].as_str().unwrap_or("?");
    let ms = started.elapsed().as_millis();
    if error.is_none() {
        match model_cpu {
            Some(cpu) => eprintln!("任务：{kind} 完成 {ms}ms，模型 CPU {cpu:.1}s"),
            None => eprintln!("任务：{kind} 完成 {ms}ms"),
        }
    }
    if let Some(code) = error {
        if recording {if let Some(refs)=unused_refs {let _=s.discard_recording_speaker_refs(&refs);}}
        let _ = s.screen_request_rejected(&r, &code);
        let code_value = code.split('：').next_back().unwrap_or(&code);
        // A built-in server that stopped answering is retried later like any model offline.
        let transport = if recording && code_value == "speech_offline" { "offline" } else { code_value };
        let route_wait = crate::retry::waiting_reason(transport);
        if let Some(reason) = route_wait {
            let _ = s.workflow_route_failed(&r["provider"], reason, r["retry_probe"] == true);
        } else if r["retry_probe"] == true {
            let _ = s.workflow_route_recovered(&r["provider"]);
        }
        if let Some(reason) = route_wait.or_else(|| code_value.starts_with("waiting_").then_some(code_value)) {
            log_waiting(kind, reason);
            let _ = s.job_command(&json!({"action":"retry","id":job["id"],"owner":job["owner"],"attempt":job["attempt"],"error_code":reason}));
        } else {
            eprintln!("任务：{kind} 失败 {} {ms}ms", code_only(&code));
            let _ = s.job_command(&json!({"action":"finish","id":job["id"],"owner":job["owner"],"attempt":job["attempt"],"error_code":code}));
        }
    } else if r["retry_probe"] == true {
        let _ = s.workflow_route_recovered(&r["provider"]);
    }
    // The job writes wake the queue. Make the remote slot available before it can reacquire the store.
    release_slot();
}

thread_local! {
    /// CPU the voice service reported (`cpu_seconds`) for the job this thread runs, in milliseconds.
    static VOICE_CPU_MS: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

/// Adds a voice service result's own `cpu_seconds` (top level of the output or of the usage) to the running job's
/// ledger. Missing fields are ignored. Call it for every voice service answer a background job receives.
pub(crate) fn note_voice_cpu(output: &Value) {
    if let Some(seconds) = output["cpu_seconds"].as_f64().filter(|s| s.is_finite() && *s >= 0.0) {
        VOICE_CPU_MS.with(|c| c.set(c.get() + (seconds * 1000.0).round() as i64));
    }
}

/// Writes one run's cost onto its job when the run ends, whatever the outcome; then, at most once an hour and only
/// when the worker is doing something anyway, a count-only summary line for `core.log`.
struct Accounting<'a> {
    store: &'a candid_store::TimelineStore,
    job: &'a str,
    cpu_started: i64,
    started: Instant,
    power_state: &'static str,
}
impl Drop for Accounting<'_> {
    fn drop(&mut self) {
        let cpu = crate::scheduling::thread_cpu_ms() - self.cpu_started + VOICE_CPU_MS.with(|c| c.replace(0));
        let _ = self.store.job_account(self.job, cpu, self.started.elapsed().as_millis() as i64, self.power_state);
        hourly_summary(self.store);
    }
}

fn hourly_summary(store: &candid_store::TimelineStore) {
    static LAST: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MIN);
    let now = store.clock.now_ms();
    let hour = now.div_euclid(3_600_000);
    let last = LAST.swap(hour, std::sync::atomic::Ordering::Relaxed);
    if last != hour && last != i64::MIN {
        if let Ok(line) = store.energy_log_line(now - 3_600_000, now) { eprintln!("{line}"); }
    }
}

/// Codes, not content: messages from the store may quote input, so the log keeps the leading code word only.
fn code_only(reason: &str) -> String {
    let tail = reason.split('：').next_back().unwrap_or(reason);
    let code: String = tail.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').take(64).collect();
    if code.is_empty() { "other".into() } else { code }
}

/// A waiting job is re-checked every round; each (kind, reason) is logged once per process.
fn log_waiting(kind: &str, reason: &str) {
    static SEEN: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    let key = format!("{kind} {}", code_only(reason));
    if SEEN.get_or_init(Default::default).lock().unwrap().insert(key.clone()) {
        eprintln!("任务：{key}（等待中，同类只记一次）");
    }
}

pub fn complete(store: &SharedStore, v: &Value) -> Result<Value, String> {
    // Interactive lane: never waits for the background worker, only for another interactive call.
    let mut execution = Execution::acquire(store, Lane::Interactive);
    for _ in 0..100 {
        if execution.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        execution = Execution::acquire(store, Lane::Interactive);
    }
    let _execution = execution.ok_or("模型忙，请稍后重试")?;
    let (r, call) = {
        let s = lock(store);
        let r = s.model_prepare(v).map_err(|e| e.message())?;
        let call = s.workflow_call_start(&r).map_err(|e| e.message())?;
        (r, call)
    };
    match execute_http(&r) {
        Ok(Completion { text, usage, finish_reason, served_model }) => {
            let s = lock(store);
            let _ = s.workflow_route_recovered(&r["provider"]);
            s.workflow_call_finish(&call, "ok", None, &usage)
                .map_err(|e| e.message())?;
            Ok(json!({"text":text,"usage":usage,"call_id":call,"finish_reason":finish_reason,"served_model":served_model}))
        }
        Err(e) => {
            let _ = lock(store).workflow_call_finish(
                &call,
                if e == "timeout" { "timeout" } else { "error" },
                Some(&e),
                &Value::Null,
            );
            Err(e)
        }
    }
}

fn call_once(store: &SharedStore, r: &Value) -> Result<Value, String> {
    let call = lock(store)
        .workflow_call_start(r)
        .map_err(|e| e.message())?;
    let response = execute_http(r);
    match response {
        Ok(Completion { text, usage, .. }) => {
            let output = Value::String(text);
            if r["speech"] == true { note_voice_cpu(&output); note_voice_cpu(&usage); }
            let s = lock(store);
            let _ = s.workflow_route_recovered(&r["provider"]);
            let allowed = s.workflow_reply_allowed(r).is_ok();
            s.workflow_call_finish(
                &call,
                if allowed { "ok" } else { "cancelled" },
                if allowed {
                    None
                } else {
                    Some("source_or_configuration_changed")
                },
                &usage,
            )
            .map_err(|e| e.message())?;
            if !allowed {
                return Err("source_or_configuration_changed".into());
            }
            Ok(output)
        }
        Err(code) => {
            let _ = lock(store).workflow_call_finish(
                &call,
                if code == "timeout" {
                    "timeout"
                } else {
                    "error"
                },
                Some(&code),
                &Value::Null,
            );
            Err(code)
        }
    }
}
/// For steps that ask for JSON (`json_repair`): when the reply does not contain a JSON object, ask once more with the
/// bad reply and a short instruction; the second reply is used as is and judged by the step's own parser.
fn repair_json_once(store: &SharedStore, r: &Value, output: Value) -> Result<Value, String> {
    let valid = |o: &Value| o.as_str().and_then(crate::retry::extract_json).is_some_and(|v| v.is_object());
    if r["json_repair"] != true || valid(&output) {
        return Ok(output);
    }
    let mut again = r.clone();
    again["messages"] = crate::retry::json_repair_messages(&r["messages"], output.as_str().unwrap_or(""));
    call_once(store, &again)
}

fn execute_workflow(store: &SharedStore, r: &Value) -> Result<Value, String> {
    let output = call_once(store, r)?;
    repair_json_once(store, r, output)
}

fn message_text(v: &Value) -> String {
    v.as_str().map(str::to_string).unwrap_or_else(|| {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn store() -> SharedStore {
        let root = std::env::temp_dir().join(format!("lanes-{}", candid_store::uuid_v4()));
        Arc::new(Mutex::new(candid_store::TimelineStore::open(&root, "candid/test", true, candid_store::fixtures::test_clock()).unwrap()))
    }

    #[test]
    fn only_remote_model_jobs_leave_the_worker_thread() {
        let remote = json!({"provider": {"base_url": "https://api.example.com/v1"}});
        assert!(runs_remote(&remote));
        for local in ["http://127.0.0.1:1234/v1", "http://localhost:11434", "http://[::1]:8080/v1"] {
            assert!(!runs_remote(&json!({"provider": {"base_url": local}})), "{local}");
        }
        let mut recording = remote.clone();
        recording["recording"] = json!(true);
        assert!(!runs_remote(&recording));
        let mut speech = remote.clone();
        speech["speech"] = json!(true);
        assert!(!runs_remote(&speech));
        assert!(!runs_remote(&json!({"provider": {}})));
    }

    #[test]
    fn full_remote_slots_do_not_block_a_local_job() {
        let permits: Vec<_> = (0..remote_parallel()).map(|_| RemoteSlot::acquire().unwrap()).collect();
        assert!(RemoteSlot::acquire().is_none());
        let shared = store();
        let job = {
            let s = lock(&shared);
            s.power_declare(Some(true)).unwrap();
            s.job_command(&json!({"action":"enqueue","kind":"store.retention",
                "input_ref":"synthetic","config_version":"synthetic/1"})).unwrap()
        };
        let _lane = Execution::acquire(&shared, Lane::Background).unwrap();
        assert!(run_queue(&shared, &|| {}).ran);
        assert_eq!(lock(&shared).job_command(&json!({"action":"get","id":job["id"]})).unwrap()["state"], "done");
        assert_eq!(remote_in_flight(), permits.len());
    }

    #[test]
    fn one_window_or_conversation_at_a_time() {
        let s = store();
        let st = lock(&s);
        let source = st.register_source("mac.desktop", "SYNTHETIC desktop", &candid_store::SourcePolicy::default()).unwrap();
        let shot = |key: &str, title: &str| {
            let mut e = candid_store::IngestEvent::new(key, "screen.shot", Some(1_799_992_800_000));
            e.app_name = Some("微信".into());
            e.title = Some(title.into());
            st.ingest(&candid_store::IngestBatch::events(&source, vec![e])).unwrap();
            st.raw_db().first("SELECT event_id FROM events WHERE source_key=?", &[candid_store::testing::rusqlite::types::Value::Text(key.into())], |r| r.get::<_, String>(0).unwrap()).unwrap().unwrap()
        };
        let (a1, a2, b) = (shot("a1", "张三"), shot("a2", "张三"), shot("b", "李四"));
        let excerpt = |f: &str| order_key(&st, &json!({"kind": "screen.excerpt", "input_ref": f}));
        assert_eq!(excerpt(&a1), excerpt(&a2));
        assert_ne!(excerpt(&a1), excerpt(&b));
        let items = |c: &str| order_key(&st, &json!({"kind": "items.extract", "input_ref": c}));
        assert_ne!(items("conv-1"), items("conv-2"));
        assert_eq!(order_key(&st, &json!({"kind": "screen.summarize", "input_ref": "x"})), None);
    }

    #[test]
    fn lanes_do_not_block_each_other_but_each_is_serial() {
        let s = store();
        let background = Execution::acquire(&s, Lane::Background).unwrap();
        let interactive = Execution::acquire(&s, Lane::Interactive).expect("interactive waits for no background call");
        assert!(Execution::acquire(&s, Lane::Background).is_none());
        assert!(Execution::acquire(&s, Lane::Interactive).is_none());
        drop(background);
        assert!(Execution::acquire(&s, Lane::Background).is_some());
        drop(interactive);
        assert!(Execution::acquire(&s, Lane::Interactive).is_some());
    }
}

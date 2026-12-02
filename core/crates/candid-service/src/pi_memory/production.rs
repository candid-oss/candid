//! The App can claim queue work. It cannot choose evidence, write targets, or a model destination.
use super::{
    denied, lock, occupied, ok, Core, HttpResponse, MemoryBackend, MemoryBudget, MemoryDestination,
    MemoryGrant, MemoryTool, MemoryUsage,
};
use crate::router::store_error;
use candid_store::{
    context_blocks::EvidenceRef,
    job_priority::job_cost,
    memory_rules::{FinishMemoryRun, MemoryProposal, ObjectKey},
    memory_store::{
        MemoryDestination as StoreDestination, MemoryJobInput, MemoryLease, MemoryWrite,
    },
    power, ClientScope, Result, TimelineError, TimelineStore,
};
use serde_json::{json, Value};
use std::{
    io::Read,
    sync::{Arc, Mutex},
    time::Duration,
};

const CLIENT: &str = "Candid Memory — internal";
const RECIPE: &str = "memory-organize/1";

#[derive(Clone)]
struct Target {
    provider: String,
    model: String,
    url: String,
    destination: MemoryDestination,
}

impl Target {
    fn from_config(config: &Value) -> Result<Self> {
        let assignment = config["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["role"] == "summary" && a["model"].is_object())
            .ok_or_else(|| denied("waiting_model"))?;
        let model = assignment["model"]["model_id"]
            .as_str()
            .ok_or_else(|| denied("waiting_model"))?;
        let id = assignment["model"]["provider_id"]
            .as_str()
            .ok_or_else(|| denied("waiting_model"))?;
        let provider = config["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["provider_id"] == id && p["enabled"] == true)
            .ok_or_else(|| denied("waiting_model"))?;
        let base = provider["base_url"]
            .as_str()
            .ok_or_else(|| denied("waiting_destination"))?;
        let url = reqwest::Url::parse(base).map_err(|_| denied("waiting_destination"))?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(denied("waiting_destination"));
        }
        let loopback = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
        let destination = match provider["destination"].as_str() {
            Some("on_device")
                if loopback
                    && provider["api"] == "ollama"
                    && provider["secret_ref"].is_null()
                    && provider["headers_json"]
                        .as_object()
                        .is_none_or(|headers| headers.is_empty())
                    && matches!(url.scheme(), "http" | "https")
                    && matches!(url.path().trim_end_matches('/'), "" | "/v1")
                    && !model.to_ascii_lowercase().contains("cloud")
                    && model.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':')
                    }) =>
            {
                MemoryDestination::VerifiedOnDevice
            }
            Some("remote" | "cloud" | "self_hosted")
                if !loopback
                    && url.scheme() == "https"
                    && matches!(provider["api"].as_str(), Some("openai-chat" | "ollama")) =>
            {
                MemoryDestination::AuthorizedRemote
            }
            _ => return Err(denied("waiting_destination")),
        };
        Ok(Self {
            provider: id.into(),
            model: model.into(),
            url: base.into(),
            destination,
        })
    }

    fn store_destination(&self) -> StoreDestination {
        match self.destination {
            MemoryDestination::VerifiedOnDevice => StoreDestination::OnDevice,
            MemoryDestination::AuthorizedRemote => StoreDestination::Remote {
                provider: self.provider.clone(),
            },
        }
    }

    fn admitted(&self) -> bool {
        if self.destination == MemoryDestination::AuthorizedRemote {
            return true;
        }
        // No evidence or secrets in this request. Query the configured daemon's selected model
        // for remote metadata before admitting data, then verify again at actual dispatch.
        let Ok(mut endpoint) = reqwest::Url::parse(&self.url) else {
            return false;
        };
        endpoint.set_path("/api/show");
        let result = (|| {
            let client = reqwest::blocking::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(2))
                .resolve_to_addrs(
                    "localhost",
                    &[
                        std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0)),
                        std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 0)),
                    ],
                )
                .build()
                .ok()?;
            let response = client
                .post(endpoint)
                .json(&json!({"model":self.model}))
                .send()
                .ok()?
                .error_for_status()
                .ok()?;
            let mut bytes = Vec::new();
            response.take(256_001).read_to_end(&mut bytes).ok()?;
            if bytes.len() > 256_000 {
                return None;
            }
            serde_json::from_slice::<Value>(&bytes).ok()
        })();
        result.is_some_and(|info| {
            info["details"]["format"] == "gguf"
                && info["remote_host"].as_str().unwrap_or("").is_empty()
                && info["remote_model"].as_str().unwrap_or("").is_empty()
                && info["capabilities"]
                    .as_array()
                    .is_some_and(|caps| caps.iter().any(|cap| cap == "tools"))
        })
    }
}

struct Durable {
    client: String,
    job: String,
    lease: MemoryLease,
    writes: Vec<MemoryWrite>,
    target: Target,
}

impl MemoryBackend for Durable {
    fn validate(&self, store: &TimelineStore, grant: &MemoryGrant) -> Result<()> {
        if !grant.user_requested && store.automation_quality()?["passed"] != true {
            return Err(denied("waiting_quality"));
        }
        store.validate_memory_lease(&self.client, &self.lease)
    }

    fn tool(
        &self,
        store: &TimelineStore,
        _: &MemoryGrant,
        tool: MemoryTool,
        args: &Value,
    ) -> Result<Value> {
        match tool {
            MemoryTool::MemoryBatch => {
                let blocks = store.memory_run_blocks(&self.client, &self.lease)?;
                let refs = store.memory_run_references(&self.client, &self.lease)?;
                let candidates = store
                    .memory_thread_candidates(&self.client, &self.lease)?
                    .into_iter()
                    .map(|c| json!({"goal":c.goal,"confirmed_at":c.confirmed_at,"link":c.link}))
                    .collect::<Vec<_>>();
                let reader = if self.target.destination == MemoryDestination::VerifiedOnDevice {
                    candid_store::memory_rules::Audience::LocalAi
                } else {
                    candid_store::memory_rules::Audience::External
                };
                let mut existing = Vec::new();
                for write in self.writes.iter().filter(|write| write.revision.is_some()) {
                    if let Some(record) = store.memory_read(&write.object, &self.client, reader)? {
                        existing.push(record);
                    }
                }
                Ok(
                    json!({"blocks":blocks,"refs":refs,"candidates":candidates,"writes":self.writes,"existing":existing,
                          "staged":store.memory_staged(&self.client,&self.lease)?}),
                )
            }
            MemoryTool::FinishMemoryRun => {
                let request: FinishMemoryRun = serde_json::from_value(args.clone())?;
                let receipt = store.finish_memory_run(&self.client, &request)?;
                Ok(json!({"change_id":receipt.change_id,"changed":receipt.changed.len()}))
            }
            tool => {
                let mut body = args
                    .as_object()
                    .cloned()
                    .ok_or_else(|| TimelineError::InvalidInput("记忆参数必须是对象".into()))?;
                if body
                    .insert("action".into(), serde_json::to_value(tool)?)
                    .is_some()
                {
                    return Err(TimelineError::InvalidInput(
                        "记忆参数不能指定 action".into(),
                    ));
                }
                let proposal: MemoryProposal<EvidenceRef> =
                    serde_json::from_value(Value::Object(body))?;
                store.stage_memory(&self.client, &self.lease, proposal)?;
                Ok(json!({"staged":true}))
            }
        }
    }

    fn discard(&self, store: &TimelineStore, _: &MemoryGrant) -> Result<()> {
        store.cancel_memory_run(&self.client, &self.lease)
    }

    fn terminal(&self, store: &TimelineStore, grant: &MemoryGrant, reason: &str) -> Result<()> {
        self.discard(store, grant)?;
        let accounting = store.memory_job_usage(&self.job)?;
        let started = accounting["model_calls"].as_u64().unwrap_or(0) > 0;
        store.end_memory_job(
            &self.job,
            &self.lease,
            reason,
            !started
                && (reason.starts_with("waiting_global_budget")
                    || matches!(reason, "invalidated" | "waiting_model_slot")),
        )
    }

    fn account(&self, store: &TimelineStore, usage: &MemoryUsage) -> Result<()> {
        store.save_memory_job_usage(&self.job, &serde_json::to_value(usage)?)
    }

    fn process_usage(
        &self,
        store: &TimelineStore,
        cpu: Option<i64>,
        wall: Option<i64>,
    ) -> Result<()> {
        store.account_memory_job(&self.job, cpu, wall)
    }

    fn can_dispatch(&self) -> bool {
        self.target.admitted()
    }
}

fn batch_tools(writes: &[MemoryWrite]) -> Vec<MemoryTool> {
    let mut tools = vec![
        MemoryTool::MemoryBatch,
        MemoryTool::Observe,
        MemoryTool::FinishMemoryRun,
    ];
    if writes
        .iter()
        .any(|write| matches!(write.object, ObjectKey::Entry(_)))
    {
        tools.push(MemoryTool::EntryUpsert);
    }
    if writes
        .iter()
        .any(|write| matches!(write.object, ObjectKey::Thread(_)))
    {
        tools.extend([MemoryTool::ThreadUpsert, MemoryTool::ThreadLink]);
    }
    tools
}

pub(super) fn claim(core: &Core, body: &Value) -> HttpResponse {
    static CLAIM: Mutex<()> = Mutex::new(());
    let Ok(_claim) = CLAIM.try_lock() else {
        return ok(Value::Null);
    };
    match claim_inner(core, body["user_requested"] == true) {
        Ok(value) => ok(value),
        Err(error) => store_error(&error),
    }
}

fn claim_inner(core: &Core, manual: bool) -> Result<Value> {
    // The core's fixed workflow writes understanding now; the per-block Pi run is no longer offered.
    if !manual || std::env::var_os("CANDID_PI_MEMORY").is_none() {
        return Ok(Value::Null);
    }
    if crate::pi::occupied() || occupied(core) {
        return Ok(Value::Null);
    }
    let (client, config, jobs, target) = {
        let store = lock(&core.store);
        if super::runtime(core)
            .offer
            .as_ref()
            .is_some_and(|o| o.grant.lease_expires_ms > store.clock.now_ms())
        {
            return Ok(Value::Null);
        }
        let jobs = store.memory_jobs()?;
        if jobs.is_empty() {
            return Ok(Value::Null);
        }
        let config = store.model_config()?;
        let target = Target::from_config(&config);
        let client = store.internal_client(
            CLIENT,
            &ClientScope {
                propose: false,
                writes: vec!["memory".into()],
                ..ClientScope::unbounded()
            },
        )?;
        (client, config, jobs, target)
    };
    let mut route_admitted = None;
    for job in jobs {
        let manual = manual || job.requested;
        let store = lock(&core.store);
        let target_result = target.as_ref().map_err(|error| error.code());
        let dest = target_result
            .as_ref()
            .map_or(StoreDestination::OnDevice, |t| t.store_destination());
        let runtime_config = format!("{RECIPE}:{}", candid_store::sha256_hex(config.to_string()));
        let input = match store.memory_job_input(&client, &job, dest, runtime_config) {
            Ok(input) => input,
            Err(e) => {
                if matches!(
                    e.code().as_str(),
                    "memory_input_requires_owner"
                        | "memory_input_limit"
                        | "memory_block_reference_changed"
                ) {
                    store.workflow_invalidate(&job.id, &e.code())?;
                } else {
                    store.workflow_wait(&job.id, &e.code())?;
                }
                continue;
            }
        };
        let waiting = store
            .organization_allows(manual)
            .err()
            .map(|e| e.code())
            .or_else(|| {
                (!manual
                    && store
                        .automation_quality()
                        .ok()
                        .is_none_or(|q| q["passed"] != true))
                .then(|| "waiting_quality".into())
            });
        if let Some(why) = waiting {
            store.memory_job_waiting(&client, &job, &input, &why)?;
            continue;
        }
        let target = match target_result {
            Ok(target) => target,
            Err(why) => {
                store.memory_job_waiting(&client, &job, &input, &why)?;
                continue;
            }
        };
        if let Err(e) = store.power_allows(
            power::resolve(
                job_cost("memory.organize"),
                Some(target.destination == MemoryDestination::VerifiedOnDevice),
            ),
            manual,
        ) {
            store.memory_job_waiting(&client, &job, &input, &e.code())?;
            continue;
        }
        if target.destination == MemoryDestination::AuthorizedRemote
            && input.sources.iter().any(|id| {
                !store
                    .automation_config()
                    .is_ok_and(|c| c.remote_sources.contains(id))
            })
        {
            store.memory_job_waiting(&client, &job, &input, "waiting_authorization")?;
            continue;
        }
        if target.destination == MemoryDestination::AuthorizedRemote {
            let assignment = config["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|a| a["role"] == "summary");
            let provider = config["providers"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| p["provider_id"] == target.provider);
            // Include the fixed skill and a conservative first-turn text/tool envelope. The shared
            // gateway still reserves exact request bytes before each billable dispatch.
            let request = json!({"assignment":assignment,"provider":provider,"max_tokens":4096,
                "prompt":super::SKILL,"content":" ".repeat(12_000)});
            if let Err(error) = store.workflow_spending_check(&request) {
                store.memory_job_waiting(&client, &job, &input, &error.code())?;
                continue;
            }
        }
        drop(store);
        if !*route_admitted.get_or_insert_with(|| target.admitted()) {
            lock(&core.store).memory_job_waiting(&client, &job, &input, "waiting_destination")?;
            continue;
        }
        let store = lock(&core.store);
        if store.model_config()? != config || store.organization_allows(manual).is_err() {
            return Ok(Value::Null);
        }
        let lease = match store.start_memory_run(&client, &input.plan, 120_000) {
            Ok(lease) => lease,
            Err(e) => {
                store.memory_job_waiting(&client, &job, &input, &e.code())?;
                continue;
            }
        };
        if let Err(error) = store.begin_memory_job(&job, &lease) {
            store.cancel_memory_run(&client, &lease)?;
            return Err(error);
        }
        let prior_usage = serde_json::from_value::<MemoryUsage>(store.memory_job_usage(&job.id)?)
            .unwrap_or_default();
        drop(store);
        return offer(
            core,
            client,
            job.id,
            input,
            lease,
            target,
            manual,
            prior_usage,
        );
    }
    Ok(Value::Null)
}

fn offer(
    core: &Core,
    client: String,
    job: String,
    input: MemoryJobInput,
    lease: MemoryLease,
    target: &Target,
    manual: bool,
    prior_usage: MemoryUsage,
) -> Result<Value> {
    let tools = batch_tools(&input.plan.writes);
    let backend = Arc::new(Durable {
        client,
        job,
        lease: lease.clone(),
        writes: input.plan.writes,
        target: target.clone(),
    });
    let grant = MemoryGrant {
        run_id: lease.run_id.clone(),
        attempt: lease.attempt as u64,
        lease_expires_ms: lease.lease_until,
        input_revision: input.plan.runtime_config,
        user_requested: manual,
        scheduled: true,
        sources: input.sources,
        provider_id: target.provider.clone(),
        model_id: target.model.clone(),
        base_url: target.url.clone(),
        destination: target.destination,
        budget: MemoryBudget::default(),
        prior_usage,
        tools,
    };
    match core.offer_pi_memory(grant, backend.clone()) {
        Ok(ticket) => Ok(json!({"ticket":ticket})),
        Err(error) => {
            let store = lock(&core.store);
            store.cancel_memory_run(&backend.client, &lease)?;
            store.end_memory_job(&backend.job, &lease, &error.code(), true)?;
            Err(error)
        }
    }
}

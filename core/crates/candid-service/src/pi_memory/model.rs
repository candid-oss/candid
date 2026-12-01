//! Model admission, dispatch and settlement for the private Pi memory attempt.
use super::{
    announce, denied, limit, ok, permitted_run, revalidate, runtime, unauthorized,
    MemoryDestination, MemoryTool, Session,
};
use crate::{
    http::HttpResponse,
    local::Core,
    router::{lock, store_error},
};
use candid_store::TimelineStore;
use serde_json::{json, Value};

const RESPONSE_BYTES: usize = 256_000;

struct Call {
    id: String,
    cap: u64,
    provider: Value,
    timeout_ms: u64,
    direct: bool,
    payload: Vec<u8>,
    backend: std::sync::Arc<dyn super::MemoryBackend>,
}

fn reserve(
    run: &mut Session,
    store: &TimelineStore,
    request: &Value,
    bytes: usize,
) -> std::result::Result<Call, HttpResponse> {
    revalidate(run, store).map_err(|e| store_error(&e))?;
    if run.in_flight {
        return Err(HttpResponse::error(
            409,
            "call_in_flight",
            "本批已有模型调用在途。",
        ));
    }
    if !request["messages"].is_array() {
        return Err(HttpResponse::error(400, "invalid_input", "缺少 messages。"));
    }
    let asked = request["max_tokens"].as_u64().unwrap_or(4096);
    let cap = asked.min(run.per_call_tokens).min(
        run.grant
            .budget
            .output_tokens
            .saturating_sub(run.usage.output_tokens),
    );
    let mut body =
        json!({"model":run.model,"messages":request["messages"],"max_tokens":cap,"stream":false});
    if let Some(tools) = request["tools"].as_array() {
        let permitted = |item: &Value| {
            item["function"]["name"]
                .as_str()
                .and_then(|s| s.strip_prefix("pv_"))
                .and_then(|name| serde_json::from_value::<MemoryTool>(json!(name)).ok())
                .is_some_and(|t| run.grant.tools.contains(&t))
        };
        if !tools.iter().all(permitted) {
            return Err(HttpResponse::error(
                403,
                "tool_not_permitted",
                "模型输入带有未授权工具。",
            ));
        }
        body["tools"] = request["tools"].clone();
    }
    let payload = serde_json::to_vec(&body).expect("JSON value to bytes");
    let bytes = bytes.max(payload.len());
    if cap == 0
        || run.usage.model_calls >= run.grant.budget.model_calls
        || bytes
            > run
                .grant
                .budget
                .request_bytes
                .saturating_sub(run.usage.request_bytes)
    {
        run.end(store, "budget_exhausted");
        return Err(limit("本批模型预算已用完。"));
    }
    let timeout_ms = run.remaining_ms(store).min(run.provider_timeout_ms);
    if timeout_ms == 0 {
        run.end(store, "timeout");
        return Err(store_error(&denied("timeout")));
    }
    let id =
        match store.agent_call_start("memory-organize", &run.grant.run_id, &run.provider, &body) {
            Ok(id) => id,
            Err(crate::pi_memory::TimelineError::Denied(reason))
                if reason.starts_with("waiting_budget")
                    || reason.starts_with("waiting_global_budget") =>
            {
                let wait = if reason.ends_with("cost_unknown") {
                    "waiting_global_budget_cost_unknown"
                } else {
                    "waiting_global_budget"
                };
                run.end(store, wait);
                return Err(store_error(&denied(wait)));
            }
            Err(error) => return Err(store_error(&error)),
        };
    run.usage.model_calls += 1;
    run.usage.output_tokens += cap;
    run.usage.request_bytes += bytes;
    if let Err(error) = run.backend.account(store, &run.usage) {
        let _ = store.agent_call_finish(
            &id,
            "error",
            Some("memory_usage_reservation_failed"),
            &Value::Null,
            None,
        );
        run.end(store, "accounting_failed");
        return Err(store_error(&error));
    }
    run.in_flight = true;
    Ok(Call {
        id,
        cap,
        provider: run.provider.clone(),
        timeout_ms,
        direct: run.grant.destination == MemoryDestination::VerifiedOnDevice,
        payload,
        backend: run.backend.clone(),
    })
}

pub(super) fn invoke(core: &Core, token: &str, request: &Value, bytes: usize) -> HttpResponse {
    let cpu = crate::scheduling::thread_cpu_ms();
    let call = {
        let store = lock(&core.store);
        let mut runtime = runtime(core);
        let Some(run) = permitted_run(&mut runtime, token) else {
            return unauthorized();
        };
        match reserve(run, &store, request, bytes) {
            Ok(call) => call,
            Err(response) => {
                let ended = run.token.is_none();
                drop(runtime);
                drop(store);
                if ended {
                    announce(core);
                }
                return response;
            }
        }
    };
    let result = if !call.backend.can_dispatch() {
        Err("waiting_destination".into())
    } else {
        let allowed = {
            let store = lock(&core.store);
            let mut runtime = runtime(core);
            permitted_run(&mut runtime, token).is_some_and(|run| revalidate(run, &store).is_ok())
        };
        if allowed {
            crate::pi::send(
                &call.provider,
                call.timeout_ms,
                call.payload,
                call.direct,
                Some(RESPONSE_BYTES),
            )
        } else {
            Err("run_cancelled".into())
        }
    };
    let store = lock(&core.store);
    let mut runtime = runtime(core);
    // A new attempt cannot replace this run until the upstream call has settled and been accounted for.
    let run = runtime
        .run
        .as_mut()
        .expect("reserved memory model call owns its session");
    run.in_flight = false;
    let response = settle(&store, run, &call.id, call.cap, result);
    run.usage.core_cpu_ms += (crate::scheduling::thread_cpu_ms() - cpu).max(0);
    let response = match run.backend.account(&store, &run.usage) {
        Ok(()) => response,
        Err(e) => {
            run.end(&store, "accounting_failed");
            store_error(&e)
        }
    };
    let ended = run.token.is_none();
    if ended {
        run.permit = None;
    }
    drop(runtime);
    drop(store);
    if ended {
        announce(core);
    }
    response
}

fn settle(
    store: &TimelineStore,
    run: &mut Session,
    id: &str,
    cap: u64,
    result: std::result::Result<Value, String>,
) -> HttpResponse {
    let allowed = run.token.is_some() && revalidate(run, store).is_ok();
    let (status, error, usage, bytes, response) = match result {
        Ok(mut answer) => {
            let usage = answer["usage"].clone();
            let reported = usage["completion_tokens"].as_u64();
            if let Some(tokens) = reported {
                run.usage.output_tokens = (run.usage.output_tokens - cap).saturating_add(tokens);
            } else {
                run.usage.unknown_model_calls += 1;
            }
            let bytes = serde_json::to_vec(&answer).ok().map(|b| b.len() as i64);
            if !allowed {
                (
                    "cancelled",
                    Some("run_cancelled".into()),
                    usage,
                    bytes,
                    unauthorized(),
                )
            } else if reported.is_none_or(|n| n > cap) {
                run.end(
                    store,
                    if reported.is_none() {
                        "usage_unknown"
                    } else {
                        "budget_exhausted"
                    },
                );
                (
                    "error",
                    Some(run.status.into()),
                    usage,
                    bytes,
                    limit(run.status),
                )
            } else {
                answer["candid"] = json!({"call_id":id,"run_id":run.grant.run_id});
                ("ok", None, usage, bytes, ok(answer))
            }
        }
        Err(code) => {
            run.usage.unknown_model_calls += 1;
            if allowed {
                run.end(
                    store,
                    if code == "timeout" {
                        "timeout"
                    } else {
                        "model_failed"
                    },
                );
            }
            let status = if !allowed {
                "cancelled"
            } else if code == "timeout" {
                "timeout"
            } else {
                "error"
            };
            let response = if allowed {
                HttpResponse::error(502, "model_call_failed", &code)
            } else {
                unauthorized()
            };
            (status, Some(code), Value::Null, None, response)
        }
    };
    if let Err(e) = store.agent_call_finish(id, status, error.as_deref(), &usage, bytes) {
        run.end(store, "accounting_failed");
        return store_error(&e);
    }
    response
}

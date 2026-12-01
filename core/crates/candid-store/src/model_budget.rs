//! Daily spending gate for calls admitted by the core. Reservations live with the existing price snapshots.
use crate::{
    db::{int, RowExt},
    Result, TimelineError, TimelineStore,
};
use serde_json::{json, Value};

const KEY: &str = "budget.daily-usd/1";
const DEFAULT_USD: f64 = 1.0;

fn waiting(reason: &str) -> TimelineError {
    TimelineError::Denied(reason.into())
}

impl TimelineStore {
    pub(crate) fn daily_budget_setting(&self, limit: Option<&Value>) -> Result<Value> {
        if let Some(limit) = limit {
            let amount = limit
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .ok_or_else(|| TimelineError::InvalidInput("limit_usd 必须是非负数".into()))?;
            self.wf_put(KEY, &json!(amount))?;
        }
        Ok(json!({"limit_usd": self.wf_get(KEY)?.as_f64().unwrap_or(DEFAULT_USD)}))
    }

    pub fn workflow_output_cap(request: &Value) -> u64 {
        let cap = request["max_tokens"].as_u64().unwrap_or(1024).min(4096);
        request["assignment"]["limits_json"]["max_output_tokens"]
            .as_u64()
            .map_or(cap, |n| n.min(cap))
    }

    pub fn workflow_spending_check(&self, request: &Value) -> Result<()> {
        if request["job"]["kind"] == crate::retention::RETENTION_JOB {
            return Ok(());
        }
        self.workflow_call_prices(request).map(|_| ())
    }

    pub(crate) fn workflow_call_prices(&self, request: &Value) -> Result<Value> {
        let provider = &request["provider"];
        let model = request["assignment"]["model"]["model_id"]
            .as_str()
            .unwrap_or("");
        // The on-device recording service can never be routed remotely.
        let local = request["recording"] == true
            || provider["base_url"]
                .as_str()
                .map_or(provider["destination"] == "on_device", |url| {
                    provider["destination"] != "cloud" && crate::is_loopback(url)
                });
        let cap = Self::workflow_output_cap(request);
        self.model_call_prices(provider, model, request, cap, local)
    }

    pub(crate) fn model_call_prices(
        &self,
        provider: &Value,
        model_id: &str,
        request: &Value,
        cap: u64,
        local: bool,
    ) -> Result<Value> {
        let config = self.model_config()?;
        let mut model = config["models"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["provider_id"] == provider["provider_id"] && m["model_id"] == model_id)
            .cloned()
            .unwrap_or_else(|| json!({}));
        model["local_call"] = json!(local);
        model["api"] = provider["api"].clone();
        if local {
            return Ok(model);
        }

        let limit = self.wf_get(KEY)?.as_f64().unwrap_or(DEFAULT_USD);
        if limit == 0.0 {
            return Err(waiting("waiting_global_budget"));
        }

        let pricing = &model["cost_json"];
        let price = |key: &str| {
            pricing["per_mtok"][key]
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
        };
        let (Some(input), Some(output)) = (price("input"), price("output")) else {
            return Err(waiting("waiting_global_budget_cost_unknown"));
        };
        if pricing["currency"] != "USD" {
            return Err(waiting("waiting_global_budget_cost_unknown"));
        }

        // Text bytes bound text tokenization. With image/audio input, reserve the model's declared context
        // window since wire bytes do not bound media tokens. Tool schemas and response schemas use text bytes.
        let messages = request["messages"].as_array();
        let media = messages.into_iter().flatten().any(|m| {
            m["content"].as_array().into_iter().flatten().any(|part| {
                !matches!(
                    part["type"].as_str(),
                    Some("text" | "input_text" | "output_text")
                )
            })
        });
        let text_bytes = if messages.is_some() {
            request["messages"].to_string().len()
                + request["tools"].to_string().len()
                + request["response_schema"].to_string().len()
        } else {
            request["prompt"].to_string().len() + request["content"].to_string().len()
        };
        let input_tokens = if media {
            model["context_window"]
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or_else(|| waiting("waiting_global_budget_cost_unknown"))?
        } else {
            // Allow for provider-side message envelopes in addition to user-visible wire bytes.
            text_bytes as u64 + 32 * (1 + messages.map_or(0, |m| m.len()) as u64)
        };
        let input = input
            .max(price("cache_read").unwrap_or(0.0))
            .max(price("cache_write").unwrap_or(0.0));
        let reserve = (input_tokens as f64 * input + cap as f64 * output) / 1_000_000.0;
        let (spent, unknown) = self.daily_model_spend()?;
        if unknown {
            return Err(waiting("waiting_global_budget_cost_unknown"));
        }
        if spent + reserve > limit {
            return Err(waiting("waiting_global_budget"));
        }
        model["reservation_usd"] = json!(reserve);
        Ok(model)
    }

    fn daily_model_spend(&self) -> Result<(f64, bool)> {
        let date = self.clock.zone.local(self.clock.now_ms()).date();
        let start = self.clock.zone.day_start(date);
        let end = self.next_local_midnight();
        self.db.first(
            "WITH charges AS (
               SELECT CASE
                 WHEN c.error_code='waiting_authorization' THEN 0.0
                 WHEN c.error_code='offline' AND json_type(s.value,'$.local_call') IS NOT NULL AND c.client<>'pi' THEN 0.0
                 WHEN c.cost >= 0 AND c.currency='USD' THEN c.cost
                 WHEN c.cost IS NULL THEN json_extract(s.value,'$.reservation_usd')
               END AS amount
               FROM ai_calls c LEFT JOIN store_meta s ON s.key='models.call-prices/1:'||c.call_id
               WHERE c.started_ms>=? AND c.started_ms<? AND
                 COALESCE(json_extract(s.value,'$.local_call'), c.destination='on_device')=0
             )
             SELECT COALESCE(SUM(amount),0.0),COUNT(*)<>COUNT(amount) FROM charges",
            &[int(start), int(end)],
            |r| (r.double(0), r.int(1) != 0),
        ).map(|row| row.unwrap_or_default())
    }
}

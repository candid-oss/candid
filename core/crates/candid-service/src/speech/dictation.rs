//! Interactive transcription through a configured external model source.
use crate::http::{HttpRequest, HttpResponse};
use crate::router::{lock, SharedStore};
use candid_store::TimelineError;
use reqwest::blocking::{multipart, Client};
use reqwest::Url;
use serde_json::{json, Value};
use std::io::Read;
use std::time::Duration;

pub(super) fn route(store: &SharedStore, request: &HttpRequest, query: &str) -> HttpResponse {
    let mut url = Url::parse("http://localhost/").expect("literal URL");
    url.set_query(Some(query));
    let params: Vec<_> = url.query_pairs().collect();
    let field = |key| params.iter().find(|(name, _)| *name == key).map(|(_, value)| value.trim());
    let Some((provider, model)) = field("provider_id").zip(field("model_id"))
        .filter(|(p, m)| !p.is_empty() && !m.is_empty() && p.len() <= 256 && m.len() <= 1024)
    else {
        return HttpResponse::error(400, "waiting_model", "请选择云端语音来源和模型。");
    };
    if field("preview").is_some() || !valid_wav(&request.body) {
        return HttpResponse::error(400, "invalid_audio", "需要 16 kHz 单声道 WAV。");
    }
    match transcribe(store, provider, model, &request.body) {
        Ok(value) => HttpResponse { status: 200, body: value.to_string().into_bytes() },
        Err(code) => {
            let (status, message) = match code.as_str() {
                "waiting_global_budget" => (409, "今天的模型花费上限不允许这次云端转写。"),
                "waiting_global_budget_cost_unknown" => (409, "已设置模型花费上限，但这次云端转写的费用无法预估。"),
                "waiting_authorization" => (403, "请检查模型来源的密钥，并在 AI 的数据权限中授权麦克风来源。"),
                "waiting_model" | "unsupported_model_api" | "invalid_model_request" => (409, "请选择可用的云端语音来源和模型。"),
                "source_or_configuration_changed" => (409, "云端语音来源或授权已更改，请重试。"),
                "http_429" => (503, "语音服务正忙，稍后再试。"),
                "http_401" | "http_403" => (503, "云端语音服务拒绝访问，请检查密钥。"),
                _ => (503, "云端语音暂时不可用，请重试。"),
            };
            HttpResponse::error(status, &code, message)
        }
    }
}

/// The App sends a canonical mono PCM container. Check the lengths and format before sending it off-device.
fn valid_wav(wav: &[u8]) -> bool {
    const FORMAT: &[u8] = b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data";
    wav.len() > 44
        && wav.len() % 2 == 0
        && &wav[..4] == b"RIFF"
        && &wav[8..40] == FORMAT
        && wav[4..8] == (wav.len() as u32 - 8).to_le_bytes()
        && wav[40..44] == (wav.len() as u32 - 44).to_le_bytes()
}

fn key(provider: &Value) -> Result<Option<String>, String> {
    provider["secret_ref"].as_str().map(|reference| {
        crate::workflows::secret(reference).filter(|key| !key.is_empty())
            .ok_or_else(|| "waiting_authorization".into())
    }).transpose()
}

fn code(error: TimelineError) -> String {
    match error {
        TimelineError::Denied(reason) | TimelineError::InvalidInput(reason) => reason,
        _ => "speech_store_error".into(),
    }
}

fn transcribe(store: &SharedStore, provider_id: &str, model: &str, wav: &[u8]) -> Result<Value, String> {
    let (provider, secret, call) = {
        let store = lock(store);
        let provider = store.dictation_provider(provider_id).map_err(code)?;
        let secret = key(&provider)?;
        let request = json!({
            "provider":provider,"assignment":{"model":{"provider_id":provider_id,"model_id":model}},
            "step":"speech.dictate","client":"app","audio_input":true
        });
        let call = store.workflow_call_start(&request).map_err(code)?;
        (provider, secret, call)
    };
    let outcome = send(&provider, model, secret.as_deref(), wav);
    let store = lock(store);
    match outcome {
        Ok(value) => {
            let current = store.dictation_provider(provider_id).ok().filter(|p| *p == provider);
            let allowed = current.and_then(|p| key(&p).ok()).is_some_and(|k| k == secret);
            let status = if allowed { "ok" } else { "cancelled" };
            let error = (!allowed).then_some("source_or_configuration_changed");
            let mut usage = value["usage"].clone();
            if usage["type"] == "tokens" {
                usage["prompt_tokens"] = usage["input_tokens"].clone();
                usage["completion_tokens"] = usage["output_tokens"].clone();
            }
            store.workflow_call_finish(&call, status, error, &usage).map_err(code)?;
            if let Some(error) = error {
                return Err(error.into());
            }
            Ok(json!({"text":value["text"],"model":model,"call_id":call}))
        }
        Err(reason) => {
            let status = if reason == "timeout" { "timeout" } else { "error" };
            store.workflow_call_finish(&call, status, Some(&reason), &Value::Null).map_err(code)?;
            Err(reason)
        }
    }
}

fn send(provider: &Value, model: &str, secret: Option<&str>, wav: &[u8]) -> Result<Value, String> {
    let base = provider["base_url"].as_str().ok_or("waiting_model")?.trim_end_matches('/');
    let url = format!("{base}/audio/transcriptions");
    let mut builder = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none());
    let env = std::env::vars().collect();
    let proxy = match crate::proxy::route_for(crate::proxy::ProxyMode::current(&env), &url) {
        crate::proxy::Route::Direct => None,
        crate::proxy::Route::Http { host, port } => Some(format!("http://{host}:{port}")),
        crate::proxy::Route::Socks { host, port } => Some(format!("socks5h://{host}:{port}")),
    };
    if let Some(proxy) = proxy {
        builder = builder.proxy(reqwest::Proxy::all(proxy).map_err(|_| "proxy_configuration")?);
    }
    let file = multipart::Part::bytes(wav.to_vec()).file_name("voice.wav").mime_str("audio/wav")
        .map_err(|_| "invalid_model_request")?;
    let form = multipart::Form::new().text("model", model.to_owned()).part("file", file);
    let mut request = builder.build().map_err(|_| "transport")?.post(url).multipart(form);
    for (name, value) in provider["headers_json"].as_object().into_iter().flatten() {
        if let Some(value) = value.as_str() {
            request = request.header(name, value);
        }
    }
    if let Some(secret) = secret { request = request.bearer_auth(secret); }
    let response = request.send().map_err(|e| {
        if e.is_timeout() { "timeout" } else if e.is_connect() { "offline" } else { "transport" }
    })?;
    if !response.status().is_success() {
        return Err(format!("http_{}", response.status().as_u16()));
    }
    const LIMIT: u64 = 1 << 20;
    let mut body = Vec::new();
    response.take(LIMIT + 1).read_to_end(&mut body).map_err(|_| "response_read")?;
    if body.len() as u64 > LIMIT { return Err("output_limit".into()); }
    let value: Value = serde_json::from_slice(&body).map_err(|_| "bad_json")?;
    if !value["text"].is_string() { return Err("invalid_output".into()); }
    Ok(value)
}

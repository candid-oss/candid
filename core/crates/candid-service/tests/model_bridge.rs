//! The App's private model path through the same socket, adapter and ledger used in production.
use candid_service::{local_request, HttpRequest, HttpResponse, LoopbackServer, ServeOptions, Service};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

struct Core {
    service: Option<Service>,
    root: PathBuf,
    socket: PathBuf,
}

impl Core {
    fn start() -> Self {
        let root = std::env::temp_dir().join(format!("md-{}", &candid_store::uuid_v4()[..8]));
        let run = root.join("run");
        let socket = run.join("core.sock");
        let mut options = ServeOptions::new(root.join("db"), run);
        options.socket = Some(socket.clone());
        options.power = Some(true);
        let service = Service::start(&options, |_| {}).unwrap();
        Self { service: Some(service), root, socket }
    }

    fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let (status, reply) = local_request(&self.socket, "POST", path, body.to_string().as_bytes()).unwrap();
        (status, serde_json::from_slice(&reply).unwrap())
    }

    fn save(&self, config: &Value) {
        let (status, reply) = self.post("/local/models", json!({"action":"save","config":config}));
        assert_eq!(status, 200, "{reply}");
    }

    fn usage(&self) -> Vec<Value> {
        self.post("/local/models", json!({"action":"usage"})).1["calls"].as_array().unwrap().clone()
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        if let Some(service) = self.service.take() { service.stop(); }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn interactive_bridge_clamps_budget_and_accounts_buffered_replies_and_failures() {
    let requests = Arc::new(Mutex::new(Vec::<HttpRequest>::new()));
    let seen = requests.clone();
    let model = LoopbackServer::start(0, 1, Arc::new(move |req, _| {
        let mut calls = seen.lock().unwrap();
        calls.push(req.clone());
        let (status, body) = match calls.len() {
            1 => (200, json!({"model":"SYNTHETIC served","choices":[{"message":{"content":"SYNTHETIC result"},"finish_reason":"stop"}],
                "usage":{"prompt_tokens":12,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":4}}}).to_string()),
            2 => (529, "{\"error\":\"secret-fixture\"}".into()),
            3 => (200, "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n".into()),
            _ => (500, "{}".into()),
        };
        HttpResponse { status, body: body.into_bytes() }
    })).unwrap();
    let core = Core::start();
    let model_ref = json!({"provider_id":"p","model_id":"fixture-model"});
    let mut config = json!({
        "version":1,
        "providers":[
            {"provider_id":"p","name":"SYNTHETIC primary","base_url":format!("http://127.0.0.1:{}/v1",model.port),"enabled":true,
             "destination":"on_device","api":"openai-chat","secret_ref":"test-ref"},
            {"provider_id":"fallback","name":"SYNTHETIC fallback","base_url":format!("http://127.0.0.1:{}/v1",model.port),
             "enabled":true,"destination":"cloud","api":"openai-chat"}
        ],
        "models":[{"provider_id":"p","model_id":"fixture-model","cost_json":{"currency":"USD","per_mtok":{"input":1000,"output":2000,"cache_read":100}}}],
        "roles":[{"role":"vision","model":model_ref,"fallback_json":[{"provider_id":"fallback","model_id":"no-upload"}],
                  "limits_json":{"max_output_tokens":64,"daily_budget":1.0}}]
    });
    core.save(&config);
    let request = json!({
        "model":model_ref,"role":"vision","feature":"vision","max_tokens":4000,"run_id":"SYNTHETIC run",
        "messages":[{"role":"user","content":[{"type":"text","text":"SYNTHETIC input"},
                                             {"type":"image_url","image_url":{"url":"data:image/jpeg;base64,/9j/"}}]}]
    });
    let send = |r: &Value| core.post("/local/models/complete", r.clone());
    assert_eq!(core.post("/local/models/authorize", json!({"secrets":{"test-ref":"secret-fixture"}})).0, 200);
    let (status, result) = send(&request);
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["text"], "SYNTHETIC result");
    assert_eq!(result["finish_reason"], "stop");
    assert_eq!(result["served_model"], "SYNTHETIC served");
    assert_eq!(result["usage"]["prompt_tokens"], 12);
    {
        let calls = requests.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].path, "/v1/chat/completions");
        assert_eq!(calls[0].headers["authorization"], "Bearer secret-fixture");
        let wire: Value = serde_json::from_slice(&calls[0].body).unwrap();
        assert_eq!(wire["model"], "fixture-model");
        assert_eq!(wire["max_tokens"], 64);
        assert_eq!(wire["messages"], request["messages"]);
        assert!(wire["stream"].as_bool() != Some(true));
    }
    let rows = core.usage();
    let row = &rows[0];
    assert_eq!(row["call_id"], result["call_id"]);
    assert_eq!(row["status"], "ok");
    assert_eq!(row["client"], "app");
    assert_eq!(row["run_id"], "SYNTHETIC run");
    assert_eq!(row["cost_source"], "estimated");
    assert!((row["cost"].as_f64().unwrap() - 0.0184).abs() < 1e-12);

    config["roles"][0]["limits_json"]["daily_budget"] = json!(0.01);
    core.save(&config);
    let (status, denied) = send(&request);
    assert_eq!(status, 409, "{denied}");
    assert!(denied["error"]["message"].as_str().unwrap().ends_with("waiting_budget"), "{denied}");
    assert_eq!(requests.lock().unwrap().len(), 1);
    assert_eq!(core.usage().len(), 1);

    config["roles"][0]["limits_json"].as_object_mut().unwrap().remove("daily_budget");
    core.save(&config);
    let (status, overloaded) = send(&request);
    assert_eq!(status, 409, "{overloaded}");
    assert_eq!(overloaded["error"]["message"], "http_529");
    assert_eq!(requests.lock().unwrap().len(), 2, "no hidden retry or remote fallback");
    let mut sse_request = request.clone();
    sse_request["stream"] = json!(true);
    let (status, unexpected_stream) = send(&sse_request);
    assert_eq!(status, 409, "{unexpected_stream}");
    assert_eq!(unexpected_stream["error"]["message"], "bad_json");
    let calls = requests.lock().unwrap();
    assert_eq!(calls.len(), 3);
    let wire: Value = serde_json::from_slice(&calls[2].body).unwrap();
    assert!(wire["stream"].as_bool() != Some(true));
    let rows = core.usage();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().any(|r| r["error_code"] == "http_529" && r["status"] == "error"));
    assert!(rows.iter().any(|r| r["error_code"] == "bad_json" && r["status"] == "error"));
    assert!(!json!(rows).to_string().contains("secret-fixture"));
}

#[test]
fn interactive_bridge_encodes_anthropic_content_and_accounts_cached_tokens() {
    let model = LoopbackServer::start(0, 1, Arc::new(move |req, _| {
        assert_eq!(req.path, "/v1/messages");
        assert_eq!(req.headers["anthropic-version"], "2023-06-01");
        let wire: Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(wire["system"], "SYNTHETIC instruction");
        assert_eq!(wire["messages"].as_array().unwrap().len(), 1);
        assert_eq!(wire["messages"][0], json!({"role":"user","content":[
            {"type":"text","text":"SYNTHETIC image"},
            {"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":"/9j/"}}
        ]}));
        HttpResponse { status: 200, body: json!({"model":"SYNTHETIC served Anthropic","stop_reason":"max_tokens",
            "content":[{"type":"text","text":"SYNTHETIC "},{"type":"text","text":"answer"}],
            "usage":{"input_tokens":50,"output_tokens":10,"cache_read_input_tokens":200,"cache_creation_input_tokens":30}})
            .to_string().into_bytes() }
    })).unwrap();
    let core = Core::start();
    let model_ref = json!({"provider_id":"a","model_id":"synthetic-anthropic"});
    core.save(&json!({"version":1,"providers":[{"provider_id":"a","name":"SYNTHETIC messages","enabled":true,"destination":"on_device",
        "base_url":format!("http://127.0.0.1:{}/v1",model.port),"api":"anthropic-messages"}],"roles":[],
        "models":[{"provider_id":"a","model_id":"synthetic-anthropic",
            "cost_json":{"currency":"USD","per_mtok":{"input":3,"output":15,"cache_read":0.3,"cache_write":3.75}}}]}));
    let (status, reply) = core.post("/local/models/complete", json!({"model":model_ref,"feature":"vision","messages":[
        {"role":"system","content":"SYNTHETIC instruction"},
        {"role":"user","content":[{"type":"text","text":"SYNTHETIC image"},
                                  {"type":"image_url","image_url":{"url":"data:image/jpeg;base64,/9j/"}}]}
    ]}));
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["text"], "SYNTHETIC answer");
    assert_eq!(reply["finish_reason"], "max_tokens");
    assert_eq!(reply["served_model"], "SYNTHETIC served Anthropic");
    assert_eq!(reply["usage"]["cache_read_tokens"], 200);
    assert_eq!(reply["usage"]["cache_write_tokens"], 30);
    let usage = core.usage();
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0]["call_id"], reply["call_id"]);
    assert_eq!(usage[0]["cost_source"], "estimated");
    assert!((usage[0]["cost"].as_f64().unwrap() - 472.5e-6).abs() < 1e-12);
}

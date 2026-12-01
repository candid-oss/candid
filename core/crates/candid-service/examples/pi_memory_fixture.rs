//! Synthetic-only service for the Swift Pi process lifecycle tests.
use candid_service::{
    pi_memory::{MemoryBackend, MemoryBudget, MemoryDestination, MemoryGrant, MemoryTool},
    serve::{ServeOptions, Service},
};
use candid_store::{Result, SourcePolicy, TimelineError, TimelineStore};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};

struct SyntheticBatch {
    staged: Mutex<bool>,
    discarded: PathBuf,
}

impl MemoryBackend for SyntheticBatch {
    fn validate(&self, _: &TimelineStore, grant: &MemoryGrant) -> Result<()> {
        if grant.input_revision != "synthetic-revision-7" {
            return Err(TimelineError::Denied("stale_input".into()));
        }
        Ok(())
    }

    fn tool(
        &self,
        _: &TimelineStore,
        _: &MemoryGrant,
        tool: MemoryTool,
        args: &Value,
    ) -> Result<Value> {
        let mut staged = self.staged.lock().unwrap();
        match tool {
            MemoryTool::MemoryBatch => Ok(json!({
                "blocks":[{"id":"block:synthetic-1","revision":7,"main":"SYNTHETIC_APPROVED_BLOCK"}],
                "candidates":[]
            })),
            MemoryTool::Observe if args["ref"] == "block:synthetic-1" => {
                *staged = true;
                Ok(json!({"staged":1}))
            }
            MemoryTool::FinishMemoryRun if *staged => {
                *staged = false;
                Ok(json!({"published":1,"receipt_id":"synthetic-receipt"}))
            }
            _ => Err(TimelineError::Denied("synthetic_scope".into())),
        }
    }

    fn discard(&self, _: &TimelineStore, _: &MemoryGrant) -> Result<()> {
        *self.staged.lock().unwrap() = false;
        std::fs::write(&self.discarded, b"discarded\n")
            .map_err(|e| TimelineError::InvalidInput(e.to_string()))
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let test_root = PathBuf::from(args.next().expect("private test root"));
    let port: u16 = args.next().expect("loopback model port").parse()?;
    let model = args.next().expect("synthetic model id");
    assert!(
        test_root.starts_with("/tmp")
            && test_root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("candid-pm-")
    );
    assert!([
        "memory-ok",
        "memory-slow",
        "memory-model-budget",
        "memory-tool-budget",
        "memory-no-usage",
        "memory-no-finish",
    ]
    .contains(&model.as_str()));
    let base_url = format!("http://127.0.0.1:{port}/v1");
    let run = test_root.join("run");
    let mut opts = ServeOptions::new(test_root.join("timeline"), &run);
    opts.created_by = "candid/synthetic-test".into();
    opts.socket = Some(run.join("core.sock"));
    opts.power = Some(true);
    opts.workers = 3;
    let service = Service::start(&opts, |_| {})?;
    let (source, lease_expires_ms) = {
        let store = service.core.store.lock().unwrap();
        let source = store.register_source(
            "project.folder",
            "SYNTHETIC_APPROVED",
            &SourcePolicy::default(),
        )?;
        store.register_source(
            "mac.region",
            "SYNTHETIC_WITHHELD",
            &SourcePolicy {
                agent_visible: false,
                ..SourcePolicy::default()
            },
        )?;
        store.model_command(&json!({"action":"save","config":{
            "version":1,
            "providers":[{"provider_id":"mock","name":"synthetic loopback","api":"openai-chat","base_url":base_url,"destination":"on_device","enabled":true,"headers_json":{}}],
            "models":[{"provider_id":"mock","model_id":model}],
            "roles":[{"role":"summary","model":{"provider_id":"mock","model_id":model},"limits_json":{"max_output_tokens":80}}]
        }}))?;
        (source, store.clock.now_ms() + 45_000)
    };
    let mut budget = MemoryBudget {
        wall_seconds: 30,
        ..MemoryBudget::default()
    };
    if model == "memory-model-budget" {
        budget.model_calls = 1;
    }
    if model == "memory-tool-budget" {
        budget.tool_calls = 1;
    }
    let grant = MemoryGrant {
        run_id: "synthetic-memory".into(),
        attempt: 1,
        input_revision: "synthetic-revision-7".into(),
        lease_expires_ms,
        user_requested: false,
        sources: vec![source.clone()],
        provider_id: "mock".into(),
        model_id: model,
        base_url,
        destination: MemoryDestination::VerifiedOnDevice,
        budget,
        prior_usage: Default::default(),
        tools: vec![
            MemoryTool::MemoryBatch,
            MemoryTool::Observe,
            MemoryTool::FinishMemoryRun,
        ],
    };
    let ticket = service.core.offer_pi_memory(
        grant,
        Arc::new(SyntheticBatch {
            staged: Mutex::new(false),
            discarded: test_root.join("discarded"),
        }),
    )?;
    println!(
        "{}",
        json!({"ticket":ticket,"socket":opts.socket,"source_id":source})
    );
    std::io::stdout().flush()?;
    std::io::stdin().read_to_end(&mut Vec::new())?;
    service.stop();
    Ok(())
}

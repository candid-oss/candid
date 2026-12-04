//! The same local media action the App sends, while the real worker is processing a screenshot backlog.
mod support;

use candid_service::{local_request, HttpResponse, LoopbackServer, ServeOptions, Service};
use candid_store::{Clock, SourcePolicy, TimelineStore, uuid_v4};
use serde_json::{Value, json};
use std::{path::Path, sync::{Arc, Mutex, mpsc}, time::{Duration, Instant}};

const BACKLOG: usize = 128;
const TIMEOUT: Duration = Duration::from_secs(12);

fn post(socket: &Path, path: &str, value: Value) -> Value {
    let (status, bytes) = local_request(socket, "POST", path, &serde_json::to_vec(&value).unwrap()).unwrap();
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&bytes));
    serde_json::from_slice(&bytes).unwrap()
}

fn write_wav(path: &Path) {
    // One second of mono 16 kHz PCM, with no real audio.
    let mut header = b"RIFF".to_vec();
    header.extend(32_036u32.to_le_bytes());
    header.extend(b"WAVEfmt ");
    header.extend(16u32.to_le_bytes());
    header.extend([1, 0, 1, 0]);
    header.extend(16_000u32.to_le_bytes());
    header.extend(32_000u32.to_le_bytes());
    header.extend([2, 0, 16, 0]);
    header.extend(b"data");
    header.extend(32_000u32.to_le_bytes());
    for frame in 0..16_000 {
        let amplitude = ((frame % 80) as i16 - 40) * 50;
        header.extend(amplitude.to_le_bytes());
    }
    std::fs::write(path, header).unwrap();
}

#[test]
fn transcription_is_next_after_the_current_frame_with_128_screenshots_queued() {
    let (calls, entered) = mpsc::channel();
    let (release, pause) = mpsc::channel();
    let first = Mutex::new(Some(pause));
    let mut stub = LoopbackServer::start(0, 1, Arc::new(move |request, _| {
        let is_speech = match request.path.as_str() {
            "/v1/audio/transcriptions" => true,
            "/v1/chat/completions" => false,
            path => panic!("unexpected model path {path}"),
        };
        let _ = calls.send(is_speech);
        let gate = first.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.recv_timeout(TIMEOUT);
        }
        let output = if is_speech {
            json!({"text":"SYNTHETIC transcription"})
        } else {
            let excerpt = json!({"kind":"other","title":"","messages":[],"excerpt":""});
            json!({"choices":[{"message":{"content":excerpt.to_string()}}]})
        };
        HttpResponse { status: 200, body: serde_json::to_vec(&output).unwrap() }
    })).unwrap();
    let dir = std::env::temp_dir().join(format!("jq-{}", &uuid_v4()[..8]));
    let root = dir.join("root");
    let socket = dir.join("s");
    let store = TimelineStore::open(&root, "SYNTHETIC", true, Clock::default()).unwrap();
    store.power_declare(Some(true)).unwrap();
    let source = store.register_source("mac.desktop", "SYNTHETIC", &SourcePolicy::new(true, true)).unwrap();
    let mut config = support::model_config(&format!("http://127.0.0.1:{}/v1", stub.port));
    config["models"].as_array_mut().unwrap().push(json!({"provider_id":"stub","model_id":"stub-asr"}));
    store.model_command(&json!({"action":"save","config":config})).unwrap();
    store.save_speech_settings(&json!({"use":"external","model":"sensevoice",
        "external":{"provider_id":"stub","model_id":"stub-asr"}})).unwrap();
    store.workflow_command(&json!({"action":"settings","settings":{"version":1,"automatic":false,"titles":false,"summary":false}})).unwrap();
    let mut features = store.feature_settings().unwrap();
    for (name, value) in features["items"].as_object_mut().unwrap() {
        value["enabled"] = json!(matches!(name.as_str(), "screen-excerpt" | "transcribe"));
        if name == "screen-excerpt" { value["sources"] = json!(["*"]); }
    }
    store.save_feature_settings(&features).unwrap();
    store.excerpt_scan().unwrap();

    let path = dir.join("SYNTHETIC.wav");
    write_wav(&path);
    let recording = uuid_v4();
    store.media_command(&json!({"action":"import","id":recording,"filename":"SYNTHETIC.wav","source":"import","kind":"audio","path":path})).unwrap();

    let day = store.clock.iso(store.clock.now_ms())[..10].to_owned();
    let image = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/lifecycle/screenshot.jpg");
    let events: Vec<_> = (0..BACKLOG).map(|i| json!({
        "source_key":format!("synthetic-{i}"),"kind":"screen.shot","day":1,"at":"12:00",
        "app_name":"SYNTHETIC editor","title":format!("SYNTHETIC window {i}"),
        "ocr":"SYNTHETIC line 1\nSYNTHETIC line 2"
    })).collect();
    let world = json!({"threads":[],"events":events});
    for (_, mut batch) in support::day_batches(&world, 1, &[day], &source, &image, &store) {
        for event in &mut batch.events { event.start_ms = Some(store.clock.now_ms()); }
        store.ingest(&batch).unwrap();
    }
    assert_eq!(store.excerpt_scan().unwrap()["queued"], BACKLOG);
    drop(store);

    let mut options = ServeOptions::new(root, dir.join("run"));
    options.power = Some(true);
    options.socket = Some(socket.clone());
    let service = Service::start(&options, |_| {}).unwrap();
    assert!(!entered.recv_timeout(TIMEOUT).unwrap(), "first model call must be a screenshot");
    let item = post(&socket, "/local/media", json!({"action":"recognize","id":recording,"mode":"quick"}));
    assert_eq!(item["id"], recording);
    let pending = service.store.lock().unwrap().raw_db().scalar(
        "SELECT COUNT(*) FROM jobs WHERE kind='screen.excerpt' AND state='queued'", &[]).unwrap();
    assert_eq!(pending, (BACKLOG - 1) as i64);
    release.send(()).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    let mut screenshots_before_speech = 1;
    while !entered.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap() {
        screenshots_before_speech += 1;
    }
    loop {
        let item = post(&socket, "/local/media", json!({"action":"item","id":recording}));
        if item["processing_status"] == "ready" {
            assert_eq!(item["segments"][0]["text"], "SYNTHETIC transcription");
            break;
        }
        assert!(Instant::now() < deadline, "transcription did not finish: {item}");
        std::thread::sleep(Duration::from_millis(10));
    }
    service.stop();
    stub.stop();
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(screenshots_before_speech, 1, "transcription must start at the next job boundary ({pending} screenshots still queued)");
}

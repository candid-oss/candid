//! The built-in speech engine (ADR-026) against synthetic audio and a fake speech server: downloads from a loopback
//! stub (checked by SHA-256), recordings waiting for a model, whole recordings in saved windows stitched into one
//! transcript, and voice input. The fake server is this test binary itself, started by the core through a small
//! script in the runtime folder exactly as the real `*_server` programs are; no real model runs.
use candid_service::speech::{next_window, WINDOW_OVERLAP_SECONDS, WINDOW_SECONDS};
use candid_service::*;
use candid_store::*;
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[test]
fn windows_cover_the_recording_with_overlap_and_no_tiny_tail() {
    assert_eq!(next_window(None, 240.0, WINDOW_SECONDS), Some((0.0, 240.0)));
    assert_eq!(next_window(Some(240.0), 240.0, WINDOW_SECONDS), None);
    // A recording slightly over one window stays one call instead of leaving a two-minute tail.
    assert_eq!(next_window(None, 700.0, WINDOW_SECONDS), Some((0.0, 700.0)));
    let total = 3600.0;
    let (mut end, mut windows) = (None, vec![]);
    while let Some(w) = next_window(end, total, WINDOW_SECONDS) {
        windows.push(w);
        end = Some(w.1);
    }
    assert_eq!(windows.first().unwrap().0, 0.0);
    assert_eq!(windows.last().unwrap().1, total);
    for pair in windows.windows(2) {
        assert!((pair[0].1 - pair[1].0 - WINDOW_OVERLAP_SECONDS).abs() < 1e-9, "{pair:?}");
    }
    assert!(windows.iter().all(|(a, b)| b - a <= 12.0 * 60.0));
}

// ---------------------------------------------------------------------------------------------------------------
// The fake speech server: runs when the core starts `<runtime>/<model>_server`, a script that re-enters this
// binary with FAKE_SPEECH_SERVER set. It prints the ready line, answers `/v1/audio/transcriptions` and exits when
// its stdin closes, like the real servers in `--supervised` mode.

#[test]
fn fake_speech_server() {
    if std::env::var_os("FAKE_SPEECH_SERVER").is_none() { return; }
    let args = std::env::var("FAKE_ARGS").unwrap_or_default();
    let kind = args.split_whitespace().skip_while(|a| *a != "--model-kind").nth(1).unwrap_or("").to_string();
    let log = PathBuf::from(std::env::var("FAKE_LOG").unwrap());
    let dense = PathBuf::from(std::env::var("FAKE_DENSE").unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    // libtest has already written "test fake_speech_server ... " without a line end.
    println!();
    println!("{}", json!({"event":"ready","host":"127.0.0.1","port":listener.local_addr().unwrap().port(),"model_name":format!("fake-{kind}"),"server_pid":std::process::id()}));
    std::io::stdout().flush().unwrap();
    std::thread::spawn(|| {
        // `--supervised`: the end of stdin (or a shutdown command) ends the server.
        for line in std::io::stdin().lock().lines() {
            if line.map_or(true, |l| l.contains("shutdown")) { std::process::exit(0); }
        }
        std::process::exit(0);
    });
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { break };
        let (head, body) = read_request(&mut stream);
        if !head.starts_with("POST /v1/audio/transcriptions") { respond(&mut stream, 404, json!({})); continue; }
        let riff = body.windows(4).position(|w| w == b"RIFF").unwrap();
        let seconds = u32::from_le_bytes(body[riff + 40..riff + 44].try_into().unwrap()) as f64 / 32000.0;
        let text = String::from_utf8_lossy(&body).to_string();
        let tokens = text.split("name=\"max_new_tokens\"\r\n\r\n").nth(1).and_then(|s| s.split("\r\n").next()).map(str::to_string);
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&log).unwrap();
        writeln!(f, "{}", json!({"kind":kind,"seconds":seconds,"max_new_tokens":tokens})).unwrap();
        if kind.starts_with("moss") && dense.exists() {
            let _ = std::fs::remove_file(&dense);
            respond(&mut stream, 400, json!({"detail":"too long"}));
            continue;
        }
        if kind.starts_with("moss") {
            // Two people taking turns every 20 seconds; window starts are multiples of 40 s in these tests, so the
            // same person keeps the same local label in every window.
            let mut segments = vec![];
            let mut t = 0.0;
            while t + 9.0 <= seconds {
                let who = if ((t / 20.0) as i64) % 2 == 0 { "S01" } else { "S02" };
                segments.push(json!({"start":t+1.0,"end":t+9.0,"speaker":who,"text":format!("[{who}]SYNTHETIC {who} 说话")}));
                t += 20.0;
            }
            respond(&mut stream, 200, json!({"text":"","segments":segments}));
        } else {
            respond(&mut stream, 200, json!({"text":"SYNTHETIC 文字"}));
        }
    }
}

fn read_request(stream: &mut std::net::TcpStream) -> (String, Vec<u8>) {
    let mut b = Vec::new();
    let mut tmp = [0; 65536];
    loop {
        let n = stream.read(&mut tmp).unwrap_or(0);
        if n == 0 { return (String::from_utf8_lossy(&b).to_string(), vec![]); }
        b.extend(&tmp[..n]);
        if let Some(i) = b.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&b[..i]).to_string();
            let len = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").and_then(|s| s.trim().parse::<usize>().ok())).unwrap_or(0);
            if b.len() >= i + 4 + len { return (head, b[i + 4..i + 4 + len].to_vec()); }
        }
    }
}

fn respond(stream: &mut std::net::TcpStream, status: u16, v: Value) {
    let b = v.to_string();
    let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len());
}

// ---------------------------------------------------------------------------------------------------------------
// One speech folder, catalogue and file server for the whole binary (the engine is one per process, as in the app).

struct World {
    dir: PathBuf,
    log: PathBuf,
    dense: PathBuf,
    /// Requests the file server saw: path.
    fetched: &'static Mutex<Vec<String>>,
    moss_resume: &'static Mutex<Option<usize>>,
    pause_moss: &'static Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

fn sha(bytes: &[u8]) -> String { sha256_hex(bytes) }

fn world() -> &'static World {
    static WORLD: OnceLock<World> = OnceLock::new();
    WORLD.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("speech-{}", &uuid_v4()[..8]));
        std::fs::create_dir_all(&dir).unwrap();
        let (log, dense) = (dir.join("requests.jsonl"), dir.join("dense-once"));
        // The runtime archive: one script per server, under the same prefix as the real release.
        let exe = std::env::current_exe().unwrap();
        let pack = dir.join("pack/Voxt.app/Contents/Resources/omni/bin");
        std::fs::create_dir_all(&pack).unwrap();
        let script = format!("#!/bin/sh\nFAKE_SPEECH_SERVER=1 FAKE_ARGS=\"$*\" FAKE_LOG='{}' FAKE_DENSE='{}' exec '{}' --exact fake_speech_server --nocapture --test-threads=1\n",
            log.display(), dense.display(), exe.display());
        for name in ["sensevoice_server", "moss_transcribe_diarize_server"] { std::fs::write(pack.join(name), &script).unwrap(); }
        std::fs::write(pack.join("libmlx.dylib"), b"SYNTHETIC").unwrap();
        let status = std::process::Command::new("tar").arg("-czf").arg(dir.join("runtime.tar.gz")).arg("-C").arg(dir.join("pack")).arg("Voxt.app").status().unwrap();
        assert!(status.success());
        let archive = std::fs::read(dir.join("runtime.tar.gz")).unwrap();
        let files: Vec<(String, Vec<u8>)> = vec![
            ("runtime.tar.gz".into(), archive.clone()),
            ("SYNTHETIC/sense/resolve/r1/model.safetensors".into(), b"SYNTHETIC sensevoice weights".to_vec()),
            ("SYNTHETIC/sense/resolve/r1/config.json".into(), b"{}".to_vec()),
            ("SYNTHETIC/moss/resolve/r2/model.safetensors".into(), vec![7u8; 300_000]),
            // Served with different bytes than the catalogue says: the download must refuse it.
            ("SYNTHETIC/broken/resolve/r3/model.safetensors".into(), b"THE REAL WEIGHTS".to_vec()),
        ];
        let fetched: &'static Mutex<Vec<String>> = Box::leak(Box::default());
        let moss_resume: &'static Mutex<Option<usize>> = Box::leak(Box::default());
        let pause_moss: &'static Mutex<Option<std::sync::mpsc::Receiver<()>>> = Box::leak(Box::default());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let served = files.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let (head, _) = read_request(&mut stream);
                let path = head.split_whitespace().nth(1).unwrap_or("/").trim_start_matches('/').to_string();
                fetched.lock().unwrap().push(path.clone());
                match served.iter().find(|(p, _)| *p == path) {
                    Some((_, bytes)) => {
                        if path == "SYNTHETIC/moss/resolve/r2/model.safetensors" {
                            let start = head.lines().filter_map(|line| line.split_once(':'))
                                .find(|(key, _)| key.eq_ignore_ascii_case("range"))
                                .and_then(|(_, value)| value.trim().strip_prefix("bytes=")?.strip_suffix('-')?.parse::<usize>().ok());
                            if let Some(start) = start {
                                *moss_resume.lock().unwrap() = Some(start);
                                let end = bytes.len() - 1;
                                let _ = write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len(), bytes.len() - start);
                                let _ = stream.write_all(&bytes[start..]);
                                continue;
                            }
                            let pause = pause_moss.lock().unwrap().take();
                            if let Some(pause) = pause {
                                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
                                let _ = stream.write_all(&bytes[..4096]);
                                let _ = pause.recv_timeout(Duration::from_secs(10));
                                let _ = stream.write_all(&bytes[4096..]);
                                continue;
                            }
                        }
                        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
                        let _ = stream.write_all(bytes);
                    }
                    None => { let _ = write!(stream, "HTTP/1.1 404 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"); }
                }
            }
        });
        let file = |name: &str, bytes: &[u8]| json!({"path":name,"size":bytes.len(),"sha256":sha(bytes)});
        let catalog = json!({"format":"candid-speech-catalog/1",
            "runtime":{"version":"SYNTHETIC 1","url":format!("{base}/runtime.tar.gz"),"sha256":sha(&archive),"size":archive.len(),
                "prefix":"Voxt.app/Contents/Resources/omni/bin/","files":["sensevoice_server","moss_transcribe_diarize_server","libmlx.dylib"],"unpacked_size":1000},
            "hub":base,
            "models":[
                {"id":"sensevoice","name":"SenseVoice","kind":"sensevoice","binary":"sensevoice_server","speakers":false,"chunk_seconds":30,"repo":"SYNTHETIC/sense","revision":"r1",
                 "files":[file("model.safetensors", b"SYNTHETIC sensevoice weights"), file("config.json", b"{}")]},
                {"id":"qwen3-asr","name":"Qwen3-ASR","kind":"qwen3_asr","binary":"qwen3_asr_server","speakers":false,"chunk_seconds":60,"repo":"SYNTHETIC/broken","revision":"r3",
                 "files":[file("model.safetensors", b"the real weights")]},
                {"id":"moss","name":"MOSS","kind":"moss_transcribe_diarize","binary":"moss_transcribe_diarize_server","speakers":true,"chunk_seconds":600,"repo":"SYNTHETIC/moss","revision":"r2",
                 "files":[file("model.safetensors", &vec![7u8; 300_000])]}
            ]});
        std::fs::write(dir.join("catalog.json"), catalog.to_string()).unwrap();
        // Set once, before any core starts in this process.
        unsafe {
            std::env::set_var("CANDID_SPEECH_CATALOG", dir.join("catalog.json"));
            std::env::set_var("CANDID_SPEECH_DIR", dir.join("speech"));
        }
        World { dir, log, dense, fetched, moss_resume, pause_moss }
    })
}

/// The tests here share one engine and one fake server; they take turns.
fn turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|p| p.into_inner())
}

fn requests() -> Vec<Value> {
    std::fs::read_to_string(&world().log).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn synthetic_wav(path: &Path, seconds: u32) {
    let frames = seconds * 16000;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + frames * 2).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1, 0, 1, 0]);
    wav.extend(16000u32.to_le_bytes());
    wav.extend(32000u32.to_le_bytes());
    wav.extend([2, 0, 16, 0]);
    wav.extend(b"data");
    wav.extend((frames * 2).to_le_bytes());
    for i in 0..frames {
        wav.extend((((i % 160) as i16 - 80) * 50).to_le_bytes());
    }
    std::fs::write(path, wav).unwrap();
}

struct Running {
    service: Option<Service>,
    socket: PathBuf,
}

impl Running {
    fn start(root: &Path, _run: &Path) -> Running {
        // Unix socket paths are short: the run folder sits directly in the temp folder.
        let run = std::env::temp_dir().join(format!("sp-{}", &uuid_v4()[..8]));
        let mut options = ServeOptions::new(root.to_path_buf(), run.clone());
        options.power = Some(true);
        options.socket = Some(run.join("core.sock"));
        Running { service: Some(Service::start(&options, |_| {}).unwrap()), socket: run.join("core.sock") }
    }
    fn raw(&self, path: &str, body: &[u8]) -> (u16, Value) {
        let (status, data) = local_request(&self.socket, "POST", path, body).unwrap();
        (status, serde_json::from_slice(&data).unwrap_or(Value::Null))
    }
    fn get(&self, path: &str, v: Value) -> Value { self.raw(path, &serde_json::to_vec(&v).unwrap()).1 }
    fn jobs(&self, kind: &str) -> Vec<Value> {
        self.get("/local/jobs", json!({"action":"list"}))["jobs"].as_array().unwrap().iter().filter(|j| j["kind"] == kind).cloned().collect()
    }
    fn wait_done(&self, id: &Value) -> Value {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let state = self.get("/local/jobs", json!({"action":"get","id":id}));
            assert!(state["state"] != "failed" && state["state"] != "cancelled", "{state}");
            if state["state"] == "done" { return state; }
            assert!(Instant::now() < deadline, "recording job did not finish: {state}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    /// Downloads a model through the local channel and waits until it is ready (or failed).
    fn download(&self, model: &str) -> Value {
        self.get("/local/speech", json!({"action":"download","model":model}));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let status = self.get("/local/speech", json!({"action":"status"}));
            let m = status["models"].as_array().unwrap().iter().find(|m| m["id"] == model).unwrap().clone();
            if m["state"] == "ready" || m["state"] == "failed" { return m; }
            assert!(Instant::now() < deadline, "download did not finish: {m}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(s) = self.service.take() { s.stop(); }
    }
}

fn library(name: &str) -> (PathBuf, TimelineStore) {
    let dir = world().dir.join(format!("{name}-{}", &uuid_v4()[..8]));
    std::fs::create_dir_all(&dir).unwrap();
    let store = TimelineStore::open(&dir.join("root"), name, true, Clock::default()).unwrap();
    store.power_declare(Some(true)).unwrap();
    (dir, store)
}

fn ensure_downloaded(core: &Running, model: &str) {
    let m = core.download(model);
    assert_eq!(m["state"], "ready", "{m}");
}

#[test]
fn external_dictation_checks_permission_and_budget_before_upload_and_accounts_attempts() {
    let _turn = turn();
    let (dir, store) = library("external-dictation");
    drop(store);
    let core = Running::start(&dir.join("root"), &dir.join("run"));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let path = "/local/speech/transcribe?engine=external&provider_id=fixture&model_id=synthetic%2Bspeech%2F1";
    let file = dir.join("clip.wav");
    synthetic_wav(&file, 1);
    let wav = std::fs::read(file).unwrap();
    let set = |address: &str, destination: &str| {
        let config = json!({"version":1,"roles":[],"models":[],"providers":[{"provider_id":"fixture",
            "name":"SYNTHETIC speech","api":"openai-chat","enabled":true,"base_url":address,
            "destination":destination,"secret_ref":"synthetic-ref","headers_json":{"X-Synthetic":"fixture"}}]});
        assert_eq!(core.get("/local/models", json!({"action":"save","config":config})), config);
    };
    let denied = |status, reason| {
        let (code, response) = core.raw(path, &wav);
        assert_eq!((code, response["error"]["code"].as_str()), (status, Some(reason)), "{response}");
    };
    // A configured model cannot send microphone data to an unapproved provider or mislabel it as local.
    set("https://speech.example.invalid/v1", "cloud");
    let approval = |allowed| core.get("/local/workflows", json!({"action":"authorize","provider_id":"fixture","source":"mac_microphone","allowed":allowed}));
    assert_eq!(approval(true)["saved"], true);
    assert_eq!(approval(false)["saved"], true);
    denied(403, "waiting_authorization");
    set("https://speech.example.invalid/v1", "on_device");
    denied(403, "waiting_authorization");
    set(&endpoint, "cloud"); // Explicit cloud destination, exercised against a loopback model stub.
    denied(403, "waiting_authorization");
    assert_eq!(core.get("/local/models/authorize", json!({"secrets":{"synthetic-ref":"synthetic-bearer"}}))["authorized"], true);
    let budget = |limit| core.get("/local/models", json!({"action":"set_budget","limit_usd":limit}));
    budget(json!(0));
    denied(409, "waiting_global_budget");
    budget(json!(3));
    denied(409, "waiting_global_budget_cost_unknown");
    budget(Value::Null);
    assert_eq!(core.raw(path, b"not audio").0, 400);
    let usage = || core.get("/local/models", json!({"action":"usage"}))["calls"].as_array().unwrap().clone();
    assert!(usage().is_empty());
    listener.set_nonblocking(true).unwrap();
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    listener.set_nonblocking(false).unwrap();
    let uploaded = wav.clone();
    let server = std::thread::spawn(move || {
        for (status, reply) in [
            (200, json!({"text":"SYNTHETIC dictation","usage":{"cost":0.02,"currency":"USD"}})),
            (429, json!({"error":"synthetic-bearer"})),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let (headers, body) = read_request(&mut stream);
            assert!(headers.starts_with("POST /v1/audio/transcriptions HTTP/1.1"));
            assert!(headers.to_lowercase().contains("authorization: bearer synthetic-bearer"));
            assert!(headers.to_lowercase().contains("x-synthetic: fixture"));
            let text = String::from_utf8_lossy(&body);
            assert!(text.contains("name=\"model\"\r\n\r\nsynthetic+speech/1"), "{text:.200}");
            assert!(text.contains("filename=\"voice.wav\""));
            assert!(body.windows(uploaded.len()).any(|clip| clip == uploaded.as_slice()));
            respond(&mut stream, status, reply);
        }
    });
    let (status, result) = core.raw(path, &wav);
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["text"], "SYNTHETIC dictation");
    denied(503, "http_429");
    server.join().unwrap();
    let rows = usage();
    assert_eq!(rows.len(), 2);
    let success = rows.iter().find(|r| r["call_id"] == result["call_id"]).unwrap();
    assert_eq!(success["status"], "ok");
    assert_eq!(success["feature"], "speech.dictate");
    assert_eq!(success["destination"], "cloud");
    assert_eq!(success["client"], "app");
    assert_eq!(success["cost"], 0.02);
    assert!(rows.iter().any(|r| r["status"] == "error" && r["error_code"] == "http_429"));
    assert!(!json!(rows).to_string().contains("synthetic-bearer"));
}

#[test]
fn an_external_recording_requires_its_source_approval_and_an_affordable_route() {
    let (dir, store) = library("external-recording");
    let audio = dir.join("SYNTHETIC.wav");
    synthetic_wav(&audio, 1);
    let config = json!({"version":1,"roles":[],"models":[],"providers":[{"provider_id":"fixture",
        "name":"SYNTHETIC speech","api":"openai-chat","enabled":true,
        "base_url":"https://speech.example.invalid/v1","destination":"cloud"}]});
    store.model_command(&json!({"action":"save","config":config})).unwrap();
    let mut features = store.feature_settings().unwrap();
    features["items"]["transcribe"]["allow_remote"] = json!(true);
    store.save_feature_settings(&features).unwrap();
    store.save_speech_settings(&json!({"use":"external","external":{"provider_id":"fixture","model_id":"speech"}})).unwrap();
    let id = uuid_v4();
    store.media_command(&json!({"action":"import","id":id,"filename":"SYNTHETIC.wav","source":"import","kind":"audio","path":audio})).unwrap();
    let mut job = store.enqueue_recording(&id, "quick").unwrap();
    job["manual"] = json!(true);
    let allow = |source| store.workflow_command(&json!({"action":"authorize","source":source,"provider_id":"fixture","allowed":true})).unwrap();
    allow("mac_microphone");
    assert!(store.workflow_prepare(&job).unwrap_err().message().ends_with("waiting_authorization"));
    allow("import");
    let prepared = store.workflow_prepare(&job).unwrap();
    for (cap, reason) in [(0, "waiting_global_budget"), (3, "waiting_global_budget_cost_unknown")] {
        store.model_command(&json!({"action":"set_budget","limit_usd":cap})).unwrap();
        assert!(store.workflow_spending_check(&prepared).unwrap_err().message().ends_with(reason));
    }
    store.model_command(&json!({"action":"set_budget","limit_usd":null})).unwrap();
    assert!(store.workflow_spending_check(&prepared).is_ok());
    assert_eq!(store.model_command(&json!({"action":"usage"})).unwrap()["calls"], json!([]));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn models_download_only_when_asked_and_every_file_is_checked() {
    let _turn = turn();
    let w = world();
    let (dir, store) = library("speech-download");
    drop(store);
    let before = w.fetched.lock().unwrap().len();
    let core = Running::start(&dir.join("root"), &dir.join("run"));
    // Starting the core fetches nothing.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(w.fetched.lock().unwrap().len(), before);
    // The process shares downloaded artifacts across tests. Force this test's own first downloads
    // so its accounting assertions refer to actual work performed for this library.
    for model in ["sensevoice", "moss"] {
        let body = json!({"action":"delete","model":model});
        assert_eq!(core.raw("/local/speech", body.to_string().as_bytes()).0, 200);
    }
    let status = core.get("/local/speech", json!({"action":"status"}));
    let names: Vec<_> = status["models"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(names, ["sensevoice", "qwen3-asr", "moss"]);
    // The download source is a visible choice; a catalogue with only a hub offers that one.
    assert_eq!(status["sources"][0]["id"], "huggingface");
    assert_eq!(status["source"], "huggingface");
    assert_eq!(status["settings"]["model"], "moss", "a new library transcribes with speakers once MOSS is there");
    if status["runtime"]["ready"] == false {
        // The first download also brings the runtime; its size is part of what the button says.
        let sense = &status["models"][0];
        assert!(sense["download_bytes"].as_u64().unwrap() > sense["size_bytes"].as_u64().unwrap());
    }
    ensure_downloaded(&core, "sensevoice");
    let speech = w.dir.join("speech");
    assert!(speech.join("models/sensevoice/r1/model.safetensors").is_file());
    assert!(std::fs::read_dir(speech.join("runtime")).unwrap().flatten().any(|d| d.path().join("sensevoice_server").is_file()));
    // A file that does not match the catalogue is refused and leaves nothing usable behind.
    let broken = core.download("qwen3-asr");
    assert_eq!(broken["state"], "failed");
    assert!(broken["error"].as_str().unwrap().contains("校验"), "{broken}");
    assert!(!speech.join("models/qwen3-asr/r3/model.safetensors").exists());
    let status = core.get("/local/speech", json!({"action":"status"}));
    assert_eq!(status["voice_input_model"], "sensevoice");
    // Deleting a model removes its files.
    core.get("/local/speech", json!({"action":"cancel","model":"qwen3-asr"}));
    ensure_downloaded(&core, "moss");
    let after = core.get("/local/speech", json!({"action":"delete","model":"moss"}));
    assert_eq!(after["models"][2]["state"], "not_downloaded");
    assert!(!speech.join("models/moss").exists());
    // Each finished download is one ledger entry.
    let jobs = core.jobs("speech.download");
    assert!(jobs.len() >= 2 && jobs.iter().all(|j| j["state"] == "done"), "{jobs:?}");
}

#[test]
fn cancelling_a_download_preserves_its_bytes_and_restart_resumes_from_that_range() {
    let _turn = turn();
    let w = world();
    let (dir, store) = library("speech-cancel");
    drop(store);
    let core = Running::start(&dir.join("root"), &dir.join("run"));
    ensure_downloaded(&core, "sensevoice");
    core.get("/local/speech", json!({"action":"delete","model":"moss"}));
    let (release, paused) = std::sync::mpsc::channel();
    *w.pause_moss.lock().unwrap() = Some(paused);
    *w.moss_resume.lock().unwrap() = None;
    core.get("/local/speech", json!({"action":"download","model":"moss"}));
    let partial = w.dir.join("speech/downloads/moss-model.safetensors.partial");
    let deadline = Instant::now() + Duration::from_secs(8);
    while std::fs::metadata(&partial).map(|m| m.len()).unwrap_or(0) != 4096 {
        assert!(Instant::now() < deadline, "fixture never paused with a partial download");
        std::thread::sleep(Duration::from_millis(10));
    }
    let deleted = core.raw("/local/speech", br#"{"action":"delete","model":"moss"}"#);
    assert_eq!(deleted.0, 409, "{deleted:?}");
    core.get("/local/speech", json!({"action":"cancel","model":"moss"}));
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let status = core.get("/local/speech", json!({"action":"status"}));
        if status["models"][2]["state"] == "not_downloaded" { break; }
        assert!(Instant::now() < deadline, "cancel did not settle: {status}");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(std::fs::read(&partial).unwrap(), vec![7; 4096]);
    drop(core);

    let core = Running::start(&dir.join("root"), &dir.join("run"));
    ensure_downloaded(&core, "moss");
    assert_eq!(*w.moss_resume.lock().unwrap(), Some(4096));
    assert!(!partial.exists());
    let installed = w.dir.join("speech/models/moss/r2/model.safetensors");
    assert_eq!(std::fs::read(installed).unwrap(), vec![7; 300_000]);
    let before = w.fetched.lock().unwrap().len();
    ensure_downloaded(&core, "moss");
    assert_eq!(w.fetched.lock().unwrap().len(), before, "already verified model needs no new download");
}

#[test]
fn a_recording_waits_for_a_speech_model_instead_of_failing_and_runs_once_it_is_downloaded() {
    let _turn = turn();
    let (dir, store) = library("speech-waiting");
    store.workflow_command(&json!({"action":"settings","settings":{"version":1,"automatic":true,"titles":false,"summary":false}})).unwrap();
    // A model nobody downloaded in this process yet is chosen.
    store.save_speech_settings(&json!({"use":"builtin","model":"qwen3-asr"})).unwrap();
    let audio = dir.join("SYNTHETIC-20s.wav");
    synthetic_wav(&audio, 20);
    let id = uuid_v4();
    store.media_command(&json!({"action":"import","id":id,"filename":"SYNTHETIC.wav","source":"import","kind":"audio","path":audio})).unwrap();
    store.media_command(&json!({"action":"recognize","id":id,"mode":"quick"})).unwrap();
    drop(store);
    let core = Running::start(&dir.join("root"), &dir.join("run"));
    let deadline = Instant::now() + Duration::from_secs(10);
    let item = loop {
        let item = core.get("/local/media", json!({"action":"item","id":id}));
        if item["processing"]["reason"] == "waiting_speech_model" { break item; }
        assert!(Instant::now() < deadline, "the job should wait for the model: {}", item["processing"]);
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(item["processing"]["state"], "queued");
    assert_eq!(item["processing"]["action"], "download_speech_model");
    // Waiting is not a failure and repeats nothing.
    std::thread::sleep(Duration::from_millis(500));
    assert!(core.jobs(RECORDING_JOB).iter().all(|j| j["state"] == "queued"), "{:?}", core.jobs(RECORDING_JOB));
    // Choosing a downloaded model lets it run.
    ensure_downloaded(&core, "sensevoice");
    core.get("/local/speech", json!({"action":"select","use":"builtin","model":"sensevoice"}));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let item = core.get("/local/media", json!({"action":"item","id":id}));
        if item["processing_status"] == "ready" {
            assert_eq!(item["segments"][0]["text"], "SYNTHETIC 文字");
            break;
        }
        assert!(Instant::now() < deadline, "not transcribed: {}", item["processing"]);
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_long_recording_is_processed_in_saved_windows_and_shown_as_one_transcript() {
    let _turn = turn();
    let w = world();
    let (dir, store) = library("speech-long");
    let audio = dir.join("SYNTHETIC-13min.wav");
    synthetic_wav(&audio, 13 * 60);
    store.workflow_command(&json!({"action":"settings","settings":{"version":1,"automatic":false,"titles":false,"summary":false}})).unwrap();
    store.save_speech_settings(&json!({"use":"builtin","model":"moss"})).unwrap();
    let id = uuid_v4();
    store.media_command(&json!({"action":"import","id":id,"filename":"SYNTHETIC.wav","source":"import","kind":"audio","path":audio})).unwrap();
    drop(store);
    let core = Running::start(&dir.join("root"), &dir.join("run"));
    ensure_downloaded(&core, "moss");
    std::fs::write(&w.dense, b"1").unwrap();
    let before = requests().len();
    core.get("/local/media", json!({"action":"recognize","id":id,"mode":"conversation"}));
    let job = core.jobs(RECORDING_JOB).into_iter().next().unwrap();
    let finished = core.wait_done(&job["id"]);
    let calls: Vec<Value> = requests()[before..].to_vec();
    // The first ten-minute window was refused; the job halved the window and went on.
    assert!((calls[0]["seconds"].as_f64().unwrap() - 600.0).abs() < 0.01, "{calls:?}");
    let saved = finished["checkpoint"]["speaker_windows"]["windows"].as_array().unwrap();
    let spans: Vec<(f64, f64)> = saved.iter().map(|w| (w["start"].as_f64().unwrap(), w["end"].as_f64().unwrap())).collect();
    assert_eq!(spans, vec![(0.0, 300.0), (240.0, 540.0), (480.0, 780.0)]);
    assert_eq!(calls.len(), 4);
    assert!(calls.iter().all(|c| c["kind"] == "moss_transcribe_diarize" && c["max_new_tokens"].is_string()));
    let item = core.get("/local/media", json!({"action":"item","id":id}));
    let segments = item["segments"].as_array().unwrap();
    assert_eq!(item["processing_status"], "ready");
    assert_eq!(item["processing_mode"], "conversation");
    // Labels joined across windows: two people for the whole recording, each overlap's speech once.
    assert_eq!(item["speaker_grouping"]["speaker_count"], 2, "{}", item["speaker_grouping"]);
    let starts: Vec<f64> = segments.iter().map(|s| s["start_seconds"].as_f64().unwrap()).collect();
    assert!(starts.windows(2).all(|p| p[1] > p[0]), "no line twice: {starts:?}");
    assert_eq!(segments.len(), 39);
    assert!(segments.iter().all(|s| !s["text"].as_str().unwrap().contains("[S0")), "labels leave the text");
    // Each window is one call in the ledger.
    let usage = core.get("/local/models", json!({"action":"usage"}));
    assert_eq!(usage["calls"].as_array().unwrap().iter().filter(|c| c["feature"] == "transcribe").count(), 4);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(core.jobs(RECORDING_JOB).len(), 1, "nothing asks for it again");
}

const RECORDING: &str = "60000000-0000-4000-8000-000000000001";

fn part_json(dir: &Path, index: u32) -> Value {
    let path = dir.join(format!("SYNTHETIC-part-{index}.wav"));
    synthetic_wav(&path, 30);
    json!({"action":"import","id":format!("60000000-0000-4000-8000-0000000001{index:02}"),"filename":"SYNTHETIC.wav","kind":"audio","source":"mac_microphone","path":path,
        "occurred_at":"2026-11-12T00:00:00Z",
        "recording":{"recording_id":RECORDING,"segment_index":index,"sample_start":index*30*16000,"sample_count":30*16000,"sample_rate":16000,"recording_started_at":"2026-11-12T00:00:00Z"}})
}

#[test]
fn one_recording_is_one_job_after_it_stops_and_nothing_heavy_runs_while_recording() {
    let _turn = turn();
    let (dir, store) = library("speech-one");
    store.workflow_command(&json!({"action":"settings","settings":{"version":1,"automatic":true,"titles":false,"summary":false}})).unwrap();
    store.save_speech_settings(&json!({"use":"builtin","model":"sensevoice"})).unwrap();
    store.media_command(&part_json(&dir, 0)).unwrap();
    store.media_command(&json!({"action":"state","id":RECORDING,"state":"recording"})).unwrap();
    drop(store);
    let core = Running::start(&dir.join("root"), &dir.join("run"));
    ensure_downloaded(&core, "sensevoice");
    let before = requests().len();
    // Files of earlier app versions arriving while recording: none is transcribed on its own.
    for index in 1..3 { core.get("/local/media", part_json(&dir, index)); }
    std::thread::sleep(Duration::from_millis(1500));
    let heavy: Vec<Value> = core.jobs(RECORDING_JOB).into_iter().filter(|j| j["state"] != "cancelled").collect();
    assert!(heavy.is_empty(), "no transcription while recording: {heavy:?}");
    assert_eq!(requests().len(), before, "no model call while recording");
    core.get("/local/media", json!({"action":"state","id":RECORDING,"state":"stopped"}));
    let deadline = Instant::now() + Duration::from_secs(30);
    let job = loop {
        if let Some(j) = core.jobs(RECORDING_JOB).into_iter().find(|j| j["state"] == "done") { break j; }
        assert!(Instant::now() < deadline, "no recording job finished: {:?}", core.jobs(RECORDING_JOB));
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(job["input_ref"], RECORDING);
    assert!(job["config_version"].as_str().unwrap().starts_with("recording/1:quick:"));
    // The 90-second recording in 30-second pieces of the text-only model.
    let calls = &requests()[before..];
    assert_eq!(calls.iter().map(|c| c["seconds"].as_f64().unwrap().round() as i64).collect::<Vec<_>>(), [30, 30, 30], "{calls:?}");
    let item = core.get("/local/media", json!({"action":"item","id":RECORDING}));
    assert_eq!(item["processing_status"], "ready");
    assert_eq!(item["processing_mode"], "quick");
    assert_eq!(item["segments"].as_array().unwrap().len(), 3);
    assert!(item["segments"][0]["speaker"].is_null());
    assert_eq!(core.jobs(RECORDING_JOB).into_iter().filter(|j| j["state"] != "cancelled").count(), 1);
}

#[test]
fn a_restarted_job_resumes_after_its_saved_windows() {
    let _turn = turn();
    let (dir, store) = library("speech-resume");
    let audio = dir.join("SYNTHETIC-13min.wav");
    synthetic_wav(&audio, 13 * 60);
    store.workflow_command(&json!({"action":"settings","settings":{"version":1,"automatic":false,"titles":false,"summary":false}})).unwrap();
    store.save_speech_settings(&json!({"use":"builtin","model":"moss"})).unwrap();
    store.set_speech_installed(&["moss".into()]).unwrap();
    let id = uuid_v4();
    store.media_command(&json!({"action":"import","id":id,"filename":"SYNTHETIC.wav","source":"import","kind":"audio","path":audio})).unwrap();
    let job = store.enqueue_recording(&id, "conversation").unwrap();
    let r = store.workflow_prepare(&job).unwrap();
    // An earlier attempt finished the first window before the core was interrupted.
    let producer = json!({"model_id":"SYNTHETIC/moss","model_revision":"r2","processor_version":"candid-speech/1"});
    let first = json!({"start":0.0,"end":600.0,"result":{"segments":[{"start":1.0,"end":9.0,"text":"SYNTHETIC 早先","speaker":"S01"}]}});
    let checkpoint = json!({"speaker_windows":{"identity":{"format":"speech-windows/1","mode":"conversation","revision":r["input"]["revision"],"config_revision":r["config_revision"],"producer":producer,"total":780.0},
        "size":600.0,"windows":[first]}});
    let claimed = store.job_command(&json!({"action":"claim","id":job["id"],"kind":RECORDING_JOB,"owner":"before-crash"})).unwrap();
    store.job_command(&json!({"action":"checkpoint","id":job["id"],"owner":claimed["owner"],"attempt":claimed["attempt"],"checkpoint":checkpoint})).unwrap();
    store.raw_db().execute("UPDATE jobs SET lease_until_ms=0 WHERE job_id=?",
        &[candid_store::testing::rusqlite::types::Value::Text(job["id"].as_str().unwrap().into())]).unwrap();
    let stored = PathBuf::from(r["input"]["files"][0]["path"].as_str().unwrap());
    let digest = candid_store::sha256_hex_file(&stored).unwrap();
    drop(store);
    let before = requests().len();
    let core = Running::start(&dir.join("root"), &dir.join("run"));
    ensure_downloaded(&core, "moss");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let interrupted = core.get("/local/jobs", json!({"action":"get","id":job["id"]}));
        if interrupted["error_code"] == "interrupted_unknown_charge" {
            assert_eq!(interrupted["state"], "cancelled");
            assert_eq!(interrupted["checkpoint"]["speaker_windows"], checkpoint["speaker_windows"]);
            break;
        }
        assert!(Instant::now() < deadline, "expired attempt did not settle: {interrupted}");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(candid_store::sha256_hex_file(&stored).unwrap(), digest);
    core.get("/local/media", json!({"action":"recognize","id":id,"mode":"conversation"}));
    let done = core.wait_done(&job["id"]);
    assert_eq!(done["attempt"], 2);
    let calls = &requests()[before..];
    // Only the rest of the recording is sent again: one window from 9 to 13 minutes.
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!((calls[0]["seconds"].as_f64().unwrap() - 240.0).abs() < 0.01);
    let item = core.get("/local/media", json!({"action":"item","id":id}));
    assert_eq!(item["segments"][0]["text"], "SYNTHETIC 早先");
    assert_eq!(candid_store::sha256_hex_file(&stored).unwrap(), digest);
}

#[test]
fn voice_input_types_text_from_the_quickest_downloaded_model_and_is_accounted() {
    let _turn = turn();
    let (dir, store) = library("speech-voice");
    drop(store);
    let core = Running::start(&dir.join("root"), &dir.join("run"));
    ensure_downloaded(&core, "sensevoice");
    let clip = dir.join("SYNTHETIC-clip.wav");
    synthetic_wav(&clip, 3);
    let wav = std::fs::read(&clip).unwrap();
    let (status, preview) = core.raw("/local/speech/transcribe?preview=1", &wav);
    assert_eq!((status, preview["text"].as_str()), (200, Some("SYNTHETIC 文字")), "{preview}");
    assert!(core.jobs("speech.dictate").is_empty(), "a preview is accounted with its final");
    let (status, done) = core.raw("/local/speech/transcribe", &wav);
    assert_eq!((status, done["model"].as_str()), (200, Some("sensevoice")));
    assert_eq!(core.jobs("speech.dictate").len(), 1);
    // Not audio: refused before any model runs.
    assert_eq!(core.raw("/local/speech/transcribe", b"hello").0, 400);
}

/// Power v1 §2.2: on battery (no report: unknown counts as battery) automatic work waits, but a transcription the
/// user asked for is a manual run, and a result an outside worker hands back is accepted whatever the power state.
#[test]
fn an_explicit_transcription_is_manual_and_outside_results_are_accepted_on_battery() {
    let dir = std::env::temp_dir().join(format!("rw-manual-{}", &uuid_v4()[..8]));
    std::fs::create_dir_all(&dir).unwrap();
    let audio = dir.join("SYNTHETIC-30s.wav");
    synthetic_wav(&audio, 30);
    let store = TimelineStore::open(&dir.join("root"), "recording-manual", true, Clock::default()).unwrap();
    store.workflow_command(&json!({"action":"settings","settings":{"version":1,"automatic":false,"titles":false,"summary":false}})).unwrap();
    let id = uuid_v4();
    store.media_command(&json!({"action":"import","id":id,"filename":"SYNTHETIC.wav","source":"import","kind":"audio","path":audio})).unwrap();
    assert_eq!(store.power_status().unwrap()["reason"], "waiting_power");
    // A text-only model: the result has no speakers.
    store.save_speech_settings(&json!({"use":"builtin","model":"sensevoice"})).unwrap();
    store.media_command(&json!({"action":"recognize","id":id,"mode":"quick"})).unwrap();
    let jobs = store.job_command(&json!({"action":"list"})).unwrap()["jobs"].as_array().unwrap().clone();
    let job = jobs.iter().find(|j| j["kind"] == RECORDING_JOB).expect("the recording job");
    assert_eq!((job["state"].as_str(), job["manual"].as_bool()), (Some("queued"), Some(true)), "{job}");
    // An outside worker answers; the result is taken although the Mac is on battery.
    let claimed = store.job_command(&json!({"action":"claim","id":job["id"],"kind":RECORDING_JOB,"owner":"SYNTHETIC"})).unwrap();
    store.media_command(&json!({"action":"result","format":"candid-recording-result/1","job_id":claimed["id"],"attempt":claimed["attempt"],"owner":"SYNTHETIC",
        "result":{"speaker_count":0,"unresolved_segments":0,"producer":{"model_id":"SYNTHETIC","model_revision":"fixture/1"},
            "segments":[{"start_seconds":0.0,"end_seconds":1.0,"text":"SYNTHETIC 手动"}]}})).unwrap();
    let item = store.media_command(&json!({"action":"item","id":id})).unwrap();
    assert_eq!((item["processing_status"].as_str(), item["segments"][0]["text"].as_str()), (Some("ready"), Some("SYNTHETIC 手动")), "{item}");
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

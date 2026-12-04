//! The speech server process: started the first time a model is needed, on a loopback port the server picks
//! (`--port 0`, announced in its first JSON line on stdout), at most [`RESIDENT`] models at a time (so voice input
//! on a small model does not wait behind a recording on MOSS), each stopped after
//! [`IDLE`] without use or when the core stops. `--supervised` makes it exit by itself when its stdin closes, so
//! a crashed core leaves nothing behind. A server started for background work runs at a lower priority (nice 10).
use super::{Catalog, Engine, Model};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Servers kept at once; a third model first stops an idle one.
pub const RESIDENT: usize = 2;
/// Unused this long, the server is stopped and its memory returned (the same as the earlier voice service).
pub const IDLE: Duration = Duration::from_secs(600);
/// Loading the largest model from a cold disk; a server that has not said ready by then is killed.
const STARTUP: Duration = Duration::from_secs(300);
/// One window of a recording (ten minutes of audio) in one request.
const REQUEST: Duration = Duration::from_secs(1800);

struct Running {
    model: String,
    child: Child,
    stdin: Option<ChildStdin>,
    port: u16,
    name: String,
    busy: usize,
    last_used: Instant,
    generation: u64,
    stderr: Arc<Mutex<Vec<String>>>,
}

#[derive(Default)]
struct State {
    running: Vec<Running>,
    starting: bool,
    generation: u64,
}

#[derive(Default)]
pub struct Supervisor {
    state: Mutex<State>,
    changed: Condvar,
}

/// A model in use; dropping it marks the server idle.
pub struct Lease<'a> {
    sup: &'a Supervisor,
    generation: u64,
    port: u16,
    name: String,
    pid: u32,
    cpu_start: i64,
}

impl Supervisor {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> { self.state.lock().unwrap_or_else(|p| p.into_inner()) }

    pub fn lease<'a>(&'a self, e: &'static Engine, c: &Catalog, m: &Model, background: bool) -> Result<Lease<'a>, String> {
        let mut st = self.lock();
        loop {
            if !e.runtime_ready(c) || !e.model_ready(m) { return Err("waiting_speech_model".into()); }
            st.running.retain_mut(|r| matches!(r.child.try_wait(), Ok(None)));
            if let Some(r) = st.running.iter_mut().find(|r| r.model == m.id) {
                r.busy += 1;
                let pid = r.child.id();
                return Ok(Lease { sup: self, generation: r.generation, port: r.port, name: r.name.clone(), pid, cpu_start: super::cpu::process_cpu_ms(pid) });
            }
            if st.starting {
                st = self.changed.wait(st).unwrap_or_else(|p| p.into_inner());
                continue;
            }
            if st.running.len() >= RESIDENT {
                // Make room: the server unused longest goes; if all are busy, wait for one to finish its request.
                let Some(i) = (0..st.running.len()).filter(|i| st.running[*i].busy == 0).min_by_key(|i| st.running[*i].last_used) else {
                    st = self.changed.wait(st).unwrap_or_else(|p| p.into_inner());
                    continue;
                };
                let old = st.running.remove(i);
                drop(st);
                stop(old);
                st = self.lock();
                continue;
            }
            st.starting = true;
            st.generation += 1;
            let generation = st.generation;
            drop(st);
            let spawned = spawn(e, c, m, background, generation);
            st = self.lock();
            st.starting = false;
            self.changed.notify_all();
            st.running.push(spawned?);
            self.watch(e, generation);
        }
    }

    /// One thread per server lifetime waits for its idle deadline; it ends with the server.
    fn watch(&self, e: &'static Engine, generation: u64) {
        let _ = std::thread::Builder::new().name("candid-speech-idle".into()).spawn(move || {
            let sup = &e.servers;
            let mut st = sup.lock();
            loop {
                let Some(i) = st.running.iter().position(|r| r.generation == generation) else { return };
                let r = &st.running[i];
                let wait = if r.busy > 0 { IDLE } else { IDLE.saturating_sub(r.last_used.elapsed()) };
                if r.busy == 0 && wait.is_zero() {
                    let old = st.running.remove(i);
                    drop(st);
                    eprintln!("语音：模型 {} 闲置，已停止", old.model);
                    stop(old);
                    sup.changed.notify_all();
                    return;
                }
                st = sup.changed.wait_timeout(st, wait).unwrap_or_else(|p| p.into_inner()).0;
            }
        });
    }

    /// Keeps new leases from being issued while an idle server and its files are removed.
    pub fn delete_model(&self, id: &str, delete: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let mut st = self.lock();
        if st.starting || st.running.iter().any(|r| r.model == id && r.busy > 0) {
            return Err("正在加载或使用语音模型，请等当前转写结束后再删除。".into());
        }
        let old: Vec<Running> = st.running.extract_if(.., |r| r.model == id).collect();
        old.into_iter().for_each(stop);
        let result = delete();
        drop(st);
        self.changed.notify_all();
        result
    }

    pub fn stop_all(&self) {
        let old: Vec<Running> = std::mem::take(&mut self.lock().running);
        old.into_iter().for_each(stop);
        self.changed.notify_all();
    }

    /// Forgets a server that died under a request; the next lease starts a new one.
    fn broken(&self, generation: u64) {
        self.lock().running.retain_mut(|r| r.generation != generation || matches!(r.child.try_wait(), Ok(None)));
    }
}

impl Lease<'_> {
    /// CPU the server spent since this lease began.
    pub fn cpu_ms(&self) -> i64 { (super::cpu::process_cpu_ms(self.pid) - self.cpu_start).max(0) }

    /// One request: a 16 kHz mono WAV in, `{"text", "segments"?}` out (segments carry speakers for MOSS).
    pub fn transcribe(&self, wav: &[u8], max_tokens: Option<u32>) -> Result<Value, String> {
        let client = reqwest::blocking::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST).build().map_err(|_| "speech_offline".to_string())?;
        let mut form = reqwest::blocking::multipart::Form::new()
            .text("model", self.name.clone())
            .text("response_format", "json")
            .part("file", reqwest::blocking::multipart::Part::bytes(wav.to_vec()).file_name("audio.wav").mime_str("audio/wav").map_err(|_| "speech_failed".to_string())?);
        if let Some(n) = max_tokens { form = form.text("max_new_tokens", n.to_string()); }
        let response = client.post(format!("http://127.0.0.1:{}/v1/audio/transcriptions", self.port)).multipart(form).send();
        let response = match response {
            Ok(r) => r,
            Err(_) => { self.sup.broken(self.generation); return Err("speech_offline".into()); }
        };
        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        response.take(16 * 1024 * 1024).read_to_end(&mut bytes).map_err(|_| "speech_offline".to_string())?;
        if status != 200 {
            self.sup.broken(self.generation);
            return Err(if status == 400 { "speech_rejected".into() } else { format!("speech_failed_{status}") });
        }
        serde_json::from_slice(&bytes).map_err(|_| "speech_bad_reply".into())
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut st = self.sup.lock();
        if let Some(r) = st.running.iter_mut().find(|r| r.generation == self.generation) {
            r.busy = r.busy.saturating_sub(1);
            r.last_used = Instant::now();
        }
        drop(st);
        self.sup.changed.notify_all();
    }
}

fn spawn(e: &Engine, c: &Catalog, m: &Model, background: bool, generation: u64) -> Result<Running, String> {
    let binary = e.runtime_dir(c).join(&m.binary);
    let mut cmd = Command::new(&binary);
    cmd.args(["--supervised", "--host", "127.0.0.1", "--port", "0", "--startup-timeout-s", &STARTUP.as_secs().to_string(), "--model-kind", &m.kind])
        .arg("--model-directory").arg(e.model_dir(m))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // A debugger's or test runner's loader settings must not reach the server.
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("DYLD_") { cmd.env_remove(k); }
    }
    let started = Instant::now();
    let mut child = cmd.spawn().map_err(|_| "speech_runtime_missing".to_string())?;
    if background {
        // SAFETY: setpriority on our own child; failure only leaves the default priority.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, child.id() as libc::id_t, 10); }
    }
    let stdout = child.stdout.take().ok_or("speech_offline")?;
    let stderr = child.stderr.take().ok_or("speech_offline")?;
    let tail: Arc<Mutex<Vec<String>>> = Default::default();
    let (ready_tx, ready_rx) = mpsc::channel::<Value>();
    // The first JSON event is the answer to the start; later lines are drained so the pipe never fills.
    let _ = std::thread::Builder::new().name("candid-speech-out".into()).spawn(move || {
        let mut first = Some(ready_tx);
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { continue };
            if v["event"].is_string() { if let Some(tx) = first.take() { let _ = tx.send(v); } }
        }
    });
    let err_tail = tail.clone();
    let _ = std::thread::Builder::new().name("candid-speech-err".into()).spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut t = err_tail.lock().unwrap_or_else(|p| p.into_inner());
            t.push(line);
            if t.len() > 20 { t.remove(0); }
        }
    });
    let event = match ready_rx.recv_timeout(STARTUP + Duration::from_secs(10)) {
        Ok(v) => v,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            let last = tail.lock().map(|t| t.last().cloned().unwrap_or_default()).unwrap_or_default();
            eprintln!("语音：模型 {} 未能启动 {}", m.id, last.chars().take(200).collect::<String>());
            return Err("speech_start_failed".into());
        }
    };
    let port = event["port"].as_u64().filter(|p| *p > 0 && *p <= 65535);
    if event["event"] != "ready" || port.is_none() {
        let _ = child.kill();
        let _ = child.wait();
        eprintln!("语音：模型 {} 启动失败 {}", m.id, event["reason"].as_str().unwrap_or("").chars().take(200).collect::<String>());
        return Err("speech_start_failed".into());
    }
    eprintln!("语音：模型 {} 已就绪 {}ms", m.id, started.elapsed().as_millis());
    Ok(Running {
        model: m.id.clone(),
        stdin: child.stdin.take(),
        child,
        port: port.unwrap_or(0) as u16,
        name: event["model_name"].as_str().unwrap_or(&m.id).to_string(),
        busy: 0,
        last_used: Instant::now(),
        generation,
        stderr: tail,
    })
}

/// Asks for an orderly shutdown, then ends it.
fn stop(mut r: Running) {
    if let Some(mut stdin) = r.stdin.take() {
        let _ = stdin.write_all(b"{\"command\": \"shutdown\"}\n");
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if !matches!(r.child.try_wait(), Ok(None)) { return; }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = r.child.kill();
    let _ = r.child.wait();
    drop(r.stderr);
}

//! The built-in speech engine (ADR-026): the core downloads sglang-omni's native transcription servers and the
//! speech models when the user clicks 「下载」, verifies every file by SHA-256, starts a server on loopback the
//! first time a model is needed, stops it after ten idle minutes, and accounts its CPU. Recordings are windowed and
//! stitched here (`recording`), voice input from the floating ball goes through `transcribe_clip`.
//!
//! Files live outside the library (`<library parent>/speech`, or `CANDID_SPEECH_DIR`): they can be downloaded
//! again, so backups and moves leave them out (docs/data-migration.md).
//!
//! | `POST /local/speech` action | |
//! |---|---|
//! | `status` | models, sizes, download progress, the chosen engine |
//! | `download` `{"model"}` | the model and, first, the runtime; progress arrives as `speech` on the change feed |
//! | `cancel` `{"model"}` / `delete` `{"model"}` | stop a download / remove a model's files |
//! | `select` `{"use","model","external"}` | which engine transcribes recordings |
//!
//! `POST /local/speech/transcribe[?preview=1]` with a 16 kHz mono WAV body: voice input, `{"text"}`.
mod cpu;
mod dictation;
mod fetch;
mod recording;
mod server;

pub use recording::{next_window, stitch, WindowResult, WINDOW_OVERLAP_SECONDS, WINDOW_SECONDS};

use crate::router::{lock, SharedStore};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Debug, Deserialize)]
pub struct CatalogFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Runtime {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub prefix: String,
    pub files: Vec<String>,
    pub unpacked_size: u64,
}

/// Where model files can be fetched from. `url` has `{repo}`, `{revision}` and `{path}`; every file is checked
/// against the catalogue's SHA-256 whichever source it came from.
#[derive(Clone, Debug, Deserialize)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub url: String,
}

/// A model's repository on a source other than the first.
#[derive(Clone, Debug, Deserialize)]
pub struct Mirror {
    pub repo: String,
    pub revision: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub binary: String,
    pub speakers: bool,
    pub chunk_seconds: f64,
    pub repo: String,
    pub revision: String,
    pub files: Vec<CatalogFile>,
    #[serde(default)]
    pub mirrors: std::collections::HashMap<String, Mirror>,
}

impl Model {
    pub fn size(&self) -> u64 { self.files.iter().map(|f| f.size).sum() }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Catalog {
    pub runtime: Runtime,
    pub hub: String,
    #[serde(default)]
    pub sources: Vec<Source>,
    pub models: Vec<Model>,
}

impl Catalog {
    /// The sources to offer: the catalogue's list, or just `hub` (Hugging Face layout) when it has none.
    pub fn sources(&self) -> Vec<Source> {
        if !self.sources.is_empty() { return self.sources.clone(); }
        vec![Source { id: "huggingface".into(), name: "Hugging Face".into(), url: format!("{}/{{repo}}/resolve/{{revision}}/{{path}}", self.hub.trim_end_matches('/')) }]
    }

    /// The address of one file of `m` on `source` (the chosen id, or the first source when unknown or empty).
    pub fn file_url(&self, source: &str, m: &Model, path: &str) -> String {
        let sources = self.sources();
        let s = sources.iter().find(|s| s.id == source).unwrap_or(&sources[0]);
        let (repo, revision) = match m.mirrors.get(&s.id) {
            Some(mirror) if s.id != sources[0].id => (mirror.repo.as_str(), mirror.revision.as_str()),
            _ => (m.repo.as_str(), m.revision.as_str()),
        };
        s.url.replace("{repo}", repo).replace("{revision}", revision).replace("{path}", path)
    }

    pub fn model(&self, id: &str) -> Option<&Model> { self.models.iter().find(|m| m.id == id) }
}

/// The catalogue shipped with this core. A debug build (the tests) may point `CANDID_SPEECH_CATALOG` at another
/// one, so downloads and servers can be exercised against loopback stubs; a release build never reads it.
pub fn catalog() -> Catalog {
    #[cfg(debug_assertions)]
    if let Some(text) = std::env::var_os("CANDID_SPEECH_CATALOG").and_then(|p| std::fs::read_to_string(p).ok()) {
        if let Ok(c) = serde_json::from_str(&text) { return c; }
    }
    serde_json::from_str(include_str!("speech/catalog.json")).expect("speech catalogue")
}

/// Where the runtime and models are kept: `CANDID_SPEECH_DIR`, else `speech` beside the library folder.
pub fn speech_dir(root: &Path) -> PathBuf {
    if let Some(dir) = std::env::var_os("CANDID_SPEECH_DIR").filter(|d| !d.is_empty()) { return PathBuf::from(dir); }
    root.parent().unwrap_or(root).join("speech")
}

/// The engine shared by the local channel, the background worker and download threads.
pub struct Engine {
    pub dir: PathBuf,
    pub(crate) downloads: fetch::Downloads,
    pub(crate) servers: server::Supervisor,
    notify: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
    /// Model CPU of voice-input previews not yet written to the ledger (written with the next final result).
    pub(crate) dictation_cpu_ms: Mutex<i64>,
}

static ENGINE: OnceLock<Engine> = OnceLock::new();

/// Called once when the service starts. `notify("progress")` announces download progress, `notify("ready")` a
/// finished download (the worker looks at waiting recordings again).
pub fn install(root: &Path, notify: impl Fn(&str) + Send + Sync + 'static) {
    let engine = ENGINE.get_or_init(|| Engine {
        dir: speech_dir(root),
        downloads: Default::default(),
        servers: server::Supervisor::default(),
        notify: Mutex::new(None),
        dictation_cpu_ms: Mutex::new(0),
    });
    *engine.notify.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::new(notify));
}

pub(crate) fn engine() -> Result<&'static Engine, String> { ENGINE.get().ok_or_else(|| "speech_not_started".into()) }

/// Stops any running server (the service is stopping).
pub fn shutdown() {
    if let Some(e) = ENGINE.get() { e.servers.stop_all(); }
}

impl Engine {
    pub(crate) fn announce(&self, kind: &str) {
        let n = self.notify.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(n) = n { n(kind); }
    }
    pub(crate) fn runtime_dir(&self, c: &Catalog) -> PathBuf { self.dir.join("runtime").join(sanitize(&c.runtime.version)) }
    pub(crate) fn model_dir(&self, m: &Model) -> PathBuf { self.dir.join("models").join(&m.id).join(&m.revision) }
    pub(crate) fn runtime_ready(&self, c: &Catalog) -> bool {
        let dir = self.runtime_dir(c);
        dir.join(".verified").is_file() && c.runtime.files.iter().all(|f| dir.join(f).is_file())
    }
    pub(crate) fn model_ready(&self, m: &Model) -> bool {
        let dir = self.model_dir(m);
        dir.join(".verified").is_file()
            && m.files.iter().all(|f| std::fs::metadata(dir.join(&f.path)).is_ok_and(|x| x.len() == f.size))
    }
    /// Built-in models usable now: files verified and the runtime present.
    pub(crate) fn installed(&self, c: &Catalog) -> Vec<String> {
        if !self.runtime_ready(c) { return vec![]; }
        c.models.iter().filter(|m| self.model_ready(m)).map(|m| m.id.clone()).collect()
    }
}

fn sanitize(s: &str) -> String { s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect() }

/// Whether this Mac can run the built-in engine (Apple silicon only; the servers are MLX on Metal).
pub fn supported() -> bool { cfg!(all(target_os = "macos", target_arch = "aarch64")) || cfg!(debug_assertions) }

/// Brings the store's list of downloaded models in line with the disk (start, after a download or delete).
pub fn sync_installed(store: &SharedStore) {
    let Ok(e) = engine() else { return };
    let s = lock(store);
    let installed = e.installed(&catalog());
    if s.speech_installed().ok().as_ref() != Some(&installed) { let _ = s.set_speech_installed(&installed); }
}

/// `POST /local/speech`.
pub fn command(store: &SharedStore, v: &Value) -> Result<Value, String> {
    let e = engine()?;
    let c = catalog();
    match v["action"].as_str().unwrap_or("status") {
        "status" => {}
        "download" => {
            if !supported() { return Err("这台 Mac 不能运行内置语音模型（需要 Apple 芯片）".into()); }
            let m = c.model(v["model"].as_str().unwrap_or("")).ok_or("没有这个语音模型")?.clone();
            fetch::start(e, store.clone(), c.clone(), m)?;
        }
        "cancel" => {
            e.downloads.cancel(v["model"].as_str().unwrap_or(""));
            e.announce("progress");
        }
        "delete" => {
            let m = c.model(v["model"].as_str().unwrap_or("")).ok_or("没有这个语音模型")?;
            let result = e.downloads.delete(e, &c, m);
            sync_installed(store);
            e.announce("progress");
            result?;
        }
        "source" => {
            let id = v["source"].as_str().unwrap_or("");
            if !c.sources().iter().any(|s| s.id == id) { return Err("没有这个下载源".into()); }
            lock(store).save_speech_source(id).map_err(|e| e.message())?;
            e.announce("progress");
        }
        "select" => {
            lock(store).save_speech_settings(v).map_err(|e| e.message())?;
            e.announce("ready");
        }
        _ => return Err("未知语音操作".into()),
    }
    status(store, e, &c)
}

fn status(store: &SharedStore, e: &Engine, c: &Catalog) -> Result<Value, String> {
    let settings = lock(store).speech_settings().map_err(|e| e.message())?;
    let installed = e.installed(c);
    let runtime_ready = e.runtime_ready(c);
    let models: Vec<Value> = c.models.iter().map(|m| {
        let progress = e.downloads.get(&m.id);
        let state = if let Some(p) = &progress { p.state.clone() } else if installed.contains(&m.id) { "ready".into() } else { "not_downloaded".into() };
        // What a download still has to fetch: the model, plus the runtime the first time.
        let extra = if runtime_ready { 0 } else { c.runtime.size };
        json!({"id":m.id,"name":m.name,"speakers":m.speakers,"size_bytes":m.size(),"download_bytes":m.size()+extra,
            "state":state,"done_bytes":progress.as_ref().map(|p| p.done),"total_bytes":progress.as_ref().map(|p| p.total),
            "error":progress.as_ref().and_then(|p| p.error.clone()),
            "selected":settings["use"]=="builtin" && settings["model"]==m.id.as_str()})
    }).collect();
    let disk = dir_size(&e.dir);
    let sources: Vec<Value> = c.sources().iter().map(|s| json!({"id":s.id,"name":s.name})).collect();
    let source = settings["source"].as_str().filter(|s| c.sources().iter().any(|x| x.id == *s)).map(String::from).unwrap_or_else(|| c.sources()[0].id.clone());
    Ok(json!({"supported":supported(),"models":models,"settings":settings,"sources":sources,"source":source,"voice_input_model":voice_input_model(c, &installed).map(|m| m.id.clone()),
        "disk_bytes":disk,"runtime":{"ready":runtime_ready,"size_bytes":c.runtime.size,"version":c.runtime.version}}))
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries.flatten().map(|e| match e.file_type() {
        Ok(t) if t.is_dir() => dir_size(&e.path()),
        Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
        _ => 0,
    }).sum()
}

/// Voice input uses the quickest downloaded model: Qwen3-ASR, then SenseVoice, then MOSS.
fn voice_input_model<'a>(c: &'a Catalog, installed: &[String]) -> Option<&'a Model> {
    ["qwen3-asr", "sensevoice", "qwen3-asr-1.7b-6bit", "qwen3-asr-1.7b-8bit", "moss"].iter().filter(|id| installed.iter().any(|i| i == *id)).find_map(|id| c.model(id))
}

/// Voice input: a short clip (16 kHz mono WAV) on the quickest downloaded model, at normal priority since the user
/// is waiting. A preview runs while the user is still speaking; its CPU is written to the ledger with the final.
pub fn transcribe_clip(store: &SharedStore, wav: &[u8], preview: bool) -> Result<Value, String> {
    let e = engine()?;
    let c = catalog();
    let installed = e.installed(&c);
    let m = voice_input_model(&c, &installed).ok_or("waiting_speech_model")?.clone();
    let started = std::time::Instant::now();
    let lease = e.servers.lease(e, &c, &m, false)?;
    let out = lease.transcribe(wav, None);
    let cpu = lease.cpu_ms();
    drop(lease);
    let total = {
        let mut pending = e.dictation_cpu_ms.lock().unwrap_or_else(|p| p.into_inner());
        *pending += cpu;
        if preview { None } else { Some(std::mem::take(&mut *pending)) }
    };
    if let Some(cpu) = total {
        let _ = lock(store).speech_work_account("speech.dictate", &m.id, cpu, started.elapsed().as_millis() as i64);
    }
    let out = out?;
    Ok(json!({"text":recording::plain_text(&out),"model":m.id}))
}

/// `/local/speech` and `/local/speech/transcribe`, App only (no bearer token).
pub fn route(store: &SharedStore, request: &crate::http::HttpRequest) -> Option<crate::http::HttpResponse> {
    use crate::http::HttpResponse;
    let (path, query) = request.path.split_once('?').unwrap_or((request.path.as_str(), ""));
    if path != "/local/speech" && path != "/local/speech/transcribe" { return None; }
    if request.method != "POST" { return Some(HttpResponse::error(405, "method", "请用 POST。")); }
    if request.headers.get("authorization").is_some_and(|v| !v.trim().is_empty()) {
        return Some(HttpResponse::error(403, "internal_only", "此操作只供 App 使用。"));
    }
    let ok = |v: Value| HttpResponse { status: 200, body: serde_json::to_vec(&v).unwrap_or_default() };
    if path == "/local/speech/transcribe" {
        if query.split('&').any(|p| p == "engine=external") {
            return Some(dictation::route(store, request, query));
        }
        let preview = query.split('&').any(|p| p == "preview=1");
        if request.body.len() < 44 || &request.body[..4] != b"RIFF" { return Some(HttpResponse::error(400, "invalid_audio", "需要 16 kHz 单声道 WAV。")); }
        return Some(match transcribe_clip(store, &request.body, preview) {
            Ok(v) => ok(v),
            Err(e) if e == "waiting_speech_model" => HttpResponse::error(409, "waiting_speech_model", "还没有下载语音模型。"),
            Err(e) => HttpResponse::error(503, &e, "语音模型暂时不可用，请重试。"),
        });
    }
    let v: Value = if request.body.is_empty() { json!({}) } else {
        match serde_json::from_slice(&request.body) { Ok(v) => v, Err(_) => return Some(HttpResponse::error(400, "json", "请求无效")) }
    };
    Some(match command(store, &v) { Ok(v) => ok(v), Err(e) => HttpResponse::error(409, "speech_failed", &e) })
}

/// A recording's one job (`speech.recording`), on the built-in engine or the external API the user chose.
pub fn recording_job(store: &SharedStore, r: &Value) -> Result<Value, String> { recording::run(store, r) }

fn reported_usage(reply: &Value) -> Value {
    let mut usage = reply["usage"].clone();
    if usage["type"] == "tokens" {
        usage["prompt_tokens"] = usage["input_tokens"].clone();
        usage["completion_tokens"] = usage["output_tokens"].clone();
    }
    usage
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped() -> Catalog { serde_json::from_str(include_str!("speech/catalog.json")).unwrap() }

    #[test]
    fn files_are_addressed_per_source_and_fall_back_to_the_first() {
        let c = shipped();
        let moss = c.model("moss").unwrap();
        assert_eq!(c.file_url("huggingface", moss, "config.json"),
            format!("https://huggingface.co/OpenMOSS-Team/MOSS-Transcribe-Diarize/resolve/{}/config.json", moss.revision));
        // ModelScope keeps the same bytes under another name, at its own head revision.
        assert_eq!(c.file_url("modelscope", moss, "config.json"),
            "https://modelscope.cn/api/v1/models/openmoss/MOSS-Transcribe-Diarize/repo?Revision=master&FilePath=config.json");
        // An unknown or empty source is the first one, never an error.
        assert_eq!(c.file_url("", moss, "config.json"), c.file_url("huggingface", moss, "config.json"));
        assert_eq!(c.file_url("nowhere", moss, "config.json"), c.file_url("huggingface", moss, "config.json"));
    }

    #[test]
    fn a_catalogue_without_sources_is_hugging_face_layout_from_hub() {
        let mut c = shipped();
        c.sources.clear();
        c.hub = "http://127.0.0.1:9/".into();
        let m = c.model("sensevoice").unwrap();
        assert_eq!(c.sources().len(), 1);
        assert_eq!(c.file_url("modelscope", m, "x"), format!("http://127.0.0.1:9/mlx-community/SenseVoiceSmall/resolve/{}/x", m.revision));
    }

    #[test]
    fn every_shipped_model_is_complete_and_has_a_mirror_on_every_source() {
        let c = shipped();
        let ids: Vec<_> = c.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["sensevoice", "qwen3-asr", "qwen3-asr-1.7b-8bit", "qwen3-asr-1.7b-6bit", "moss"]);
        // The store knows the same models, in the same order of speakers.
        for m in &c.models { assert_eq!(candid_store::speech_settings::speech_model_speakers(&m.id), Some(m.speakers), "{}", m.id); }
        for m in &c.models {
            assert!(!m.files.is_empty() && m.files.iter().all(|f| f.sha256.len() == 64 && f.size > 0), "{}", m.id);
            assert!(m.files.iter().any(|f| f.path.ends_with("safetensors")), "{}", m.id);
            for s in c.sources().iter().skip(1) { assert!(m.mirrors.contains_key(&s.id), "{} on {}", m.id, s.id); }
        }
    }
}

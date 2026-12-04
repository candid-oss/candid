//! Downloads, only when the user clicks 「下载」: the runtime archive (an sglang-omni release asset) the first time,
//! then the model's files from Hugging Face at a pinned revision. Every file is checked against the catalogue's
//! SHA-256 before it is used; a partial file resumes where it stopped. One `speech.download` ledger entry per
//! finished download (thread CPU, wall time).
use super::{Catalog, Engine, Model};
use crate::router::{lock, SharedStore};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const JOB_KIND: &str = "speech.download";

#[derive(Clone, Debug)]
pub struct Progress {
    /// `downloading`, `verifying`, `failed`.
    pub state: String,
    pub done: u64,
    pub total: u64,
    pub error: Option<String>,
    cancel: Arc<AtomicBool>,
}

/// Downloads in flight or failed, by model id. A finished download leaves no entry: the files speak for it.
#[derive(Default)]
pub struct Downloads(Mutex<HashMap<String, Progress>>);

impl Downloads {
    pub fn get(&self, id: &str) -> Option<Progress> { self.0.lock().unwrap_or_else(|p| p.into_inner()).get(id).cloned() }
    pub fn cancel(&self, id: &str) {
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(p) = map.get(id) { p.cancel.store(true, Ordering::SeqCst); }
        if map.get(id).is_some_and(|p| p.state == "failed") { map.remove(id); }
    }
    fn update(&self, id: &str, f: impl FnOnce(&mut Progress)) {
        if let Some(p) = self.0.lock().unwrap_or_else(|p| p.into_inner()).get_mut(id) { f(p); }
    }

    /// A delete must not race the downloader publishing this model or the runtime of another download.
    pub fn delete(&self, e: &Engine, c: &Catalog, m: &Model) -> Result<(), String> {
        let mut map = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if map.get(&m.id).is_some_and(|p| p.state != "failed") {
            return Err("请先取消下载，等下载停止后再删除语音模型。".into());
        }
        let removed = |result: std::io::Result<()>| match result {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("无法删除语音模型文件".to_string()),
        };
        e.servers.delete_model(&m.id, || {
            removed(std::fs::remove_dir_all(e.dir.join("models").join(&m.id)))?;
            let staging = e.dir.join("downloads");
            for f in &m.files {
                removed(std::fs::remove_file(partial_path(&staging, m, &f.path)))?;
            }
            map.remove(&m.id);
            if map.values().all(|p| p.state == "failed") && c.models.iter().all(|m| !e.model_dir(m).exists()) {
                removed(std::fs::remove_dir_all(e.dir.join("runtime")))?;
            }
            Ok(())
        })
    }
}

pub fn start(e: &'static Engine, store: SharedStore, c: Catalog, m: Model) -> Result<(), String> {
    let total = m.size() + if e.runtime_ready(&c) { 0 } else { c.runtime.size };
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut map = e.downloads.0.lock().unwrap_or_else(|p| p.into_inner());
        if map.get(&m.id).is_some_and(|p| p.state != "failed") { return Ok(()); }
        if e.runtime_ready(&c) && e.model_ready(&m) {
            map.remove(&m.id);
            return Ok(());
        }
        map.insert(m.id.clone(), Progress { state: "downloading".into(), done: 0, total, error: None, cancel: cancel.clone() });
    }
    e.announce("progress");
    // The source chosen when the download starts; a resumed file continues from the same bytes on any source.
    let source = lock(&store).speech_settings().ok().and_then(|s| s["source"].as_str().map(String::from)).unwrap_or_default();
    let id = m.id.clone();
    let thread = std::thread::Builder::new().name("candid-speech-download".into()).spawn(move || {
        crate::scheduling::background();
        let (started, cpu) = (Instant::now(), crate::scheduling::thread_cpu_ms());
        let mut reporter = Reporter { e, id: m.id.clone(), last: Instant::now() - Duration::from_secs(2) };
        let result = run(e, &c, &m, &source, &cancel, &mut reporter);
        match result {
            Ok(()) => {
                super::sync_installed(&store);
                let _ = lock(&store).speech_work_account(JOB_KIND, &m.id, crate::scheduling::thread_cpu_ms() - cpu, started.elapsed().as_millis() as i64);
                e.downloads.0.lock().unwrap_or_else(|p| p.into_inner()).remove(&m.id);
                eprintln!("语音：模型 {} 下载完成 {}s", m.id, started.elapsed().as_secs());
                e.announce("ready");
            }
            Err(_) if cancel.load(Ordering::SeqCst) => {
                e.downloads.0.lock().unwrap_or_else(|p| p.into_inner()).remove(&m.id);
                e.announce("progress");
            }
            Err(error) => {
                eprintln!("语音：模型 {} 下载失败", m.id);
                e.downloads.update(&m.id, |p| { p.state = "failed".into(); p.error = Some(error); });
                e.announce("progress");
            }
        }
    });
    if thread.is_err() {
        e.downloads.0.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
        e.announce("progress");
        return Err("无法启动语音模型下载".into());
    }
    Ok(())
}

struct Reporter { e: &'static Engine, id: String, last: Instant }

impl Reporter {
    fn add(&mut self, bytes: u64) {
        self.e.downloads.update(&self.id, |p| p.done = (p.done + bytes).min(p.total));
        // At most one change-feed line a second.
        if self.last.elapsed() >= Duration::from_secs(1) { self.last = Instant::now(); self.e.announce("progress"); }
    }
    fn back(&mut self, bytes: u64) { self.e.downloads.update(&self.id, |p| p.done = p.done.saturating_sub(bytes)); }
    fn total(&mut self, bytes: u64) { self.e.downloads.update(&self.id, |p| p.total = bytes); }
    fn state(&mut self, state: &str) {
        self.e.downloads.update(&self.id, |p| p.state = state.into());
        self.e.announce("progress");
    }
}

fn client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        // Some download CDNs (ModelScope's) refuse a request without a User-Agent. A generic name, nothing about the user.
        .user_agent(concat!("candid-core/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        // The blocking client applies this to the wait for headers and to each body read. A stalled response
        // gives cancellation a bounded wait, while a large file can keep streaming for as long as bytes arrive.
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "网络不可用".to_string())
}

fn run(e: &Engine, c: &Catalog, m: &Model, source: &str, cancel: &AtomicBool, r: &mut Reporter) -> Result<(), String> {
    let client = client()?;
    let staging = e.dir.join("downloads");
    std::fs::create_dir_all(&staging).map_err(|_| "无法写入语音模型目录".to_string())?;
    // Two models downloading together must not both fetch the runtime into the same archive: one at a time, and
    // whoever comes second finds it ready.
    static RUNTIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _runtime = RUNTIME.lock().unwrap_or_else(|p| p.into_inner());
    check_cancel(cancel)?;
    let runtime_needed = !e.runtime_ready(c);
    r.total(m.size() + if runtime_needed { c.runtime.size } else { 0 });
    if runtime_needed {
        let archive = staging.join("runtime.tar.gz");
        fetch(&client, &c.runtime.url, &archive, c.runtime.size, &c.runtime.sha256, cancel, r)?;
        r.state("verifying");
        unpack_runtime(c, &archive, &staging, &e.runtime_dir(c))?;
        let _ = std::fs::remove_file(&archive);
        r.state("downloading");
    }
    drop(_runtime);
    check_cancel(cancel)?;
    let dir = e.model_dir(m);
    std::fs::create_dir_all(&dir).map_err(|_| "无法写入语音模型目录".to_string())?;
    let _ = std::fs::remove_file(dir.join(".verified"));
    for f in &m.files {
        check_cancel(cancel)?;
        let dest = dir.join(&f.path);
        if !f.path.split('/').all(|p| !p.is_empty() && p != "." && p != "..") { return Err("模型清单无效".into()); }
        if std::fs::metadata(&dest).is_ok_and(|x| x.len() == f.size) && candid_store::sha256_hex_file(&dest).ok().as_deref() == Some(f.sha256.as_str()) {
            r.add(f.size);
            continue;
        }
        let url = c.file_url(source, m, &f.path);
        let partial = partial_path(&staging, m, &f.path);
        fetch(&client, &url, &partial, f.size, &f.sha256, cancel, r)?;
        if let Some(parent) = dest.parent() { let _ = std::fs::create_dir_all(parent); }
        std::fs::rename(&partial, &dest).map_err(|_| "无法写入语音模型目录".to_string())?;
    }
    let marker = dir.join(".verified.partial");
    std::fs::write(&marker, serde_json::to_vec(&serde_json::json!({"repo":m.repo,"revision":m.revision})).unwrap_or_default())
        .map_err(|_| "无法写入语音模型目录".to_string())?;
    // Publish only after all digests pass and while a cancel request cannot invalidate this decision.
    let _downloads = e.downloads.0.lock().unwrap_or_else(|p| p.into_inner());
    check_cancel(cancel)?;
    std::fs::rename(marker, dir.join(".verified")).map_err(|_| "无法写入语音模型目录".into())
}

fn partial_path(staging: &Path, model: &Model, file: &str) -> PathBuf {
    staging.join(format!("{}-{}.partial", model.id, file.replace('/', "_")))
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::SeqCst) { Err("cancelled".into()) } else { Ok(()) }
}

fn valid_range(range: Option<&str>, from: u64, size: u64) -> bool {
    let Some((span, total)) = range.and_then(|s| s.strip_prefix("bytes ")).and_then(|s| s.split_once('/')) else { return false };
    let Some((start, end)) = span.split_once('-') else { return false };
    start.parse() == Ok(from) && total.parse() == Ok(size)
        && end.parse::<u64>().is_ok_and(|end| end >= from && end < size)
}

/// One file to `partial`, resuming what is already there, then checked against `sha256` (a mismatch deletes it).
fn fetch(client: &reqwest::blocking::Client, url: &str, partial: &Path, size: u64, sha256: &str, cancel: &AtomicBool, r: &mut Reporter) -> Result<(), String> {
    check_cancel(cancel)?;
    let mut have = std::fs::metadata(partial).map(|m| m.len()).unwrap_or(0);
    if have > size { let _ = std::fs::remove_file(partial); have = 0; }
    r.add(have);
    if have < size {
        let mut request = client.get(url);
        if have > 0 { request = request.header("Range", format!("bytes={have}-")); }
        let mut response = request.send().map_err(|_| "下载中断：网络连接失败，请重试；速度慢或连不上时可以换一个下载源".to_string())?;
        let status = response.status().as_u16();
        if status == 200 && have > 0 {
            // The server ignored the range: start over.
            r.back(have);
            have = 0;
        } else if !(status == 200 || status == 206) {
            return Err(format!("下载失败：服务器返回 {status}"));
        }
        if status == 206 && !valid_range(response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()), have, size) {
            return Err("下载中断：服务器返回的文件范围无效，请重试或换下载源".into());
        }
        let mut file = std::fs::OpenOptions::new().create(true).write(true).append(have > 0).truncate(have == 0).open(partial)
            .map_err(|_| "无法写入语音模型目录".to_string())?;
        let mut buf = vec![0u8; 1 << 20];
        let mut written = have;
        loop {
            check_cancel(cancel)?;
            let n = response.read(&mut buf).map_err(|_| "下载中断：网络连接断开，请重试".to_string())?;
            check_cancel(cancel)?;
            if n == 0 { break; }
            written += n as u64;
            if written > size { let _ = std::fs::remove_file(partial); return Err("下载的文件比清单大，已删除".into()); }
            file.write_all(&buf[..n]).map_err(|_| "磁盘空间不足或无法写入".to_string())?;
            r.add(n as u64);
        }
        file.sync_all().map_err(|_| "无法写入语音模型目录".to_string())?;
        if written != size { return Err("下载中断：文件不完整，请重试".into()); }
    }
    check_cancel(cancel)?;
    if candid_store::sha256_hex_file(partial).ok().as_deref() != Some(sha256) {
        let _ = std::fs::remove_file(partial);
        return Err("下载的文件校验失败，已删除，请重试".into());
    }
    check_cancel(cancel)
}

/// Only the catalogue's files are taken from the archive, by exact name; nothing else in it is extracted.
fn unpack_runtime(c: &Catalog, archive: &Path, staging: &Path, dest: &Path) -> Result<(), String> {
    let out = staging.join("runtime-unpack");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|_| "无法写入语音模型目录".to_string())?;
    let members: Vec<String> = c.runtime.files.iter().map(|f| format!("{}{}", c.runtime.prefix, f)).collect();
    let status = std::process::Command::new("tar").arg("-xzf").arg(archive).arg("-C").arg(&out).arg("--").args(&members)
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status()
        .map_err(|_| "无法解开语音运行框架".to_string())?;
    if !status.success() { return Err("语音运行框架不完整".into()); }
    let _ = std::fs::remove_dir_all(dest);
    std::fs::create_dir_all(dest).map_err(|_| "无法写入语音模型目录".to_string())?;
    for f in &c.runtime.files {
        let from: PathBuf = out.join(&c.runtime.prefix).join(f);
        let meta = std::fs::symlink_metadata(&from).map_err(|_| "语音运行框架不完整".to_string())?;
        if !meta.file_type().is_file() { return Err("语音运行框架不完整".into()); }
        std::fs::rename(&from, dest.join(f)).map_err(|_| "无法写入语音模型目录".to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if f.ends_with("_server") { 0o755 } else { 0o644 };
            let _ = std::fs::set_permissions(dest.join(f), std::fs::Permissions::from_mode(mode));
        }
    }
    let _ = std::fs::remove_dir_all(&out);
    std::fs::write(dest.join(".verified"), c.runtime.sha256.as_bytes()).map_err(|_| "无法写入语音模型目录".to_string())
}

#[cfg(test)]
mod tests {
    use super::valid_range;

    #[test]
    fn resumes_only_when_the_server_returns_the_expected_offset_and_total() {
        assert!(valid_range(Some("bytes 4-9/10"), 4, 10));
        assert!(!valid_range(None, 4, 10));
        assert!(!valid_range(Some("bytes 0-9/10"), 4, 10));
        assert!(!valid_range(Some("bytes 4-9/11"), 4, 10));
        assert!(!valid_range(Some("bytes 4-10/10"), 4, 10));
    }
}

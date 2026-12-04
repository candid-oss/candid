//! A recording's one transcription job: the recording's audio in windows, each window one request, the results
//! stitched into one transcript (`recording-speakers/2`).
//!
//! With speakers (MOSS) a window is ten minutes with one minute of overlap: the model keeps its labels consistent
//! inside one request, and neighbouring windows' labels are joined where they coincide in the overlap. Without
//! speakers (SenseVoice, Qwen3-ASR, an external API) the audio goes in back-to-back pieces of the model's chunk
//! length, one line per piece. Each finished window is saved in the job's checkpoint, so a stop loses at most the
//! window in progress; a window the model refuses is retried at half the length.
use super::{catalog, engine, Model};
use crate::router::{lock, SharedStore};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

/// Two lines of different speakers are an echo when they overlap at least this much of the shorter one and read at least this alike.
const ECHO_OVERLAP: f64 = 0.6;
const ECHO_SIMILARITY: f64 = 0.9;
pub const WINDOW_SECONDS: f64 = 600.0;
pub const WINDOW_OVERLAP_SECONDS: f64 = 60.0;
/// A short tail joins the window before it instead of becoming a window of its own (at most 12 minutes).
const WINDOW_TAIL_SECONDS: f64 = 120.0;
const WINDOW_MIN_SECONDS: f64 = 120.0;
/// Dense mixed Chinese and English stays under this many tokens a second; the end token still stops early.
const TOKENS_PER_SECOND: f64 = 28.0;
/// Short acknowledgements are where speaker labels are unreliable; they are left out of a conversation.
const SHORT_SECONDS: f64 = 1.0;
const SHORT_CHARACTERS: usize = 3;
/// Joining labels of neighbouring windows.
const OVERLAP_MIN_SECONDS: f64 = 1.0;
const OVERLAP_SHARE: f64 = 0.6;
const PROCESSOR: &str = "candid-speech/1";

/// The next window of a recording `total` seconds long, given where the previous one ended.
pub fn next_window(previous_end: Option<f64>, total: f64, size: f64) -> Option<(f64, f64)> {
    let start = match previous_end {
        None => 0.0,
        Some(end) if end >= total - 1e-6 => return None,
        Some(end) => (end - WINDOW_OVERLAP_SECONDS).max(0.0),
    };
    let end = if total - start <= size + WINDOW_TAIL_SECONDS.min(size / 2.0) { total } else { start + size };
    Some((start, end))
}

/// Back-to-back pieces for text-only models.
fn next_piece(previous_end: Option<f64>, total: f64, size: f64) -> Option<(f64, f64)> {
    let start = previous_end.unwrap_or(0.0);
    if start >= total - 1e-6 { return None; }
    // A last piece under a few seconds joins the one before.
    let end = if total - start <= size + 5.0 { total } else { start + size };
    Some((start, end))
}

/// One window's lines, times relative to the window.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowResult {
    pub start: f64,
    pub end: f64,
    pub segments: Vec<(f64, f64, String, Option<String>)>,
}

impl WindowResult {
    fn to_json(&self) -> Value {
        json!({"start":self.start,"end":self.end,"result":{"segments":self.segments.iter().map(|(a,b,t,s)| json!({"start":a,"end":b,"text":t,"speaker":s})).collect::<Vec<_>>()}})
    }
    fn from_json(v: &Value) -> Option<Self> {
        let segments = v["result"]["segments"].as_array()?.iter().map(|s| Some((s["start"].as_f64()?, s["end"].as_f64()?, s["text"].as_str()?.to_string(), s["speaker"].as_str().map(str::to_string)))).collect::<Option<Vec<_>>>()?;
        Some(WindowResult { start: v["start"].as_f64()?, end: v["end"].as_f64()?, segments })
    }
}

/// The text of a reply without MOSS's speaker labels and timestamps.
pub fn plain_text(reply: &Value) -> String {
    let segments = reply["segments"].as_array().filter(|s| !s.is_empty());
    let text = match segments {
        Some(s) => s.iter().filter_map(|x| x["text"].as_str()).map(clean).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(""),
        None => clean(reply["text"].as_str().unwrap_or("")),
    };
    text.trim().to_string()
}

/// Drops `[S01]`-style speaker labels and `[12.34]`-style timestamps the diarizing model writes into its text.
fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('[') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        match tail.find(']') {
            Some(j) if is_marker(&tail[1..j]) => rest = &tail[j + 1..],
            _ => { out.push('['); rest = &tail[1..]; }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// `S01`-style speaker labels and `12.34` / `01:02.5`-style timestamps.
fn is_marker(inner: &str) -> bool {
    let speaker = inner.strip_prefix('S').is_some_and(|d| !d.is_empty() && d.len() <= 3 && d.chars().all(|c| c.is_ascii_digit()));
    let time = !inner.is_empty() && inner.len() <= 12 && inner.chars().any(|c| c.is_ascii_digit()) && inner.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ':');
    speaker || time
}

fn characters(text: &str) -> usize { text.chars().filter(|c| c.is_alphanumeric()).count() }

/// The reply to one window as lines relative to the window: the model's own segments when it gives them (MOSS),
/// otherwise one line spanning the window.
fn window_lines(reply: &Value, duration: f64, speakers: bool) -> Vec<(f64, f64, String, Option<String>)> {
    if let Some(segments) = reply["segments"].as_array().filter(|s| !s.is_empty()) {
        return segments.iter().filter_map(|s| {
            let (a, b) = (s["start"].as_f64()?, s["end"].as_f64()?);
            let text = clean(s["text"].as_str().unwrap_or(""));
            if text.is_empty() || !a.is_finite() || !b.is_finite() || a < 0.0 || a >= duration { return None; }
            let b = b.min(duration);
            if b <= a { return None; }
            let speaker = if speakers { Some(match &s["speaker"] { Value::String(x) if !x.is_empty() => x.clone(), Value::Number(n) => n.to_string(), _ => "unresolved".into() }) } else { None };
            Some((a, b, text, speaker))
        }).collect();
    }
    let text = plain_text(reply);
    if text.is_empty() { return vec![]; }
    vec![(0.0, duration, text, speakers.then(|| "unresolved".to_string()))]
}

fn silent(pcm: &[u8]) -> bool {
    let n = pcm.len() / 2;
    if n == 0 { return true; }
    let sum: f64 = pcm.chunks_exact(2).map(|c| { let v = i16::from_le_bytes([c[0], c[1]]) as f64; v * v }).sum();
    (sum / n as f64).sqrt() < 3.3
}

/// The recording's audio between two times as one 16 kHz mono WAV; gaps between files are silence.
fn window_audio(files: &[(crate::audio_chunks::AudioChunks, f64)], start: f64, end: f64) -> Result<Vec<u8>, String> {
    let frames = ((end - start) * 16000.0).round() as usize;
    let mut pcm = vec![0u8; frames * 2];
    for (plan, offset) in files {
        let first = ((start - offset) * 16000.0).round().max(0.0) as u64;
        let last = (((end - offset) * 16000.0).round().max(0.0) as u64).min(plan.frames);
        if first >= last { continue; }
        let bytes = plan.bytes(first, last - first)?;
        let data = &bytes[bytes.len() - (last - first) as usize * 2..];
        let at = (((offset + first as f64 / 16000.0) - start) * 16000.0).round().max(0.0) as usize * 2;
        let n = data.len().min(pcm.len().saturating_sub(at));
        pcm[at..at + n].copy_from_slice(&data[..n]);
    }
    Ok(wav(pcm))
}

pub(crate) fn wav(pcm: Vec<u8>) -> Vec<u8> {
    let mut wav = b"RIFF".to_vec();
    wav.extend((36u32 + pcm.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1, 0, 1, 0]);
    wav.extend(16000u32.to_le_bytes());
    wav.extend(32000u32.to_le_bytes());
    wav.extend([2, 0, 16, 0]);
    wav.extend(b"data");
    wav.extend((pcm.len() as u32).to_le_bytes());
    wav.extend(pcm);
    wav
}

/// Where a request goes: a built-in model or an external OpenAI-compatible transcription API.
enum Target { Builtin(Model), External { url: String, model: String, key: Option<String> } }

fn target(r: &Value) -> Result<Target, String> {
    let p = &r["provider"];
    if p["speech"] == "builtin" {
        let c = catalog();
        return c.model(p["model"].as_str().unwrap_or("")).cloned().map(Target::Builtin).ok_or_else(|| "waiting_speech_model".into());
    }
    let base = p["base_url"].as_str().ok_or("waiting_model")?.trim_end_matches('/');
    let key = match p["secret_ref"].as_str() { Some(reference) => Some(crate::workflows::secret(reference).ok_or("waiting_authorization")?), None => None };
    Ok(Target::External { url: format!("{base}/audio/transcriptions"), model: r["assignment"]["model"]["model_id"].as_str().unwrap_or("").to_string(), key })
}

/// One window to the target; `(reply, model CPU ms)`.
fn request(t: &Target, wav: Vec<u8>, seconds: f64) -> Result<(Value, i64), String> {
    match t {
        Target::Builtin(m) => {
            let e = engine()?;
            let c = catalog();
            let lease = e.servers.lease(e, &c, m, true)?;
            let tokens = m.speakers.then(|| ((seconds * TOKENS_PER_SECOND).ceil() as u32 + 256).min(32768));
            let out = lease.transcribe(&wav, tokens);
            let cpu = lease.cpu_ms();
            out.map(|v| (v, cpu))
        }
        Target::External { url, model, key } => {
            let client = reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(600))
                .build().map_err(|_| "offline".to_string())?;
            let form = reqwest::blocking::multipart::Form::new().text("model", model.clone())
                .part("file", reqwest::blocking::multipart::Part::bytes(wav).file_name("audio.wav").mime_str("audio/wav").map_err(|_| "offline".to_string())?);
            let mut req = client.post(url).multipart(form);
            if let Some(k) = key { req = req.bearer_auth(k); }
            let response = req.send().map_err(|e| if e.is_timeout() { "timeout".to_string() } else { "offline".to_string() })?;
            let status = response.status().as_u16();
            if status != 200 { return Err(format!("http_{status}")); }
            let v: Value = response.json().map_err(|_| "bad_json".to_string())?;
            Ok((v, 0))
        }
    }
}

pub fn run(store: &SharedStore, r: &Value) -> Result<Value, String> {
    let input = &r["input"];
    let job = &r["job"];
    let mut files = Vec::new();
    for file in input["files"].as_array().ok_or("missing_source")? {
        let plan = crate::audio_chunks::AudioChunks::for_voice(std::path::Path::new(file["path"].as_str().ok_or("missing_source")?))?;
        files.push((plan, file["offset"].as_f64().unwrap_or(0.)));
    }
    let total = files.iter().map(|(p, o)| o + p.frames as f64 / 16000.).fold(0., f64::max);
    if total <= 0. { return Err("missing_source".into()); }
    let mode = r["mode"].as_str().unwrap_or("conversation");
    let speakers = mode == "conversation";
    let t = target(r)?;
    let (chunk, producer) = match &t {
        Target::Builtin(m) => (m.chunk_seconds, json!({"model_id":m.repo,"model_revision":m.revision,"processor_version":PROCESSOR})),
        Target::External { model, .. } => (60.0, json!({"model_id":model,"model_revision":r["provider"]["provider_id"],"processor_version":PROCESSOR})),
    };
    let size0 = if speakers { WINDOW_SECONDS.min(chunk.max(WINDOW_MIN_SECONDS)) } else { chunk };
    let identity = json!({"format":"speech-windows/1","mode":mode,"revision":input["revision"],"config_revision":r["config_revision"],"producer":producer,"total":total});
    let mut state = job["checkpoint"]["speaker_windows"].clone();
    if state["identity"] != identity { state = json!({"identity":identity,"size":size0,"windows":[]}); }
    let mut cpu_ms: i64 = 0;
    loop {
        let previous = state["windows"].as_array().and_then(|w| w.last()).and_then(|w| w["end"].as_f64());
        let size = state["size"].as_f64().unwrap_or(size0);
        let next = if speakers { next_window(previous, total, size) } else { next_piece(previous, total, size) };
        let Some((start, end)) = next else { break };
        {
            let s = lock(store);
            s.workflow_reply_allowed(r).map_err(|e| e.message())?;
            s.job_command(&json!({"action":"heartbeat","id":job["id"],"owner":job["owner"],"attempt":job["attempt"],"lease_ms":1_900_000})).map_err(|e| e.message())?;
            let stage = if previous.is_none() { "loading_model" } else { "transcribing" };
            let _ = s.media_job_progress(job, &json!({"stage":stage,"completed_seconds":start,"total_seconds":total,"cancellation_supported":true}));
        }
        let audio = window_audio(&files, start, end)?;
        let window = if silent(&audio[44..]) {
            WindowResult { start, end, segments: vec![] }
        } else {
            match ledgered(store, r, || request(&t, audio, end - start)) {
                Ok((reply, cpu)) => { cpu_ms += cpu; WindowResult { start, end, segments: window_lines(&reply, end - start, speakers) } }
                Err(e) if e == "speech_rejected" && size > WINDOW_MIN_SECONDS && speakers => {
                    state["size"] = json!((size / 2.).max(WINDOW_MIN_SECONDS));
                    continue;
                }
                Err(e) => return Err(e),
            }
        };
        state["windows"].as_array_mut().ok_or("invalid_checkpoint")?.push(window.to_json());
        let s = lock(store);
        let mut checkpoint = s.job_command(&json!({"action":"get","id":job["id"]})).map_err(|e| e.message())?["checkpoint"].clone();
        if !checkpoint.is_object() { checkpoint = json!({}); }
        checkpoint["speaker_windows"] = state.clone();
        s.job_command(&json!({"action":"checkpoint","id":job["id"],"owner":job["owner"],"attempt":job["attempt"],"checkpoint":checkpoint})).map_err(|e| e.message())?;
    }
    lock(store).workflow_reply_allowed(r).map_err(|e| e.message())?;
    let _ = lock(store).media_job_progress(job, &json!({"stage":"finalizing","completed_seconds":total,"total_seconds":total,"cancellation_supported":true}));
    let windows: Vec<WindowResult> = state["windows"].as_array().into_iter().flatten().filter_map(WindowResult::from_json).collect();
    let mut out = stitch(input["scope"].as_str().unwrap_or(""), input["revision"].as_str().unwrap_or(""), mode, &windows, &input["entries"]);
    out["producer"] = producer;
    out["cpu_seconds"] = json!((cpu_ms as f64 / 1000. * 1000.).round() / 1000.);
    out["policy"] = input["policy"].clone();
    Ok(out)
}

/// One model call in the shared call ledger (`ai_calls`), so daily limits and usage count windows like any call.
fn ledgered(store: &SharedStore, r: &Value, call: impl FnOnce() -> Result<(Value, i64), String>) -> Result<(Value, i64), String> {
    let external = r["provider"]["speech"] == "external";
    let id = {
        let store = lock(store);
        if external {
            store.workflow_reply_allowed(r).map_err(|e| e.message())?;
        }
        store.workflow_call_start(r).map_err(|e| e.message())?
    };
    let reply = call();
    let store = lock(store);
    match reply {
        Ok((output, cpu)) => {
            let allowed = !external || store.workflow_reply_allowed(r).is_ok();
            let error = (!allowed).then_some("source_or_configuration_changed");
            let status = if allowed { "ok" } else { "cancelled" };
            let _ = store.workflow_call_finish(&id, status, error, &super::reported_usage(&output));
            if let Some(error) = error { return Err(error.into()); }
            Ok((output, cpu))
        }
        Err(error) => {
            let status = if error == "timeout" { "timeout" } else { "error" };
            let _ = store.workflow_call_finish(&id, status, Some(&error), &Value::Null);
            Err(error)
        }
    }
}

/// MOSS sometimes writes one sentence twice, under two speakers, at the same time (seen in its own output within a
/// single window, so not an effect of stitching). A line that overlaps an earlier line of another speaker for most of
/// its length and says nearly the same thing is that echo: the longer text stays, the first on a tie. The same
/// speaker repeating themselves, and different speakers saying different things at once, are never touched.
/// Returns how many lines were removed. `kept` is sorted by start time.
fn drop_echoes(kept: &mut Vec<(f64, f64, String, Option<usize>)>) -> u64 {
    let mut removed = 0u64;
    let mut i = 0;
    while i < kept.len() {
        let mut gone = false;
        let mut j = i + 1;
        while j < kept.len() && kept[j].0 < kept[i].1 {
            let (a, b) = (&kept[i], &kept[j]);
            let overlap = a.1.min(b.1) - a.0.max(b.0);
            let shorter = (a.1 - a.0).min(b.1 - b.0);
            if a.3 != b.3 && shorter > 0.0 && overlap / shorter >= ECHO_OVERLAP && similarity(&a.2, &b.2) >= ECHO_SIMILARITY {
                removed += 1;
                if characters(&b.2) > characters(&a.2) { kept.remove(i); gone = true; break; }
                kept.remove(j);
                continue;
            }
            j += 1;
        }
        if !gone { i += 1; }
    }
    removed
}

/// Dice coefficient over character pairs of the texts without spaces and punctuation; 1.0 for equal text.
fn similarity(a: &str, b: &str) -> f64 {
    let norm = |s: &str| -> Vec<char> { s.chars().filter(|c| c.is_alphanumeric()).collect() };
    let (x, y) = (norm(a), norm(b));
    if x == y { return 1.0; }
    if x.len() < 2 || y.len() < 2 { return 0.0; }
    let pairs = |v: &Vec<char>| -> HashMap<(char, char), usize> {
        let mut m = HashMap::new();
        for w in v.windows(2) { *m.entry((w[0], w[1])).or_insert(0) += 1; }
        m
    };
    let (px, py) = (pairs(&x), pairs(&y));
    let shared: usize = px.iter().map(|(k, n)| (*n).min(py.get(k).copied().unwrap_or(0))).sum();
    2.0 * shared as f64 / ((x.len() - 1) + (y.len() - 1)) as f64
}

/// Each stretch of speech is taken from the window where it sits furthest from an edge.
fn owned(windows: &[WindowResult], wi: usize, a: f64, b: f64) -> bool {
    let middle = (a + b) / 2.0;
    let low = (wi > 0).then(|| (windows[wi].start + windows[wi - 1].end) / 2.0);
    let high = (wi + 1 < windows.len()).then(|| (windows[wi + 1].start + windows[wi].end) / 2.0);
    !(low.is_some_and(|c| middle < c) || high.is_some_and(|c| middle >= c))
}

/// Windows joined into one transcript. With speakers, labels of neighbouring windows that cover the same speech in
/// the overlap become one speaker; names given to earlier speakers carry over through `entries`
/// (`{"interval":[a,b],"correction_key"}`) to the new speaker that covers them most.
pub fn stitch(scope: &str, revision: &str, mode: &str, windows: &[WindowResult], entries: &Value) -> Value {
    let speakers_mode = mode == "conversation";
    // (window, local label) -> speaker index; per window the placed lines in absolute time.
    let mut owner: HashMap<(usize, String), usize> = HashMap::new();
    let mut members: Vec<Vec<(usize, String)>> = vec![];
    let mut placed: Vec<Vec<(f64, f64, usize)>> = vec![];
    if speakers_mode {
        for (wi, w) in windows.iter().enumerate() {
            let segs: Vec<(f64, f64, String)> = w.segments.iter().map(|(a, b, _, s)| (w.start + a, (w.start + b).min(w.end), s.clone().unwrap_or_else(|| "unresolved".into()))).collect();
            let mut locals: Vec<String> = vec![];
            for (_, _, l) in &segs { if !locals.contains(l) && l != "unresolved" { locals.push(l.clone()); } }
            let mut taken: BTreeMap<String, usize> = BTreeMap::new();
            if wi > 0 {
                let (low, high) = (w.start, windows[wi - 1].end);
                let mut together: BTreeMap<String, BTreeMap<usize, f64>> = BTreeMap::new();
                for (a, b, local) in segs.iter().filter(|s| s.2 != "unresolved") {
                    for (x, y, target) in &placed[wi - 1] {
                        let seconds = b.min(*y).min(high) - a.max(*x).max(low);
                        if seconds > 0.0 { *together.entry(local.clone()).or_default().entry(*target).or_default() += seconds; }
                    }
                }
                let mut order: Vec<(&String, f64)> = together.iter().map(|(l, m)| (l, m.values().sum::<f64>())).collect();
                order.sort_by(|x, y| y.1.total_cmp(&x.1));
                for (local, sum) in order {
                    let Some((target, seconds)) = together[local].iter().max_by(|x, y| x.1.total_cmp(y.1)).map(|(t, s)| (*t, *s)) else { continue };
                    if seconds >= OVERLAP_MIN_SECONDS && seconds / sum >= OVERLAP_SHARE && !taken.values().any(|t| *t == target) {
                        taken.insert(local.clone(), target);
                    }
                }
            }
            for local in &locals {
                let index = *taken.entry(local.clone()).or_insert_with(|| { members.push(vec![]); members.len() - 1 });
                owner.insert((wi, local.clone()), index);
                members[index].push((wi, local.clone()));
            }
            placed.push(segs.iter().filter_map(|(a, b, l)| owner.get(&(wi, l.clone())).map(|i| (*a, *b, *i))).collect());
        }
    }
    let mut kept: Vec<(f64, f64, String, Option<usize>)> = vec![];
    let mut dropped = 0u64;
    for (wi, w) in windows.iter().enumerate() {
        for (a, b, text, local) in &w.segments {
            let (a, b) = (w.start + a, (w.start + b).min(w.end));
            if b <= a || !owned(windows, wi, a, b) { continue; }
            if speakers_mode && b - a < SHORT_SECONDS && characters(text) <= SHORT_CHARACTERS { dropped += 1; continue; }
            let speaker = local.as_ref().and_then(|l| owner.get(&(wi, l.clone())).copied());
            kept.push((a, b, text.clone(), speaker));
        }
    }
    kept.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.total_cmp(&y.1)));
    if speakers_mode { dropped += drop_echoes(&mut kept); }
    // Speakers numbered in order of first appearance.
    let mut order: Vec<usize> = vec![];
    for (_, _, _, s) in &kept { if let Some(s) = s { if !order.contains(s) { order.push(*s); } } }
    let mut people: HashMap<usize, (String, String, Option<String>, f64)> = HashMap::new();
    for (number, index) in order.iter().enumerate() {
        let mut m = members[*index].clone();
        m.sort();
        let key = format!("recording-speaker:{}", &candid_store::sha256_hex(serde_json::to_vec(&json!([PROCESSOR, scope, revision, m])).unwrap_or_default())[..20]);
        let spans: Vec<(f64, f64)> = kept.iter().filter(|s| s.3 == Some(*index)).map(|s| (s.0, s.1)).collect();
        let mut weight: BTreeMap<String, f64> = BTreeMap::new();
        for entry in entries.as_array().into_iter().flatten() {
            let (Some(correction), Some(x), Some(y)) = (entry["correction_key"].as_str(), entry["interval"][0].as_f64(), entry["interval"][1].as_f64()) else { continue };
            for (a, b) in &spans { *weight.entry(correction.into()).or_default() += (b.min(y) - a.max(x)).max(0.0); }
        }
        let correction = weight.iter().max_by(|x, y| x.1.total_cmp(y.1)).filter(|(_, w)| **w > 0.0).map(|(k, _)| k.clone());
        let seconds = spans.iter().map(|(a, b)| b - a).sum::<f64>();
        people.insert(*index, (key, format!("说话人 {}", number + 1), correction, seconds));
    }
    let round = |x: f64| (x * 1000.0).round() / 1000.0;
    let segments: Vec<Value> = kept.iter().map(|(a, b, text, s)| {
        if !speakers_mode {
            return json!({"start_seconds":round(*a),"end_seconds":round(*b),"text":text,"speaker":null,"label":null,"voice_ref":null,"match":null,"correction_key":null});
        }
        match s.and_then(|i| people.get(&i)) {
            Some((key, label, correction, _)) => json!({"start_seconds":round(*a),"end_seconds":round(*b),"text":text,"speaker":key,"label":label,"voice_ref":null,"match":null,"correction_key":correction}),
            None => json!({"start_seconds":round(*a),"end_seconds":round(*b),"text":text,"speaker":"unresolved","label":"未确定说话人","voice_ref":null,"match":null,"correction_key":null}),
        }
    }).collect();
    let unresolved = if speakers_mode { kept.iter().filter(|s| s.3.is_none()).count() } else { 0 };
    let speakers: Vec<Value> = order.iter().filter_map(|i| people.get(i)).map(|(key, label, _, seconds)| json!({"key":key,"label":label,"voice_ref":null,"seconds":round(*seconds)})).collect();
    json!({"format":"recording-speakers/2","mode":if speakers_mode {"conversation"} else {"quick"},"revision":revision,"segments":segments,
        "speakers":speakers,"speaker_count":speakers.len(),"unresolved_segments":unresolved,"dropped_segments":dropped,"voice_refs":[]})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_window(lines: Vec<(f64, f64, &str, &str)>) -> WindowResult {
        WindowResult { start: 0.0, end: 600.0, segments: lines.into_iter().map(|(a, b, t, s)| (a, b, t.to_string(), Some(s.to_string()))).collect() }
    }

    fn texts(out: &Value) -> Vec<(String, String)> {
        out["segments"].as_array().unwrap().iter().map(|s| (s["label"].as_str().unwrap().to_string(), s["text"].as_str().unwrap().to_string())).collect()
    }

    #[test]
    fn a_sentence_the_model_gives_to_two_speakers_at_once_is_kept_once() {
        // The same opening line at 0:02 under two speakers, the second a little different and a little longer.
        let w = one_window(vec![
            (2.0, 6.0, "大家好，今天我们开始开会", "S01"),
            (2.1, 6.2, "大家好，今天我们开始开会了", "S02"),
            (7.0, 9.0, "好的，那先讲第一项", "S02"),
        ]);
        let out = stitch("s", "r", "conversation", &[w], &json!([]));
        let lines = texts(&out);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0].1, "大家好，今天我们开始开会了", "the longer text stays");
        assert_eq!(out["dropped_segments"], 1);
    }

    #[test]
    fn real_repeats_and_real_crosstalk_are_left_alone() {
        let w = one_window(vec![
            // One person saying the same thing twice in a row: not an echo.
            (10.0, 12.0, "对对对对", "S01"),
            (12.5, 14.5, "对对对对", "S01"),
            // Two people talking over each other: different words.
            (20.0, 24.0, "我觉得应该先做这个", "S01"),
            (21.0, 25.0, "不行预算还没批下来", "S02"),
            // Same words by two speakers, but one after the other, not at the same time.
            (30.0, 32.0, "明白了", "S01"),
            (40.0, 42.0, "明白了", "S02"),
        ]);
        let out = stitch("s", "r", "conversation", &[w], &json!([]));
        assert_eq!(texts(&out).len(), 6);
        assert_eq!(out["dropped_segments"], 0);
    }

    #[test]
    fn text_only_engines_never_drop_lines_as_echoes() {
        let w = WindowResult { start: 0.0, end: 60.0, segments: vec![(2.0, 6.0, "同一句话".into(), None), (2.0, 6.0, "同一句话".into(), None)] };
        let out = stitch("s", "r", "quick", &[w], &json!([]));
        assert_eq!(texts_len(&out), 2);
    }

    fn texts_len(out: &Value) -> usize { out["segments"].as_array().unwrap().len() }

    #[test]
    fn similarity_reads_alike_without_spaces_and_punctuation() {
        assert_eq!(similarity("你好，世界", "你好 世界"), 1.0);
        assert!(similarity("大家好今天开会", "大家好今天开会啊") >= 0.9);
        assert!(similarity("我觉得应该先做这个", "不行预算还没批下来") < 0.3);
        assert_eq!(similarity("a", "b"), 0.0);
    }

    #[test]
    fn labels_and_timestamps_leave_the_text() {
        assert_eq!(clean("[S01] 你好 [3.20]"), "你好");
        assert_eq!(clean("数组[i] 不动"), "数组[i] 不动");
        assert_eq!(plain_text(&json!({"text":"x","segments":[{"text":"[S01]今天"},{"text":"[S02]开会"}]})), "今天开会");
    }

    #[test]
    fn neighbouring_windows_join_speakers_in_the_overlap() {
        let a = WindowResult { start: 0.0, end: 600.0, segments: vec![(10.0, 20.0, "开场".into(), Some("S01".into())), (550.0, 590.0, "第一位继续说".into(), Some("S01".into())), (590.0, 599.0, "第二位".into(), Some("S02".into()))] };
        // The second window calls the same people the other way round.
        let b = WindowResult { start: 540.0, end: 900.0, segments: vec![(10.0, 50.0, "第一位继续说".into(), Some("S02".into())), (50.0, 59.0, "第二位".into(), Some("S01".into())), (100.0, 120.0, "第二位后来".into(), Some("S01".into()))] };
        let out = stitch("r", "v", "conversation", &[a, b], &json!([]));
        assert_eq!(out["speaker_count"], 2);
        let lines = out["segments"].as_array().unwrap();
        let who = |text: &str| lines.iter().find(|l| l["text"] == text).unwrap()["label"].clone();
        assert_eq!(who("开场"), "说话人 1");
        assert_eq!(who("第二位后来"), "说话人 2");
        // The overlap's speech appears once.
        assert_eq!(lines.iter().filter(|l| l["text"] == "第一位继续说").count(), 1);
    }

    #[test]
    fn text_only_pieces_follow_each_other() {
        assert_eq!(next_piece(None, 70.0, 30.0), Some((0.0, 30.0)));
        assert_eq!(next_piece(Some(30.0), 70.0, 30.0), Some((30.0, 60.0)));
        assert_eq!(next_piece(Some(60.0), 70.0, 30.0), Some((60.0, 70.0)));
        assert_eq!(next_piece(Some(70.0), 70.0, 30.0), None);
        // A tail of a few seconds joins the piece before it.
        assert_eq!(next_piece(Some(30.0), 63.0, 30.0), Some((30.0, 63.0)));
    }
}

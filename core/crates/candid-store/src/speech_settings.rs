//! Which speech engine transcribes recordings (ADR-026): one of the built-in models the core downloads and runs
//! itself, or an external OpenAI-compatible transcription API from the model sources. The service owns the files
//! and reports which built-in models are on disk (`speech_installed`); the store only keeps the choice and that
//! list, so a recording job can be prepared (or kept waiting) without touching the file system.
use crate::{Result, TimelineError, TimelineStore};
use serde_json::{json, Value};

const SETTINGS_KEY: &str = "speech.settings/1";
const INSTALLED_KEY: &str = "speech.installed/1";
/// The built-in models: id, whether it labels speakers. Names, sizes and files live in the service's catalogue.
pub const SPEECH_MODELS: [(&str, bool); 5] = [("sensevoice", false), ("qwen3-asr", false), ("qwen3-asr-1.7b-8bit", false), ("qwen3-asr-1.7b-6bit", false), ("moss", true)];
/// The provider id a built-in model is recorded under in the call ledger and in transcripts' producer.
pub const BUILTIN_PROVIDER: &str = "candid-speech";

fn bad(s: &str) -> TimelineError { TimelineError::InvalidInput(s.into()) }

pub fn speech_model_speakers(id: &str) -> Option<bool> {
    SPEECH_MODELS.iter().find(|(m, _)| *m == id).map(|(_, s)| *s)
}

impl TimelineStore {
    /// Uses the same approval as other exports of microphone data. Editing the provider invalidates consent.
    pub fn dictation_provider(&self, provider_id: &str) -> Result<Value> {
        let config = self.model_config()?;
        let provider = config["providers"].as_array().into_iter().flatten()
            .find(|p| p["provider_id"] == provider_id && p["enabled"] == true && provider_id != "candid-local-voice")
            .ok_or_else(|| bad("waiting_model"))?;
        if !matches!(provider["api"].as_str(), Some("openai-chat" | "openai-responses" | "other")) {
            return Err(bad("unsupported_model_api"));
        }
        self.speech_export_allowed(provider, "mac_microphone")?;
        Ok(provider.clone())
    }

    pub(crate) fn speech_export_allowed(&self, provider: &Value, source: &str) -> Result<()> {
        let provider_id = provider["provider_id"].as_str().ok_or_else(|| bad("waiting_model"))?;
        let url = provider["base_url"].as_str().unwrap_or("");
        let local = crate::is_loopback(url);
        let denied = || TimelineError::Denied("waiting_authorization".into());
        match provider["destination"].as_str() {
            Some("on_device") if local => {}
            Some("on_device") | None => return Err(denied()),
            Some("self_hosted" | "cloud") if local => {}
            Some("self_hosted" | "cloud") => {
                let key = format!("workflows.approval/1:{source}:{provider_id}");
                // The recording route adds an internal speech marker to the persisted provider.
                let mut configured = provider.clone();
                if configured["speech"] == "external" {
                    configured.as_object_mut().unwrap().remove("speech");
                }
                if self.wf_get(&key)? != crate::sha256_hex(&serde_json::to_vec(&configured)?) {
                    return Err(denied());
                }
            }
            _ => return Err(denied()),
        }
        Ok(())
    }

    /// `{"use":"builtin"|"external","model":<built-in id>,"external":{"provider_id","model_id"}|null}`. A new
    /// library uses MOSS (speakers) until the user picks another; nothing runs before a model is downloaded.
    pub fn speech_settings(&self) -> Result<Value> {
        let v = self.wf_get(SETTINGS_KEY)?;
        let model = v["model"].as_str().filter(|m| speech_model_speakers(m).is_some()).unwrap_or("moss");
        let external = if v["external"]["provider_id"].is_string() && v["external"]["model_id"].is_string() { v["external"].clone() } else { Value::Null };
        let using = if v["use"] == "external" && !external.is_null() { "external" } else { "builtin" };
        // Where model files are downloaded from (an id from the service's catalogue); empty means its default.
        let source = v["source"].as_str().filter(|s| !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')).unwrap_or("");
        Ok(json!({"version":1,"use":using,"model":model,"external":external,"source":source}))
    }

    /// Only the download source changes; transcription is unaffected, so nothing is re-queued.
    pub fn save_speech_source(&self, source: &str) -> Result<Value> {
        if source.is_empty() || source.len() > 32 || !source.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') { return Err(bad("下载源无效")); }
        let mut v = self.wf_get(SETTINGS_KEY)?;
        if !v.is_object() { v = json!({"version":1}); }
        v["source"] = json!(source);
        self.wf_put(SETTINGS_KEY, &v)?;
        self.speech_settings()
    }

    pub fn save_speech_settings(&self, v: &Value) -> Result<Value> {
        let using = v["use"].as_str().unwrap_or("builtin");
        if !["builtin", "external"].contains(&using) { return Err(bad("语音设置无效")); }
        let model = v["model"].as_str().unwrap_or("moss");
        if speech_model_speakers(model).is_none() { return Err(bad("没有这个语音模型")); }
        let external = &v["external"];
        if using == "external" {
            let (Some(p), Some(m)) = (external["provider_id"].as_str(), external["model_id"].as_str()) else { return Err(bad("请选择外部转写服务")) };
            let config = self.model_config()?;
            if !config["providers"].as_array().into_iter().flatten().any(|x| x["provider_id"] == p && x["enabled"] == true) || m.trim().is_empty() {
                return Err(bad("外部转写服务不存在或未启用"));
            }
        }
        let source = self.speech_settings()?["source"].clone();
        let saved = json!({"version":1,"use":using,"model":model,"source":source,
            "external":if external["provider_id"].is_string() { json!({"provider_id":external["provider_id"],"model_id":external["model_id"]}) } else { Value::Null }});
        self.wf_put(SETTINGS_KEY, &saved)?;
        self.speech_changed()?;
        self.speech_settings()
    }

    /// The built-in models whose files are on disk and verified, as the service last saw them.
    pub fn speech_installed(&self) -> Result<Vec<String>> {
        Ok(self.wf_get(INSTALLED_KEY)?.as_array().into_iter().flatten().filter_map(|m| m.as_str().map(str::to_string)).collect())
    }

    pub fn set_speech_installed(&self, models: &[String]) -> Result<()> {
        self.wf_put(INSTALLED_KEY, &json!(models))?;
        self.speech_changed()
    }

    /// The recording scan and the job queue look again: a model became usable or the choice changed.
    fn speech_changed(&self) -> Result<()> {
        self.db.execute("UPDATE background_revisions SET revision=revision+1 WHERE domain='workflows'", &[])
    }

    /// The engine a recording job uses now, or `waiting_speech_model` when the chosen built-in model is not
    /// downloaded yet. Returns `(provider, assignment, mode)`; `mode` is `conversation` for a model with speakers.
    pub(crate) fn recording_engine(&self) -> Result<(Value, Value, &'static str)> {
        let s = self.speech_settings()?;
        if s["use"] == "external" {
            let config = self.model_config()?;
            let pid = s["external"]["provider_id"].as_str().unwrap_or("");
            let provider = config["providers"].as_array().into_iter().flatten().find(|p| p["provider_id"] == pid && p["enabled"] == true).cloned()
                .ok_or_else(|| bad("waiting_model"))?;
            let mut provider = provider;
            provider["speech"] = json!("external");
            return Ok((provider, json!({"model":{"provider_id":pid,"model_id":s["external"]["model_id"]}}), "quick"));
        }
        let model = s["model"].as_str().unwrap_or("moss").to_string();
        if !self.speech_installed()?.contains(&model) { return Err(bad("waiting_speech_model")); }
        let speakers = speech_model_speakers(&model).unwrap_or(false);
        // The built-in engine listens on loopback; the address is filled in by the service when it runs.
        let provider = json!({"provider_id":BUILTIN_PROVIDER,"speech":"builtin","model":model,"base_url":"http://127.0.0.1:0","destination":"on_device","enabled":true});
        Ok((provider, json!({"model":{"provider_id":BUILTIN_PROVIDER,"model_id":model}}), if speakers { "conversation" } else { "quick" }))
    }
}

//! Shared failure handling for model calls.
//!
//! Timeouts and an unreachable model are retried by the worker after a growing delay; output that is not valid
//! JSON is left to the caller, which can ask once more with [`json_repair_messages`].
use serde_json::{json, Value};

/// Transport interruptions and temporary service responses leave work queued.
pub fn waiting_reason(code: &str) -> Option<&'static str> {
    match code {
        "offline" | "transport" | "response_read" => Some("waiting_model_offline"),
        "timeout" | "http_408" | "http_504" => Some("waiting_model_timeout"),
        "http_429" => Some("waiting_model_rate_limit"),
        _ if code.strip_prefix("http_").and_then(|n| n.parse::<u16>().ok())
            .is_some_and(|n| (500..600).contains(&n)) => Some("waiting_model_unavailable"),
        _ => None,
    }
}

/// The JSON object or array inside a model reply, tolerating a code fence or chatter around it.
pub fn extract_json(text: &str) -> Option<Value> {
    let text = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        return Some(v);
    }
    let start = text.find(['{', '['])?;
    let close = if text.as_bytes()[start] == b'{' { '}' } else { ']' };
    let end = text.rfind(close)?;
    serde_json::from_str(text.get(start..=end)?).ok()
}

/// Messages for the single repair attempt: the original conversation, the bad reply, and a short instruction.
pub fn json_repair_messages(messages: &Value, bad_reply: &str) -> Value {
    let mut all = messages.as_array().cloned().unwrap_or_default();
    all.push(json!({"role":"assistant","content":bad_reply.chars().take(4000).collect::<String>()}));
    all.push(json!({"role":"user","content":"上一条回复不是符合结构的 JSON。只输出符合结构的 JSON，不要任何其他文字。"}));
    json!(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_interruptions_wait_but_bad_requests_fail() {
        assert_eq!(waiting_reason("timeout"), Some("waiting_model_timeout"));
        assert_eq!(waiting_reason("offline"), Some("waiting_model_offline"));
        assert_eq!(waiting_reason("http_429"), Some("waiting_model_rate_limit"));
        assert_eq!(waiting_reason("http_503"), Some("waiting_model_unavailable"));
        assert_eq!(waiting_reason("http_400"), None);
    }

    #[test]
    fn json_is_found_inside_fences_and_chatter() {
        assert_eq!(extract_json("{\"a\":1}"), Some(json!({"a":1})));
        assert_eq!(extract_json("好的：\n```json\n{\"a\":[1,2]}\n```"), Some(json!({"a":[1,2]})));
        assert_eq!(extract_json("[1]"), Some(json!([1])));
        assert_eq!(extract_json("没有 JSON"), None);
        assert_eq!(extract_json("{broken"), None);
    }

    #[test]
    fn repair_keeps_the_conversation_and_appends_two_turns() {
        let m = json_repair_messages(&json!([{"role":"user","content":"x"}]), "oops");
        assert_eq!(m.as_array().unwrap().len(), 3);
        assert_eq!(m[1]["content"], "oops");
    }
}

use candid_store::ai_conversations::{decode_legacy_conversation, ChatRole};
use serde_json::{json, Value};

const FIXTURE: &[u8] =
    include_bytes!("../../../fixtures/ai-chats/legacy/7076C3B8-7B23-46D0-AE43-A262989A3B2B.json");

#[test]
fn legacy_chat_preserves_the_swift_history() {
    let conversation = decode_legacy_conversation(FIXTURE).unwrap();
    assert_eq!(
        conversation.id.as_str(),
        "7076c3b8-7b23-46d0-ae43-a262989a3b2b"
    );
    assert_eq!(conversation.messages.len(), 5);
    assert_eq!(conversation.messages[2].role, ChatRole::Note);
    assert_eq!(
        conversation.messages[0].text,
        "【合成】找一下样例项目的会议回顾。"
    );
    assert_eq!(
        conversation.messages[0].context[0].id,
        "record:synthetic-meeting"
    );
    let earlier = &conversation.messages[1];
    assert!(earlier.text.contains("[[synthetic-meeting]]"));
    assert!(earlier.calls.is_none() && earlier.stopped.is_none());
    let last = &conversation.messages[4];
    assert_eq!(
        last.at.timestamp_millis() - earlier.at.timestamp_millis(),
        259_198_000
    );
    assert_eq!(last.actions[0].id, "synthetic-write");
    assert_eq!(
        last.calls.as_ref().unwrap()[0].records[0].event_id,
        "synthetic-note"
    );
    assert_eq!(last.stopped, Some(true));
    assert_eq!(
        serde_json::to_value(&conversation).unwrap()["updated"],
        json!("2026-11-03T09:00:00Z")
    );
}

#[test]
fn corrupt_files_are_rejected_without_exposing_personal_text() {
    let raw: Value = serde_json::from_slice(FIXTURE).unwrap();
    let assert_rejected = |input: &Value| {
        let error = decode_legacy_conversation(&serde_json::to_vec(input).unwrap()).unwrap_err();
        assert_eq!(error.code(), "invalid_input");
        assert!(!error.to_string().contains("SYNTHETIC private field"));
    };
    let mut invalid = raw.clone();
    invalid["messages"][0]["at"] = json!("SYNTHETIC private field");
    assert_rejected(&invalid);
    invalid = raw.clone();
    invalid["messages"][0]["role"] = json!("SYNTHETIC private field");
    assert_rejected(&invalid);
    invalid = raw.clone();
    invalid["messages"][1]["id"] = json!(raw["messages"][0]["id"].as_str().unwrap().to_lowercase());
    assert_rejected(&invalid);
    invalid = raw;
    invalid["id"] = json!("../SYNTHETIC private field");
    assert_rejected(&invalid);
    assert!(decode_legacy_conversation(&FIXTURE[..100]).is_err());
}

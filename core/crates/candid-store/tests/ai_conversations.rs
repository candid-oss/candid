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

#[test]
fn legacy_import_and_retention_preserve_identity_and_user_text() {
    use candid_store::{ai_conversations::RETENTION_MS, Clock, TimelineStore, Zone};
    use std::sync::{
        atomic::{AtomicI64, Ordering},
        Arc,
    };
    let chat = decode_legacy_conversation(FIXTURE).unwrap();
    let early = chat.messages[1].at.timestamp_millis();
    let virtual_time = Arc::new(AtomicI64::new(early + RETENTION_MS - 1));
    let clock = Clock::with(
        {
            let time = virtual_time.clone();
            move || time.load(Ordering::SeqCst)
        },
        Zone::named("UTC").unwrap(),
    );
    let root = candid_store::fixtures::temp_root("chat-retention");
    let store = TimelineStore::open(&root, "synthetic", true, clock).unwrap();
    let imported = store.chat_import(FIXTURE).unwrap();
    assert!(imported.imported);
    assert_eq!(imported.messages, 5);
    assert!(!store.chat_import(FIXTURE).unwrap().imported);
    let reference = format!(
        "agent:candid:{}#{}",
        chat.id.as_str(),
        chat.messages[1].id.as_str()
    );
    assert_eq!(
        store.chat_evidence(&reference).unwrap().text,
        chat.messages[1].text
    );
    virtual_time.fetch_add(1, Ordering::SeqCst);
    let (_, rows) = store.chat_read(&chat.id, 0, 10).unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].text, chat.messages[0].text);
    assert_eq!(rows[1].references, ["synthetic-meeting"]);
    assert!(rows[1].summary_only);
    let sentence = "【合成】会议确定了样例交付日期。";
    assert_eq!(rows[1].text, sentence);
    assert_eq!(store.chat_evidence(&reference).unwrap().text, sentence);
    assert_eq!(rows[4].text, chat.messages[4].text);
    assert_eq!(store.chat_compact(64).unwrap(), 1);
    assert_eq!(store.chat_compact(64).unwrap(), 0);
    // Simulate the already compacted rows written by the old character cutoff.
    use candid_store::testing::rusqlite::types::Value::Text;
    for suffix in [
        "[[s…",
        "[[…",
        "[…",
        "[[synthetic-meeting]…",
        "[[synthetic-meeting]]",
    ] {
        store.raw_db().execute(
            "UPDATE ai_chat_messages SET summary_json=json_set(summary_json,'$.text',?1) WHERE id=?2",
            &[Text(format!("{sentence}{suffix}")), Text(chat.messages[1].id.as_str().into())],
        ).unwrap();
        let (_, messages) = store.chat_read(&chat.id, 0, 10).unwrap();
        assert_eq!(messages[1].text, sentence);
        assert_eq!(messages[1].references, ["synthetic-meeting"]);
        let evidence = store.chat_evidence(&reference).unwrap();
        assert_eq!(evidence.text, sentence);
        assert_eq!(evidence.references, ["synthetic-meeting"]);
    }
    assert!(store.chat_update(&chat.id, 1, &[], &[]).is_err());
    let renamed = store.chat_rename(&chat.id, 2, "SYNTHETIC renamed").unwrap();
    assert_eq!(store.chat_list("renamed", 0, 10).unwrap().len(), 1);
    store.chat_delete(&chat.id, renamed).unwrap();
    assert!(!store.chat_import(FIXTURE).unwrap().imported);
    assert!(store.chat_evidence(&reference).is_err());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn managed_pi_compaction_keeps_current_requests_and_citations() {
    use candid_store::ai_conversations::{compact_managed_pi, RETENTION_MS};
    let en="Current local time: SYNTHETIC\n<candid_conversation>\nSYNTHETIC old reply\n</candid_conversation>\n\nThe user's current request:\nSYNTHETIC English request";
    let cn="当前本地时间：合成\n<candid_conversation>\n合成过期回复\n</candid_conversation>\n\n用户当前请求：\n【合成】当前中文请求";
    let lines = [
        json!({"type":"message","message":{"role":"user","content":en}}),
        json!({"type":"message","message":{"role":"user","content":[{"type":"text","text":cn}]}}),
        json!({"type":"message","message":{"role":"toolResult","timestamp":0,"content":"SYNTHETIC tool content full original [[synthetic-ref]]","details":{"data":"SYNTHETIC raw tool detail"}}}),
    ];
    let original = lines
        .iter()
        .map(|line| format!("{line}\n"))
        .collect::<String>();
    let compacted = compact_managed_pi(original.as_bytes(), RETENTION_MS)
        .unwrap()
        .unwrap();
    let parsed: Vec<Value> = String::from_utf8(compacted.clone())
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(parsed[0]["message"]["content"], "SYNTHETIC English request");
    assert_eq!(
        parsed[1]["message"]["content"][0]["text"],
        "【合成】当前中文请求"
    );
    assert_eq!(
        parsed[2]["message"]["candid_references"],
        json!(["synthetic-ref"])
    );
    assert!(parsed[2]["message"]["details"].is_null());
    assert!(compact_managed_pi(&compacted, RETENTION_MS)
        .unwrap()
        .is_none());
}

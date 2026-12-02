//! The library as the user sees it (docs/specs/query.md#library): cards already in words. Synthetic data only.
mod common;
use common::Fx;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};

fn wav(path: &Path, seconds: u32) {
    let rate = 8000u32;
    let samples = rate * seconds;
    let mut b = vec![];
    b.extend(b"RIFF");
    b.extend((36 + samples * 2).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(rate.to_le_bytes());
    b.extend((rate * 2).to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend((samples * 2).to_le_bytes());
    b.resize(44 + samples as usize * 2, 0);
    fs::write(path, b).unwrap();
}

fn import(fx: &Fx, id: &str, at: &str) {
    let p = fx.root.join(format!("SYNTHETIC-{id}.wav"));
    wav(&p, 4);
    fx.store.media_command(&json!({"action":"import","id":id,"filename":"SYNTHETIC.wav","kind":"audio","source":"mac_microphone","path":p,"occurred_at":at})).unwrap();
}

fn card(fx: &Fx, id: &str) -> Value {
    let all = fx.store.media_command(&json!({"action":"library"})).unwrap();
    all["items"].as_array().unwrap().iter().find(|c| c["id"] == id).cloned().unwrap_or_else(|| panic!("no card {id}: {all}"))
}

const MEETING: &str = "20000000-0000-4000-8000-000000000001";
const PLAIN: &str = "20000000-0000-4000-8000-000000000002";

#[test]
fn recording_card_leads_with_what_the_meeting_settled() {
    let fx = Fx::make("media-library");
    import(&fx, MEETING, "2026-11-12T05:08:00Z");
    let line = |a: f64, who: &str, text: &str| json!({"start_seconds":a,"end_seconds":a+0.5,"text":text,"speaker":who});
    candid_store::testing::transcribe_recording(&fx.store, MEETING, &[
        line(0.0, "说话人 1", "SYNTHETIC 专业版定 68 元"),
        line(1.0, "说话人 2", "SYNTHETIC 好，我周五前出对比表"),
        line(2.0, "说话人 1", "SYNTHETIC 我下午改文案"),
        line(3.0, "说话人 2", "SYNTHETIC 年付折扣还要再想想"),
    ]).unwrap();
    fx.store.media_command(&json!({"action":"speaker","id":MEETING,"speaker":"说话人 1","name":"我"})).unwrap();
    fx.store.media_command(&json!({"action":"speaker","id":MEETING,"speaker":"说话人 2","name":"周夏"})).unwrap();
    fx.store.curated_sync().unwrap();

    // Before extraction: name from the time, transcript done, no facts line.
    let before = card(&fx, MEETING);
    assert_eq!(before["kind"], "recording");
    assert!(before["title"].as_str().unwrap().starts_with("录音 · "), "{before}");
    assert_eq!(before["transcript"]["state"], "done");
    assert_eq!(before["transcript"]["text"], "已转写");
    assert!(before["facts_line"].is_null());
    assert_eq!(before["people"], "我、周夏");
    assert_eq!(before["speakers"].as_array().unwrap().len(), 2);

    let conversation = fx.texts("SELECT conversation_id FROM conversations WHERE kind='meeting'").remove(0);
    let messages = fx.texts(&format!("SELECT message_id FROM messages WHERE conversation_id='{conversation}' ORDER BY sent_ms"));
    let refs: BTreeMap<i64, String> = messages.iter().enumerate().map(|(i, m)| (i as i64 + 1, m.clone())).collect();
    let applied = fx.store.items_apply_for_test(&conversation, &refs, &json!({"ops":[
        {"op":"decision","text":"专业版 68 元/月","basis":[1]},
        {"op":"decision","text":"专业版68元／月","basis":[1]},
        {"op":"create","kind":"commitment","owner":"other","title":"周夏周五前更新对比表","basis":[2]},
        {"op":"create","kind":"reminder","owner":"self","title":"今天下午改定价页文案","basis":[3]},
        {"op":"open","text":"年付折扣是否适用团队版","basis":[4]},
    ]}), "SYNTHETIC").unwrap();
    assert_eq!(applied["dropped"][0]["reason"], "duplicate_point", "{applied}");

    let c = card(&fx, MEETING);
    assert_eq!(c["facts_line"], "定了 1 件 · 1 件交给你 · 1 件交给别人", "{c}");
    assert_eq!(c["gist"], "专业版 68 元/月");
    assert_eq!(c["facts"]["decided"][0]["at_seconds"], 0.0);
    assert_eq!(c["facts"]["open"][0]["text"], "年付折扣是否适用团队版");
    assert_eq!(c["facts"]["open"][0]["at_seconds"], 3.0);
    let todos = c["facts"]["todos"].as_array().unwrap();
    assert_eq!(todos.len(), 2);
    let yours = todos.iter().find(|t| t["yours"] == true).unwrap();
    assert_eq!(yours["at_seconds"], 2.0);

    // The detail carries the same card; a title you give wins.
    fx.store.media_command(&json!({"action":"edit","id":MEETING,"title":"定价方案讨论","notes":""})).unwrap();
    let item = fx.store.media_command(&json!({"action":"item","id":MEETING})).unwrap();
    assert_eq!(item["card"]["title"], "定价方案讨论");
    assert_eq!(item["card"]["facts_line"], c["facts_line"]);

    // Search finds it by what was decided.
    let found = fx.store.media_command(&json!({"action":"library","q":"68 元"})).unwrap();
    assert_eq!(found["items"].as_array().unwrap().len(), 1);

    assert!(fx.store.media_command(&json!({"action":"delete","id":MEETING})).is_ok());
    assert_eq!(fx.scalar("SELECT COUNT(*) FROM store_meta WHERE key GLOB 'items.meeting/1:*'"), 0, "deleting the recording deletes its points");
}

#[test]
fn recording_without_a_speech_model_says_how_to_get_one() {
    let fx = Fx::make("media-library-model");
    import(&fx, PLAIN, "2026-11-12T13:15:00Z");
    let c = card(&fx, PLAIN);
    assert_eq!(c["transcript"]["state"], "needs_model", "{c}");
    assert_eq!(c["transcript"]["text"], "还没有语音模型");
    assert_eq!(c["transcript"]["action"], "get_model");
    assert!(c["facts_line"].is_null() && c["gist"].is_null() && c["people"].is_null());
    // Card text holds no file names or internal codes.
    assert!(!c.to_string().contains("SYNTHETIC.wav"), "{c}");
}

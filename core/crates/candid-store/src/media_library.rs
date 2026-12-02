//! The library as the user sees it (docs/specs/query.md#library): one card per recording or file, already in
//! words. The App shows these fields as they are; it does not read transcripts, jobs or item rows to build a card.
//!
//! * **Name**: your title, else the automatic one (`workflow.title`), else 「录音 · 13:08」 / the file's name.
//! * **Transcript state**: one of `done`, `running`, `waiting`, `queued`, `needs_model`, `failed`, `idle`,
//!   `none`, with a sentence and what the user can do (`run_now`, `get_model`, `transcribe`).
//! * **Facts** (recordings): what the meeting settled and left open (`items.meeting/1:`) and the to-dos item
//!   extraction found in it, each with the second of the recording it rests on, plus one line for the card.
use crate::db::{text, RowExt};
use crate::items::MEETING_POINTS;
use crate::{Result, TimelineStore};
use serde_json::{json, Value};

/// How many of each kind of fact a recording shows; the card line counts all of them.
const FACTS_SHOWN: usize = 8;
const GIST_CHARS: usize = 60;

impl TimelineStore {
    /// `{"items":[card…]}`, newest first, for `/local/media {"action":"library","q"?,"limit"?}`.
    pub(crate) fn media_library(&self, v: &Value) -> Result<Value> {
        let q = crate::media::search_key(v["q"].as_str().unwrap_or(""));
        let ids = self.db.query("SELECT id FROM media_objects WHERE id NOT IN (SELECT id FROM media_parts) UNION SELECT DISTINCT recording_id FROM media_parts", &[], |r| r.text(0))?;
        let mut cards = vec![];
        for id in ids {
            let Ok(item) = self.media_item(&id) else { continue };
            let card = self.media_card(&id, &item)?;
            if q.is_empty() || crate::media::search_key(&format!("{item}{card}")).contains(&q) {
                cards.push(card);
            }
        }
        cards.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));
        cards.truncate(v["limit"].as_u64().unwrap_or(200).min(1000) as usize);
        Ok(json!({"items": cards}))
    }

    /// The card of one library entry, from its `media_item`.
    pub(crate) fn media_card(&self, id: &str, item: &Value) -> Result<Value> {
        let audio = item["kind"] == "audio";
        let at = item["occurred_at"].as_str().or(item["imported_at"].as_str()).unwrap_or("").to_string();
        let clock = self.clock.parse(&at, false).ok().map(|ms| self.clock.iso(ms)[11..16].to_string()).unwrap_or_default();
        let filename = item["filename"].as_str().unwrap_or("");
        let shown_title = item["title"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(String::from);
        let title = shown_title.unwrap_or_else(|| {
            if audio {
                format!("录音 · {clock}")
            } else if item["source"] == "mac_region" {
                format!("截图 · {clock}")
            } else {
                filename.rsplit_once('.').map(|(stem, _)| stem).filter(|s| !s.is_empty()).unwrap_or(filename).to_string()
            }
        });
        let mut card = json!({
            "id": id, "kind": if audio { "recording" } else { "image" }, "title": title, "at": at,
            "duration_seconds": item["duration_seconds"],
            "meta": if audio { Value::Null } else if item["source"] == "mac_region" { json!("截图") } else { json!("图片") },
        });
        let readable = self.media_text_allowed(id, item["source"].as_str().unwrap_or(""))?;
        if audio {
            card["transcript"] = self.transcript_state(item)?;
            let (speakers, people) = speakers(item);
            card["speakers"] = speakers;
            card["people"] = people;
            let facts = if readable { self.recording_facts(id)? } else { json!({"decided":[],"todos":[],"open":[]}) };
            card["facts_line"] = facts_line(&facts);
            card["gist"] = gist(item, &facts);
            card["facts"] = facts;
        } else {
            let read = item["ai_drafts"]["screenshot"]["text"].as_str().filter(|s| !s.trim().is_empty());
            card["transcript"] = if read.is_some() { json!({"state":"done","text":"已读出文字"}) } else { json!({"state":"none"}) };
            card["gist"] = read.map(first_line).map(Value::from).unwrap_or(Value::Null);
        }
        Ok(card)
    }

    /// Where the recording's transcription stands, in a sentence, and the one thing the user can do about it.
    fn transcript_state(&self, item: &Value) -> Result<Value> {
        let p = &item["processing"];
        let reason = p["reason"].as_str().unwrap_or("");
        let ready = item["processing_status"] == "ready";
        if ready && p["state"] != "running" && p["state"] != "queued" {
            let empty = item["segments"].as_array().is_none_or(|s| s.is_empty());
            return Ok(json!({"state":"done","text": if empty { "没听到说话" } else { "已转写" }}));
        }
        if p["state"] == "running" {
            let (done, total) = (p["completed_seconds"].as_f64(), p["total_seconds"].as_f64());
            let progress = match (done, total) { (Some(d), Some(t)) if t > 0. => Some((d / t).clamp(0., 1.)), _ => None };
            let elapsed = p["elapsed_seconds"].as_f64().unwrap_or(0.);
            let remaining = progress.filter(|f| *f >= 0.05 && elapsed > 0.).map(|f| (elapsed * (1. - f) / f).round());
            return Ok(json!({"state":"running","text":"转写中","progress":progress,"remaining_seconds":remaining}));
        }
        // Without a downloaded speech model nothing else helps: the way out is getting one.
        let needs_model = reason == "waiting_speech_model"
            || matches!(self.recording_engine(), Err(crate::TimelineError::InvalidInput(ref r)) if r == "waiting_speech_model");
        if needs_model {
            return Ok(json!({"state":"needs_model","text":"还没有语音模型","action":"get_model"}));
        }
        if p["state"] == "queued" {
            return Ok(match reason {
                "waiting_power" => json!({"state":"waiting","text":"插电后转写","action":"run_now"}),
                "waiting_thermal" => json!({"state":"waiting","text":"等 Mac 凉下来再转写","action":"run_now"}),
                "waiting_manual" => json!({"state":"waiting","text":"后台处理设成了手动","action":"run_now"}),
                "waiting_budget" | "waiting_feature_budget" => json!({"state":"waiting","text":"今天的模型用量到上限了，明天再转"}),
                "waiting_model" | "waiting_model_offline" | "offline" | "timeout" => json!({"state":"waiting","text":"语音模型暂时没有响应，稍后自动再试"}),
                _ => json!({"state":"queued","text":"排队转写"}),
            });
        }
        if p["state"] == "failed" || item["processing_status"] == "failed" {
            let why = match reason {
                "speech_start_failed" => "语音模型没能启动",
                "speech_rejected" => "语音模型处理不了这段录音",
                "missing_source" => "录音文件找不到了",
                _ => "上次没转成",
            };
            return Ok(json!({"state":"failed","text":why,"action":"transcribe"}));
        }
        Ok(json!({"state":"idle","text":"还没转写","action":"transcribe"}))
    }

    /// Decisions, open questions and to-dos of one recording, each with the second it rests on.
    pub(crate) fn recording_facts(&self, id: &str) -> Result<Value> {
        let Some(conversation) = self.recording_conversation(id)? else {
            return Ok(json!({"decided":[],"todos":[],"open":[]}));
        };
        // The second of the recording a message is: its speech segment's start.
        let second = |message: &str| -> Result<Option<f64>> {
            self.db.first(
                "SELECT json_extract(e.payload_json,'$.start_seconds') FROM message_sources s JOIN events e USING(event_id) WHERE s.message_id=? AND e.kind='speech.segment' LIMIT 1",
                &[text(message)],
                |r| (!r.is_null(0)).then(|| r.double(0)),
            ).map(Option::flatten)
        };
        let (mut decided, mut open) = (vec![], vec![]);
        for point in self.automation_get(&format!("{MEETING_POINTS}{conversation}"))?.as_array().into_iter().flatten() {
            let mut at = None;
            for m in point["messages"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if let Some(s) = second(m)? { at = Some(at.map_or(s, |a: f64| a.min(s))); }
            }
            // A point whose lines are gone (transcribed again, deleted) is gone too.
            let Some(at) = at else { continue };
            let fact = json!({"text": point["text"], "at_seconds": at});
            if point["kind"] == "decision" { decided.push(fact) } else { open.push(fact) }
        }
        let rows = self.db.query(
            "SELECT i.item_id,i.title,i.owner,i.state,(SELECT MIN(json_extract(e.payload_json,'$.start_seconds')) FROM item_changes c JOIN item_sources s USING(change_id) JOIN message_sources ms ON ms.message_id=s.message_id JOIN events e ON e.event_id=ms.event_id WHERE c.item_id=i.item_id AND e.kind='speech.segment') \
             FROM items i WHERE i.conversation_id=? AND i.review<>'rejected' AND i.state IN ('open','done') ORDER BY i.created_ms",
            &[text(&conversation)],
            |r| (r.text(0), r.text(1), r.text(2), r.text(3), (!r.is_null(4)).then(|| r.double(4))),
        )?;
        let todos: Vec<Value> = rows.into_iter().map(|(item_id, title, owner, state, at)| {
            json!({"item_id": item_id, "text": title, "yours": owner == "self", "done": state == "done", "at_seconds": at})
        }).collect();
        let order = |v: &mut Vec<Value>| v.sort_by(|a, b| a["at_seconds"].as_f64().partial_cmp(&b["at_seconds"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
        order(&mut decided);
        order(&mut open);
        let counts = json!({"decided": decided.len(), "todos": todos.len(), "yours": todos.iter().filter(|t| t["yours"] == true).count(), "open": open.len()});
        decided.truncate(FACTS_SHOWN);
        open.truncate(FACTS_SHOWN);
        let mut todos = todos;
        todos.truncate(FACTS_SHOWN);
        Ok(json!({"decided": decided, "todos": todos, "open": open, "counts": counts}))
    }

    /// The meeting conversation the recording's transcript became (`rec:<recording event>`), if any.
    pub(crate) fn recording_conversation(&self, id: &str) -> Result<Option<String>> {
        self.db.first(
            "SELECT c.conversation_id FROM events e JOIN conversations c ON c.conversation_id='rec:'||e.event_id WHERE e.source_key=? AND e.kind='audio.recording' LIMIT 1",
            &[text(format!("media:{id}"))],
            |r| r.text(0),
        )
    }
}

/// Speakers by how long they talked, and one line naming them.
fn speakers(item: &Value) -> (Value, Value) {
    let mut list: Vec<(String, bool, f64)> = item["speakers"].as_array().into_iter().flatten().filter(|s| s["dismissed"] != true).map(|s| {
        let named = s["name"].as_str().filter(|n| !n.trim().is_empty());
        // Earlier multi-file recordings carry 「录音段N · 」 in front of the model's label; it means nothing to the user.
        let label = s["label"].as_str().or(s["key"].as_str()).unwrap_or("说话人");
        let label = label.rsplit_once(" · ").map(|(_, l)| l).unwrap_or(label);
        (named.unwrap_or(label).to_string(), named.is_some(), s["seconds"].as_f64().unwrap_or(0.))
    }).collect();
    list.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    let total: f64 = list.iter().map(|s| s.2).sum();
    let speakers: Vec<Value> = list.iter().map(|(name, named, secs)| json!({"name": name, "named": named, "share": if total > 0. { (secs / total * 100.).round() / 100. } else { 0. }})).collect();
    let people = match list.len() {
        0 => Value::Null,
        1 if list[0].0 == "我" => json!("只有你"),
        1 => json!(if list[0].1 { list[0].0.clone() } else { "一个人".into() }),
        n if n <= 4 && list.iter().all(|s| s.1) => json!(list.iter().map(|s| s.0.as_str()).collect::<Vec<_>>().join("、")),
        n => json!(format!("{n} 个人")),
    };
    (json!(speakers), people)
}

/// 「定了 2 件 · 1 件交给你」: what the card says before the gist; null when nothing was found.
fn facts_line(facts: &Value) -> Value {
    let n = |k: &str| facts["counts"][k].as_u64().unwrap_or(0);
    let mut parts = vec![];
    if n("decided") > 0 { parts.push(format!("定了 {} 件", n("decided"))); }
    if n("yours") > 0 { parts.push(format!("{} 件交给你", n("yours"))); }
    if n("todos") > n("yours") { parts.push(format!("{} 件交给别人", n("todos") - n("yours"))); }
    if parts.is_empty() && n("open") > 0 { parts.push(format!("{} 件还没定", n("open"))); }
    if parts.is_empty() { Value::Null } else { json!(parts.join(" · ")) }
}

/// One sentence for the card: the summary if one was written, else the first decision or to-do.
fn gist(item: &Value, facts: &Value) -> Value {
    if let Some(summary) = item["ai_drafts"]["summary"]["text"].as_str().filter(|s| !s.trim().is_empty()) {
        return json!(first_line(summary));
    }
    ["decided", "todos", "open"].iter().find_map(|k| facts[*k][0]["text"].as_str()).map(|s| json!(s)).unwrap_or(Value::Null)
}

fn first_line(s: &str) -> String {
    let line = s.lines().map(|l| l.trim().trim_start_matches(['#', '-', '*', ' '])).find(|l| !l.is_empty()).unwrap_or("");
    let mut out: String = line.chars().take(GIST_CHARS).collect();
    if line.chars().count() > GIST_CHARS { out.push('…'); }
    out
}

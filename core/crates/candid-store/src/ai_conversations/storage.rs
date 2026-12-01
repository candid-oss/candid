use super::*;
use crate::{
    db::{int, opt_int, text, RowExt},
    TimelineStore,
};
use std::collections::BTreeSet;

pub const RETENTION_MS: i64 = 30 * 86_400_000;

pub(crate) const DDL: &str = "
CREATE TABLE IF NOT EXISTS ai_chat_sessions(
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    deleted INTEGER NOT NULL DEFAULT 0 CHECK(deleted IN (0,1))
) STRICT;
CREATE INDEX IF NOT EXISTS ai_chat_sessions_recent ON ai_chat_sessions(updated_ms DESC,id) WHERE deleted=0;
CREATE TABLE IF NOT EXISTS ai_chat_messages(
    conversation_id TEXT NOT NULL REFERENCES ai_chat_sessions(id),
    id TEXT NOT NULL,
    position INTEGER NOT NULL,
    expires_ms INTEGER,
    body_json TEXT,
    summary_json TEXT NOT NULL,
    PRIMARY KEY(conversation_id,id),
    UNIQUE(conversation_id,position)
) STRICT;
CREATE INDEX IF NOT EXISTS ai_chat_expiry ON ai_chat_messages(expires_ms) WHERE expires_ms IS NOT NULL AND body_json IS NOT NULL;
CREATE TABLE IF NOT EXISTS agent_chat_summaries (
    source_id TEXT NOT NULL REFERENCES sources(source_id) ON DELETE CASCADE,
    session_key TEXT NOT NULL,
    entry_id TEXT NOT NULL,
    project TEXT,
    file_path TEXT NOT NULL,
    at_ms INTEGER NOT NULL,
    summary_json TEXT NOT NULL,
    PRIMARY KEY(source_id,session_key,entry_id)
) STRICT;
";

#[derive(Debug, Deserialize, Serialize)]
pub struct ConversationHeader {
    pub id: ChatId,
    pub title: String,
    pub created: ChatTime,
    pub updated: ChatTime,
    pub revision: u64,
    pub message_count: usize,
    pub preview: String,
    pub reference_count: usize,
}

#[derive(Debug, Serialize)]
pub struct ChatImport {
    pub id: ChatId,
    pub messages: usize,
    pub imported: bool,
}

fn timestamp(ms: i64) -> Result<ChatTime> {
    DateTime::from_timestamp_millis(ms)
        .map(ChatTime)
        .ok_or_else(|| TimelineError::InvalidStore("AI 对话时间超出范围".into()))
}

impl ChatId {
    pub fn parse(value: &str) -> Result<Self> {
        Self::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(value))
            .map_err(|_| TimelineError::InvalidInput("AI 对话 UUID 无效".into()))
    }
}

/// Keep prose compact and discard fenced code, arguments and raw tool results. This fallback can be
/// produced while offline or on battery and takes no model call.
pub fn summarize(text: &str) -> String {
    summarize_text(text, false)
}

fn summarize_text(text: &str, separate_citations: bool) -> String {
    let mut fenced = false;
    let mut prose = Vec::new();
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced {
            prose.push(line);
        }
    }
    let flat = crate::agents::redact(&prose.join(" "));
    let keep = flat.chars().count().div_ceil(2).min(240);
    let separated = separate_citations.then(|| without_citations(&flat, |_| true));
    let prose = separated.as_deref().map(str::trim).unwrap_or(&flat);
    let mut result: String = prose.chars().take(keep).collect();
    if prose.chars().count() > keep {
        result.push('…');
    }
    result
}

fn collect_refs(message: &ChatMessage) -> BTreeSet<&str> {
    let mut refs: BTreeSet<_> = message.references.iter().map(String::as_str).collect();
    for call in message.calls.iter().flatten() {
        refs.extend(call.records.iter().map(|record| record.event_id.as_str()));
    }
    refs.extend(markdown_references(&message.text));
    refs
}

fn citation_id(text: &str) -> Option<&str> {
    let id = text.trim();
    (!id.is_empty() && !id.contains(char::is_whitespace)).then_some(id)
}

fn markdown_references(text: &str) -> impl Iterator<Item = &str> {
    text.split("[[")
        .skip(1)
        .filter_map(|suffix| citation_id(suffix.split_once("]]")?.0))
}

fn without_citations(text: &str, separate: impl Fn(&str) -> bool) -> String {
    let mut parts = text.split("[[");
    let mut prose = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        if let Some((_, rest)) = part
            .split_once("]]")
            .filter(|(id, _)| citation_id(id).is_some_and(&separate))
        {
            prose.push_str(rest);
        } else {
            prose.push_str("[[");
            prose.push_str(part);
        }
    }
    prose
}

fn decode_effective_message(body: String) -> Result<ChatMessage> {
    let mut message: ChatMessage = serde_json::from_str(&body)?;
    if !message.summary_only {
        return Ok(message);
    }
    // Older summaries could stop anywhere in a citation, including after its first bracket.
    // Use the stored references to recognize the fragment without inventing a new target.
    let prose = without_citations(&message.text, |id| {
        message.references.iter().any(|reference| reference == id)
    });
    let trimmed = prose.trim_end();
    let before = trimmed.strip_suffix('…').and_then(|clipped| {
        if let Some((before, fragment)) = clipped.rsplit_once("[[") {
            let fragment = fragment.strip_suffix(']').unwrap_or(fragment).trim_start();
            if message.references.iter().any(|id| id.starts_with(fragment)) {
                return Some(before);
            }
        }
        if !message.references.is_empty() && !clipped.ends_with("[[") {
            return clipped.strip_suffix('[');
        }
        None
    });
    message.text = before.unwrap_or(trimmed).trim_end().to_owned();
    Ok(message)
}

fn pi_current_request(text: &str) -> Option<&str> {
    if !(text.starts_with("当前本地时间：") || text.starts_with("Current local time: ")) {
        return None;
    }
    let (_, history) = text.split_once("\n<candid_conversation>\n")?;
    let (_, request) = history.split_once("\n</candid_conversation>\n\n")?;
    request
        .strip_prefix("用户当前请求：\n")
        .or_else(|| request.strip_prefix("The user's current request:\n"))
}

fn retained(message: &ChatMessage) -> Result<String> {
    let mut kept: ChatMessage = serde_json::from_value(serde_json::to_value(message)?)?;
    kept.summary_only = true;
    kept.references = collect_refs(message)
        .into_iter()
        .map(str::to_owned)
        .collect();
    kept.text = if message.role == ChatRole::Note {
        String::new()
    } else {
        summarize_text(&message.text, true)
    };
    for call in kept.calls.iter_mut().flatten() {
        call.arguments.clear();
        call.outcome = None;
    }
    for action in &mut kept.actions {
        action.detail = None;
    }
    Ok(serde_json::to_string(&kept)?)
}

const EFFECTIVE: &str =
    "CASE WHEN m.body_json IS NULL OR m.expires_ms <= ?1 THEN m.summary_json ELSE m.body_json END";

impl TimelineStore {
    fn chat_header(
        &self,
        id: ChatId,
        title: String,
        created: i64,
        updated: i64,
        revision: i64,
    ) -> Result<ConversationHeader> {
        let sql = format!("SELECT {EFFECTIVE} FROM ai_chat_messages m WHERE m.conversation_id=?2 ORDER BY position");
        let stored = self
            .db
            .query(&sql, &[int(self.clock.now_ms()), text(id.as_str())], |r| {
                r.text(0)
            })?;
        let mut messages = Vec::<ChatMessage>::with_capacity(stored.len());
        for body in stored {
            messages.push(decode_effective_message(body)?);
        }
        let preview = messages
            .iter()
            .rev()
            .find(|m| m.role == ChatRole::Assistant && !m.text.is_empty())
            .or_else(|| messages.last())
            .map(|m| m.text.chars().take(240).collect())
            .unwrap_or_default();
        let reference_count = messages
            .iter()
            .flat_map(collect_refs)
            .collect::<BTreeSet<_>>()
            .len();
        Ok(ConversationHeader {
            id,
            title,
            created: timestamp(created)?,
            updated: timestamp(updated)?,
            revision: revision as u64,
            message_count: messages.len(),
            preview,
            reference_count,
        })
    }

    pub fn chat_list(
        &self,
        query: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<ConversationHeader>> {
        let sql = format!(
            "SELECT c.id,c.title,c.created_ms,c.updated_ms,c.revision FROM ai_chat_sessions c
            WHERE c.deleted=0 AND (?2='' OR instr(lower(c.title),lower(?2)) > 0 OR EXISTS(
               SELECT 1 FROM ai_chat_messages m WHERE m.conversation_id=c.id AND
               instr(lower(json_extract({EFFECTIVE},'$.text')),lower(?2))>0))
            ORDER BY c.updated_ms DESC,c.id LIMIT ?3 OFFSET ?4"
        );
        let rows = self.db.query(
            &sql,
            &[
                int(self.clock.now_ms()),
                text(query.trim()),
                int(limit as i64),
                int(offset as i64),
            ],
            |r| (r.text(0), r.text(1), r.int(2), r.int(3), r.int(4)),
        )?;
        rows.into_iter()
            .map(|(id, title, created, updated, revision)| {
                self.chat_header(ChatId::parse(&id)?, title, created, updated, revision)
            })
            .collect()
    }

    pub fn chat_read(
        &self,
        id: &ChatId,
        offset: usize,
        limit: usize,
    ) -> Result<(ConversationHeader, Vec<ChatMessage>)> {
        let (title, created, updated, revision) = self.db.first(
            "SELECT title,created_ms,updated_ms,revision FROM ai_chat_sessions WHERE id=? AND deleted=0",
            &[text(id.as_str())], |r| (r.text(0),r.int(1),r.int(2),r.int(3))
        )?.ok_or_else(|| TimelineError::NotFound("AI 对话".into()))?;
        let sql = format!("SELECT {EFFECTIVE} FROM ai_chat_messages m WHERE m.conversation_id=?2 ORDER BY position LIMIT ?3 OFFSET ?4");
        let messages = self
            .db
            .query(
                &sql,
                &[
                    int(self.clock.now_ms()),
                    text(id.as_str()),
                    int(limit as i64),
                    int(offset as i64),
                ],
                |r| r.text(0),
            )?
            .into_iter()
            .map(decode_effective_message)
            .collect::<Result<_>>()?;
        Ok((
            self.chat_header(id.clone(), title, created, updated, revision)?,
            messages,
        ))
    }

    fn chat_write_message(&self, id: &ChatId, message: &ChatMessage) -> Result<()> {
        let position = self.db.scalar(
            "SELECT coalesce(max(position)+1,0) FROM ai_chat_messages WHERE conversation_id=?",
            &[text(id.as_str())],
        )?;
        let expires =
            (message.role != ChatRole::User).then(|| message.at.timestamp_millis() + RETENTION_MS);
        let active = expires.is_none_or(|ms| ms > self.clock.now_ms()) && !message.summary_only;
        let full = active.then(|| serde_json::to_string(message)).transpose()?;
        let summary = if message.role == ChatRole::User {
            "{}".to_owned()
        } else if message.summary_only {
            serde_json::to_string(message)?
        } else {
            retained(message)?
        };
        self.db.execute("INSERT INTO ai_chat_messages VALUES(?,?,?,?,?,?)
              ON CONFLICT(conversation_id,id) DO UPDATE SET expires_ms=excluded.expires_ms,body_json=excluded.body_json,summary_json=excluded.summary_json
              WHERE ai_chat_messages.body_json IS NOT NULL AND (ai_chat_messages.expires_ms IS NULL OR ai_chat_messages.expires_ms > ?7)",
            &[text(id.as_str()), text(message.id.as_str()), int(position), opt_int(expires), crate::db::opt_text(full), text(summary), int(self.clock.now_ms())])?;
        Ok(())
    }

    pub fn chat_create(&self, conversation: &ChatConversation) -> Result<u64> {
        self.db.transaction(|| {
            if !self.chat_insert(conversation)? {
                return Err(TimelineError::Denied("chat_conflict".into()));
            }
            Ok(1)
        })
    }

    pub fn chat_import(&self, bytes: &[u8]) -> Result<ChatImport> {
        self.chat_import_checked(bytes, None)
    }

    pub fn chat_import_checked(
        &self,
        bytes: &[u8],
        expected: Option<&ChatId>,
    ) -> Result<ChatImport> {
        let conversation = decode_legacy_conversation(bytes)?;
        if expected.is_some_and(|id| id != &conversation.id) {
            return Err(TimelineError::InvalidInput(
                "旧 AI 对话 UUID 与文件名不一致".into(),
            ));
        }
        let imported = self.db.transaction(|| self.chat_insert(&conversation))?;
        Ok(ChatImport {
            id: conversation.id,
            messages: conversation.messages.len(),
            imported,
        })
    }

    fn chat_insert(&self, chat: &ChatConversation) -> Result<bool> {
        let exists = self.db.scalar(
            "SELECT count(*) FROM ai_chat_sessions WHERE id=?",
            &[text(chat.id.as_str())],
        )? != 0;
        if exists {
            return Ok(false);
        }
        self.db.execute(
            "INSERT INTO ai_chat_sessions(id,title,created_ms,updated_ms) VALUES(?,?,?,?)",
            &[
                text(chat.id.as_str()),
                text(&chat.title),
                int(chat.created.timestamp_millis()),
                int(chat.updated.timestamp_millis()),
            ],
        )?;
        for message in &chat.messages {
            self.chat_write_message(&chat.id, message)?;
        }
        Ok(true)
    }

    fn chat_next_revision(&self, id: &ChatId, revision: u64) -> Result<u64> {
        let stored = self
            .db
            .first(
                "SELECT revision FROM ai_chat_sessions WHERE id=? AND deleted=0",
                &[text(id.as_str())],
                |r| r.int(0),
            )?
            .ok_or_else(|| TimelineError::NotFound("AI 对话".into()))? as u64;
        if revision != stored {
            return Err(TimelineError::Denied("chat_conflict".into()));
        }
        Ok(stored + 1)
    }

    pub fn chat_update(
        &self,
        id: &ChatId,
        revision: u64,
        messages: &[ChatMessage],
        remove: &[ChatId],
    ) -> Result<u64> {
        self.db.transaction(|| {
            let revision = self.chat_next_revision(id, revision)?;
            for removed in remove {
                self.db.execute(
                    "DELETE FROM ai_chat_messages WHERE conversation_id=? AND id=?",
                    &[text(id.as_str()), text(removed.as_str())],
                )?;
            }
            for message in messages {
                self.chat_write_message(id, message)?;
            }
            self.db.execute(
                "UPDATE ai_chat_sessions SET revision=?,updated_ms=? WHERE id=?",
                &[
                    int(revision as i64),
                    int(self.clock.now_ms()),
                    text(id.as_str()),
                ],
            )?;
            Ok(revision)
        })
    }

    pub fn chat_rename(&self, id: &ChatId, revision: u64, title: &str) -> Result<u64> {
        self.db.transaction(|| {
            let revision = self.chat_next_revision(id, revision)?;
            self.db.execute(
                "UPDATE ai_chat_sessions SET revision=?,title=? WHERE id=?",
                &[int(revision as i64), text(title), text(id.as_str())],
            )?;
            Ok(revision)
        })
    }

    pub fn chat_delete(&self, id: &ChatId, revision: u64) -> Result<()> {
        self.db.transaction(|| {
            let revision = self.chat_next_revision(id, revision)?;
            self.db.execute(
                "DELETE FROM ai_chat_messages WHERE conversation_id=?",
                &[text(id.as_str())],
            )?;
            self.db.execute(
                "UPDATE ai_chat_sessions SET title='',revision=?,deleted=1 WHERE id=?",
                &[int(revision as i64), text(id.as_str())],
            )?;
            Ok(())
        })
    }

    pub fn chat_time_now(&self) -> Result<ChatTime> {
        timestamp(self.clock.now_ms())
    }

    pub fn account_chat_compaction(&self, cpu_ms: i64, wall_ms: i64) -> Result<()> {
        self.finished_work_account(
            "ai_chat.retention",
            "chat_messages",
            "retention/1",
            cpu_ms,
            wall_ms,
        )
    }

    pub fn chat_expiry(&self) -> Result<Option<i64>> {
        Ok(self.db.first("SELECT min(expires_ms) FROM ai_chat_messages WHERE body_json IS NOT NULL AND expires_ms IS NOT NULL", &[], |r| r.opt_int(0))?.flatten())
    }

    pub fn chat_compact(&self, limit: usize) -> Result<usize> {
        self.db.execute("PRAGMA secure_delete=ON", &[])?;
        self.db.transaction(|| {
            let now = self.clock.now_ms();
            let ids = self.db.query("SELECT rowid,conversation_id FROM ai_chat_messages WHERE body_json IS NOT NULL AND expires_ms<=? ORDER BY expires_ms LIMIT ?",
                &[int(now),int(limit as i64)], |r| (r.int(0),r.text(1)))?;
            for (row,_) in &ids {
                self.db.execute("UPDATE ai_chat_messages SET body_json=NULL WHERE rowid=?", &[int(*row)])?;
            }
            for id in ids.iter().map(|(_,id)| id).collect::<BTreeSet<_>>() {
                self.db.execute("UPDATE ai_chat_sessions SET revision=revision+1 WHERE id=?", &[text(id)])?;
            }
            Ok(ids.len())
        })
    }
}

pub fn compact_chat_snapshot(db: &rusqlite::Connection, now: i64) -> rusqlite::Result<()> {
    if db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? >= 15 {
        db.pragma_update(None, "secure_delete", "ON")?;
        db.execute("UPDATE ai_chat_messages SET body_json=NULL WHERE body_json IS NOT NULL AND expires_ms <= ?1", [now])?;
    }
    Ok(())
}

impl TimelineStore {
    pub fn chat_evidence(&self, reference: &str) -> Result<ChatMessage> {
        let (chat, message) = reference
            .strip_prefix("agent:candid:")
            .and_then(|s| s.split_once('#'))
            .ok_or_else(|| TimelineError::InvalidInput("AI 对话引用无效".into()))?;
        let (chat, message) = (ChatId::parse(chat)?, ChatId::parse(message)?);
        let sql = format!(
            "SELECT {EFFECTIVE} FROM ai_chat_messages m WHERE conversation_id=?2 AND id=?3"
        );
        let body = self
            .db
            .first(
                &sql,
                &[
                    int(self.clock.now_ms()),
                    text(chat.as_str()),
                    text(message.as_str()),
                ],
                |r| r.text(0),
            )?
            .ok_or_else(|| TimelineError::NotFound("AI 对话消息".into()))?;
        decode_effective_message(body)
    }
}

/// Prepare a loose legacy history file for backup without overwriting the live file.
pub fn compact_legacy_chat(bytes: &[u8], now: i64) -> Result<Vec<u8>> {
    let mut chat = decode_legacy_conversation(bytes)?;
    for message in &mut chat.messages {
        if !message.summary_only
            && message.role != ChatRole::User
            && message.at.timestamp_millis() <= now.saturating_sub(RETENTION_MS)
        {
            *message = serde_json::from_str(&retained(message)?)?;
        }
    }
    Ok(serde_json::to_vec(&chat)?)
}

/// The App's generated Pi logs are under its own support directory. External Pi roots never use
/// this routine. Preserve the session structure and user requests while dropping aged tool bodies.
pub fn compact_managed_pi(bytes: &[u8], now: i64) -> Result<Option<Vec<u8>>> {
    use std::io::Write;
    let mut changed = false;
    let mut compacted = Vec::new();
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if line.iter().all(u8::is_ascii_whitespace) {
            compacted.extend_from_slice(line);
            continue;
        }
        let mut row: serde_json::Value = serde_json::from_slice(line)
            .map_err(|_| TimelineError::InvalidInput("Pi 旧会话格式无效".into()))?;
        let timestamp = row["timestamp"]
            .as_str()
            .and_then(parse_internet_date_time)
            .or_else(|| row["message"]["timestamp"].as_i64());
        let mut changed_row = false;
        if row["type"] == "message" && row["message"].is_object() {
            let message = &mut row["message"];
            let role = message["role"].as_str().unwrap_or("").to_owned();
            if role == "user" {
                let content = &mut message["content"];
                if let Some(request) = content.as_str().and_then(pi_current_request) {
                    *content = serde_json::json!(request);
                    changed_row = true;
                } else if let Some(blocks) = content.as_array_mut() {
                    for block in blocks {
                        if let Some(request) = block["text"].as_str().and_then(pi_current_request) {
                            block["text"] = serde_json::json!(request);
                            changed_row = true;
                        }
                    }
                }
            } else if matches!(role.as_str(), "assistant" | "toolResult")
                && message["candid_summary_only"] != true
                && timestamp.is_none_or(|at| at <= now.saturating_sub(RETENTION_MS))
            {
                let prose = if let Some(text) = message["content"].as_str() {
                    text.to_owned()
                } else {
                    message["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|b| b["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                let calls:Vec<_>=message["content"].as_array().into_iter().flatten().filter(|b|b["type"]=="toolCall")
                    .map(|b|serde_json::json!({"type":"toolCall","id":b["id"],"name":b["name"],"arguments":{}})).collect();
                let mut content = vec![serde_json::json!({"type":"text","text":summarize(&prose)})];
                content.extend(calls);
                let old = message.as_object().unwrap();
                let mut kept = serde_json::Map::new();
                for key in [
                    "role",
                    "timestamp",
                    "toolCallId",
                    "toolName",
                    "isError",
                    "usage",
                    "stopReason",
                    "model",
                    "provider",
                    "api",
                ] {
                    if let Some(value) = old.get(key) {
                        kept.insert(key.into(), value.clone());
                    }
                }
                kept.insert("content".into(), serde_json::json!(content));
                let references: BTreeSet<_> = markdown_references(&prose).collect();
                if !references.is_empty() {
                    kept.insert("candid_references".into(), serde_json::json!(references));
                }
                kept.insert("candid_summary_only".into(), serde_json::json!(true));
                *message = serde_json::Value::Object(kept);
                changed_row = true;
            }
        }
        if changed_row {
            serde_json::to_writer(&mut compacted, &row)?;
            compacted.write_all(b"\n")?;
            changed = true;
        } else {
            compacted.extend_from_slice(line);
        }
    }
    Ok(changed.then_some(compacted))
}

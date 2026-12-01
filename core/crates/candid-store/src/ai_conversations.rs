//! The on-disk format of the old macOS conversation files and the shared conversation types.
//! Decoding one conversation needs neither a database nor a file-system path.
use crate::{clock::parse_internet_date_time, Result, TimelineError};
mod storage;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashSet;
pub(crate) use storage::DDL;
pub use storage::{
    compact_chat_snapshot, compact_legacy_chat, compact_managed_pi, summarize, ChatImport,
    ConversationHeader, RETENTION_MS,
};

/// Swift writes upper-case UUIDs. A single spelling gives a stable key when an import is retried.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ChatId(String);

impl ChatId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ChatId {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(decoder)?;
        let valid = text.len() == 36
            && text.bytes().enumerate().all(|(i, byte)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            });
        if !valid {
            return Err(D::Error::custom("invalid conversation or message UUID"));
        }
        Ok(Self(text.to_ascii_lowercase()))
    }
}

/// The source timestamp at millisecond resolution, represented on the wire as RFC 3339 UTC.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChatTime(DateTime<Utc>);

impl ChatTime {
    pub fn timestamp_millis(self) -> i64 {
        self.0.timestamp_millis()
    }
}

impl Serialize for ChatTime {
    fn serialize<S: Serializer>(&self, encoder: S) -> std::result::Result<S::Ok, S::Error> {
        encoder.serialize_str(&self.0.to_rfc3339_opts(SecondsFormat::AutoSi, true))
    }
}

impl<'de> Deserialize<'de> for ChatTime {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(decoder)?;
        parse_internet_date_time(&text)
            .and_then(DateTime::from_timestamp_millis)
            .map(Self)
            .ok_or_else(|| D::Error::custom("invalid conversation timestamp"))
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ChatConversation {
    pub id: ChatId,
    pub title: String,
    pub created: ChatTime,
    pub updated: ChatTime,
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ChatMessage {
    pub id: ChatId,
    pub role: ChatRole,
    pub text: String,
    pub at: ChatTime,
    pub context: Vec<ChatContext>,
    pub steps: Vec<String>,
    pub actions: Vec<ChatAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls: Option<Vec<ChatToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<bool>,
    #[serde(
        default,
        rename = "summaryOnly",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub summary_only: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<String>,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    User,
    Assistant,
    Note,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ChatContext {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ChatAction {
    pub id: String,
    pub kind: ChatActionKind,
    pub tool: String,
    pub summary: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatActionKind {
    Write,
    Proposal,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ChatToolCall {
    pub id: String,
    pub tool: String,
    pub arguments: String,
    pub state: ChatToolState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    pub records: Vec<ChatRecordRef>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatToolState {
    Running,
    Done,
    Failed,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ChatRecordRef {
    #[serde(rename = "eventID")]
    pub event_id: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Decode the format written by the App's JSONEncoder. Diagnostic messages identify the location
/// of malformed JSON without echoing personal text into logs or migration reports.
pub fn decode_legacy_conversation(bytes: &[u8]) -> Result<ChatConversation> {
    let conversation: ChatConversation = serde_json::from_slice(bytes).map_err(|error| {
        TimelineError::InvalidInput(format!(
            "旧 AI 对话 JSON 无法读取（第 {} 行，第 {} 列）。",
            error.line(),
            error.column()
        ))
    })?;
    let mut seen = HashSet::new();
    if conversation
        .messages
        .iter()
        .any(|message| !seen.insert(&message.id))
    {
        return Err(TimelineError::InvalidInput(
            "旧 AI 对话含重复的消息 ID。".into(),
        ));
    }
    Ok(conversation)
}

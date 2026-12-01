//! Wire types for the macOS conversation client. The route will be registered when core storage is available.
use crate::http::{HttpRequest, HttpResponse, MAX_BODY};
use candid_store::ai_conversations::{ChatId, ChatMessage, ChatTime};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const PATH: &str = "/local/ai-conversations";
pub const MAX_PAGE_SIZE: u16 = 100;

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConversationRequest {
    List {
        query: Option<String>,
        cursor: Option<String>,
        limit: Option<u16>,
    },
    Read {
        id: ChatId,
        cursor: Option<String>,
        limit: Option<u16>,
    },
    Create {
        id: ChatId,
        title: String,
        created: ChatTime,
        messages: Vec<ChatMessage>,
    },
    Update {
        id: ChatId,
        expected_revision: u64,
        upsert: Vec<ChatMessage>,
        remove: Vec<ChatId>,
    },
    Rename {
        id: ChatId,
        expected_revision: u64,
        title: String,
    },
    Delete {
        id: ChatId,
        expected_revision: u64,
    },
}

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

#[derive(Debug, Deserialize, Serialize)]
pub struct ConversationList {
    pub conversations: Vec<ConversationHeader>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ConversationPage {
    pub conversation: ConversationHeader,
    pub messages: Vec<ChatMessage>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ConversationRevision {
    pub revision: u64,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct DeletedConversation {
    pub deleted: ChatId,
}

/// Validate the request at the internal socket boundary. The HTTP router rejects /local paths
/// before authentication. This check then keeps credentials from sharing the App's socket identity.
pub fn decode_request(req: &HttpRequest) -> Result<ConversationRequest, HttpResponse> {
    if req.path != PATH {
        return Err(HttpResponse::error(
            404,
            "not_found",
            "未知的 AI 对话接口。",
        ));
    }
    if req.method != "POST" {
        return Err(HttpResponse::error(405, "method", "请使用 POST。"));
    }
    if req.headers.contains_key("authorization") {
        return Err(HttpResponse::error(
            403,
            "internal_only",
            "AI 对话只供 App 使用。",
        ));
    }
    if req.body.len() > MAX_BODY {
        return Err(HttpResponse::error(413, "too_large", "请求体超过 1 MiB。"));
    }
    let request = serde_json::from_slice(&req.body)
        .map_err(|_| HttpResponse::error(400, "invalid_input", "AI 对话请求格式无效。"))?;
    match &request {
        ConversationRequest::List {
            limit: Some(limit), ..
        }
        | ConversationRequest::Read {
            limit: Some(limit), ..
        } if !(1..=MAX_PAGE_SIZE).contains(limit) => {
            return Err(HttpResponse::error(
                400,
                "invalid_input",
                "AI 对话分页上限无效。",
            ));
        }
        ConversationRequest::Create { messages, .. } => validate_changes(messages, &[])?,
        ConversationRequest::Update { upsert, remove, .. } => validate_changes(upsert, remove)?,
        _ => {}
    }
    Ok(request)
}

fn validate_changes(messages: &[ChatMessage], removed: &[ChatId]) -> Result<(), HttpResponse> {
    let mut ids = HashSet::new();
    if messages
        .iter()
        .any(|m| m.summary_only || !ids.insert(&m.id))
        || removed.iter().any(|id| !ids.insert(id))
    {
        return Err(HttpResponse::error(
            400,
            "invalid_input",
            "AI 对话包含冲突的消息修改。",
        ));
    }
    Ok(())
}

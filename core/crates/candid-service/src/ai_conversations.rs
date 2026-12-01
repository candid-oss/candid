//! The internal Unix-socket conversation route and its wire types.
use crate::http::{HttpRequest, HttpResponse, MAX_BODY};
pub use candid_store::ai_conversations::ConversationHeader;
use candid_store::ai_conversations::{ChatConversation, ChatId, ChatMessage, ChatTime};
use candid_store::{sha256_hex, TimelineError, TimelineStore};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;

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
    ImportLegacy {
        staging_id: ChatId,
        expected_id: ChatId,
    },
    CompactManagedPi {
        staging_id: ChatId,
    },
    Evidence {
        reference: String,
    },
    Delete {
        id: ChatId,
        expected_revision: u64,
    },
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

pub(crate) fn handle(
    store: &TimelineStore,
    root: &std::path::Path,
    req: &HttpRequest,
) -> HttpResponse {
    let request = match decode_request(req) {
        Ok(request) => request,
        Err(response) => return response,
    };
    match dispatch(store, root, request) {
        Ok(body) => HttpResponse { status: 200, body },
        Err(TimelineError::Denied(code)) if code == "chat_conflict" => {
            HttpResponse::error(409, &code, "对话已更改，请重新读取。")
        }
        Err(error) => crate::router::store_error(&error),
    }
}

const DEFAULT_PAGE: usize = 30;

fn page_offset(cursor: Option<String>, context: &str) -> candid_store::Result<usize> {
    let Some(cursor) = cursor else { return Ok(0) };
    let offset = cursor
        .split_once(':')
        .and_then(|(fingerprint, offset)| {
            (fingerprint == sha256_hex(context))
                .then(|| offset.parse::<usize>().ok())
                .flatten()
        })
        .filter(|offset| *offset <= i64::MAX as usize);
    offset.ok_or(TimelineError::InvalidCursor)
}

fn page_cursor(context: &str, offset: usize) -> String {
    format!("{}:{offset}", sha256_hex(context))
}

fn dispatch(
    store: &TimelineStore,
    root: &std::path::Path,
    request: ConversationRequest,
) -> candid_store::Result<Vec<u8>> {
    let body = match request {
        ConversationRequest::List {
            query,
            cursor,
            limit,
        } => {
            let query = query.unwrap_or_default();
            let offset = page_offset(cursor, &query)?;
            let limit = limit.map_or(DEFAULT_PAGE, usize::from);
            let mut rows = store.chat_list(&query, offset, limit + 1)?;
            let more = rows.len() > limit;
            rows.truncate(limit);
            serde_json::to_vec(&ConversationList {
                next_cursor: more.then(|| page_cursor(&query, offset + rows.len())),
                conversations: rows,
            })?
        }
        ConversationRequest::Read { id, cursor, limit } => {
            let limit = limit.map_or(DEFAULT_PAGE, usize::from);
            let (head, _) = store.chat_read(&id, 0, 0)?;
            let context = format!("{}:{}", id.as_str(), head.revision);
            let offset = page_offset(cursor, &context)?;
            let (_, messages) = store.chat_read(&id, offset, limit)?;
            let mut result = ConversationPage {
                conversation: head,
                messages,
                next_cursor: None,
            };
            loop {
                result.next_cursor = (offset + result.messages.len()
                    < result.conversation.message_count)
                    .then(|| page_cursor(&context, offset + result.messages.len()));
                let encoded = serde_json::to_vec(&result)?;
                if encoded.len() <= MAX_BODY {
                    if result.messages.is_empty() && result.next_cursor.is_some() {
                        return Err(TimelineError::Denied("chat_entry_too_large".into()));
                    }
                    break encoded;
                }
                if result.messages.pop().is_none() {
                    return Err(TimelineError::Denied("chat_entry_too_large".into()));
                }
            }
        }
        ConversationRequest::Create {
            id,
            title,
            created,
            messages,
        } => {
            let conversation = ChatConversation {
                id,
                title,
                created,
                updated: store.chat_time_now()?,
                messages,
            };
            serde_json::to_vec(&ConversationRevision {
                revision: store.chat_create(&conversation)?,
            })?
        }
        ConversationRequest::Update {
            id,
            expected_revision,
            upsert,
            remove,
        } => serde_json::to_vec(&ConversationRevision {
            revision: store.chat_update(&id, expected_revision, &upsert, &remove)?,
        })?,
        ConversationRequest::Rename {
            id,
            expected_revision,
            title,
        } => serde_json::to_vec(&ConversationRevision {
            revision: store.chat_rename(&id, expected_revision, &title)?,
        })?,
        ConversationRequest::Delete {
            id,
            expected_revision,
        } => {
            store.chat_delete(&id, expected_revision)?;
            serde_json::to_vec(&DeletedConversation { deleted: id })?
        }
        ConversationRequest::ImportLegacy {
            staging_id,
            expected_id,
        } => {
            let bytes = read_staged(root, &staging_id, "json")?;
            serde_json::to_vec(&store.chat_import_checked(&bytes, Some(&expected_id))?)?
        }
        ConversationRequest::CompactManagedPi { staging_id } => {
            use std::io::Write;
            let bytes = read_staged(root, &staging_id, "jsonl")?;
            let compacted =
                candid_store::ai_conversations::compact_managed_pi(&bytes, store.clock.now_ms())?;
            if let Some(bytes) = compacted.as_ref() {
                let path = root
                    .join("staging")
                    .join(format!("ai-chat-{}.compacted", staging_id.as_str()));
                let mut file = std::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(path)?;
                file.write_all(bytes)?;
                file.sync_all()?;
            }
            serde_json::to_vec(&serde_json::json!({"compacted":compacted.is_some()}))?
        }
        ConversationRequest::Evidence { reference } => {
            serde_json::to_vec(&store.chat_evidence(&reference)?)?
        }
    };
    if body.len() > MAX_BODY {
        return Err(TimelineError::Denied("chat_entry_too_large".into()));
    }
    Ok(body)
}

fn read_staged(
    root: &std::path::Path,
    id: &ChatId,
    extension: &str,
) -> candid_store::Result<Vec<u8>> {
    let path = root
        .join("staging")
        .join(format!("ai-chat-{}.{extension}", id.as_str()));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(TimelineError::InvalidInput(
            "旧 AI 对话暂存文件无效。".into(),
        ));
    }
    let mut bytes = Vec::new();
    file.take(64 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 64 * 1024 * 1024 {
        return Err(TimelineError::InvalidInput(
            "旧 AI 对话超过 64 MiB。".into(),
        ));
    }
    Ok(bytes)
}

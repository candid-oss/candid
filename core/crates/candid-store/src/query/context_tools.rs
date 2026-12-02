//! Shared request and authorization for the v2 context operations (docs/plans/respec-seams.md).
//! The service authenticates the caller. The projection must check the current object, its framework
//! ceiling, the task, and every required reference before ranking, counting, returning, or writing it.

use super::core::{
    decode_cursor, encode_cursor, encoded_len, request_fingerprint, ClientContext, PageCursor,
};
use crate::{ClientScope, Result, TimelineError, TimelineStore};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const READ_ACTIONS: &[&str] = &[
    "today",
    "day_timeline",
    "now",
    "loops",
    "work_threads",
    "work_thread",
    "person",
    "day_blocks",
    "about_me",
    "collaboration_profile",
    "context_search",
    "context_reference",
    "attention",
    "ledger",
    "coldstart",
    "status_glance",
];
pub const WRITE_ACTIONS: &[&str] = &[
    "note",
    "deny",
    "correct",
    "undo",
    "mute",
    "answer",
    "loop_state",
    "audience",
];

pub const V17_FEEDBACK_ACTIONS: &[&str] = &["note", "deny", "correct", "undo", "audience"];

pub struct ContextRequest {
    action: &'static str,
    args: Map<String, Value>,
    answer: Option<ContextAnswer>,
}

impl ContextRequest {
    pub fn from_local(body: Value) -> Result<Self> {
        let Value::Object(mut args) = body else {
            return Err(TimelineError::InvalidInput(
                "context 请求需要 JSON 对象".into(),
            ));
        };
        let action = args.remove("action");
        let name = action
            .as_ref()
            .and_then(Value::as_str)
            .ok_or_else(|| TimelineError::InvalidInput("缺少 action 或类型不对".into()))?;
        Self::from_tool(name, Value::Object(args))
    }

    pub fn from_tool(name: &str, body: Value) -> Result<Self> {
        let action = READ_ACTIONS
            .iter()
            .chain(WRITE_ACTIONS)
            .copied()
            .find(|action| *action == name)
            .ok_or_else(|| TimelineError::NotFound(name.into()))?;
        let Value::Object(args) = body else {
            return Err(TimelineError::InvalidInput("工具参数需要 JSON 对象".into()));
        };
        if args.contains_key("action") {
            return Err(TimelineError::InvalidInput("工具参数不能覆盖操作名".into()));
        }
        let answer = if action == "answer" {
            let answer: ContextAnswer = serde_json::from_value(Value::Object(args.clone()))
                .map_err(|error| TimelineError::InvalidInput(format!("答题参数无效：{error}")))?;
            if answer.version <= 0
                || answer.question.trim().is_empty()
                || answer.choice.trim().is_empty()
            {
                return Err(TimelineError::InvalidInput(
                    "答题需要问题编号、正整数版本和选项编号".into(),
                ));
            }
            Some(answer)
        } else {
            None
        };
        Ok(Self {
            action,
            args,
            answer,
        })
    }

    pub fn action(&self) -> &'static str {
        self.action
    }

    pub fn args(&self) -> &Map<String, Value> {
        &self.args
    }

    pub fn answer(&self) -> Option<&ContextAnswer> {
        self.answer.as_ref()
    }

    pub fn writes(&self) -> bool {
        WRITE_ACTIONS.contains(&self.action)
    }
}

#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ContextAnswer {
    pub question: String,
    pub version: i64,
    pub choice: String,
}

impl ContextAnswer {
    /// Call while committing, with the current, still-valid question and its authoritative options.
    pub fn validate_choice<'a>(
        &self,
        current_question: &str,
        current_version: i64,
        choices: impl IntoIterator<Item = &'a str>,
    ) -> Result<()> {
        if self.question != current_question || self.version != current_version {
            return Err(TimelineError::InvalidInput("问题版本已失效".into()));
        }
        if !choices.into_iter().any(|id| id == self.choice) {
            return Err(TimelineError::InvalidInput("选项已失效".into()));
        }
        Ok(())
    }
}

/// The shared gap format used by the ledger and by the App context responses.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ContextGap {
    pub id: String,
    pub start: i64,
    pub end: Option<i64>,
    pub step: u8,
    pub reason_code: String,
    pub filled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs_user_action: Option<bool>,
}

/// A reader ceiling, selected by the authenticated service channel. An attached AI may
/// use LocalAi only after the runtime verifies the actual inference destination is local.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextAudience {
    #[serde(rename = "self")]
    Owner,
    LocalAi,
    External,
}

pub struct ContextAccess<'a> {
    client: &'a ClientContext,
    reader: ContextAudience,
    action: &'static str,
}

impl ContextAccess<'_> {
    pub(crate) fn reader(&self) -> ContextAudience {
        self.reader
    }

    pub fn allows(&self, audience: ContextAudience) -> bool {
        self.reader <= audience
    }

    pub fn client_id(&self) -> &str {
        &self.client.id
    }

    pub fn scope(&self) -> &ClientScope {
        &self.client.scope
    }

    pub fn allowed_sources(&self) -> &[String] {
        &self.client.allowed_sources
    }

    /// Bind a page to its resolved query and authenticated reader. A projection supplies its
    /// monotonic publication sequence and rechecks current visibility even for older sequences.
    pub fn page(
        &self,
        resolved_query: impl Serialize,
        cursor: Option<&str>,
        latest_sequence: i64,
    ) -> Result<ContextPage> {
        ContextPage::open(
            self.action,
            self.client_id(),
            (self.reader, resolved_query),
            cursor,
            latest_sequence,
        )
    }
}

pub struct ContextPage {
    action: &'static str,
    fingerprint: String,
    snapshot: i64,
    after: Option<(i64, String)>,
}

impl ContextPage {
    pub(crate) fn open(
        action: &'static str,
        client_id: &str,
        resolved_query: impl Serialize,
        cursor: Option<&str>,
        latest_sequence: i64,
    ) -> Result<Self> {
        let fingerprint = request_fingerprint(&(client_id, resolved_query));
        let mut page = Self {
            action,
            fingerprint,
            snapshot: latest_sequence,
            after: None,
        };
        if let Some(cursor) = cursor {
            let cursor = decode_cursor(cursor, action, &page.fingerprint)?;
            if !(0..=latest_sequence).contains(&cursor.snap) {
                return Err(TimelineError::InvalidCursor);
            }
            page.snapshot = cursor.snap;
            page.after = Some((
                cursor.t.ok_or(TimelineError::InvalidCursor)?,
                cursor
                    .id
                    .filter(|id| !id.is_empty())
                    .ok_or(TimelineError::InvalidCursor)?,
            ));
        }
        Ok(page)
    }

    pub fn snapshot(&self) -> i64 {
        self.snapshot
    }

    pub fn after(&self) -> Option<(i64, &str)> {
        self.after
            .as_ref()
            .map(|(position, id)| (*position, id.as_str()))
    }

    /// A keyset anchor uses the last emitted object's stable sort position and ID.
    pub fn cursor_after(&self, position: i64, id: &str) -> String {
        let mut cursor = PageCursor::new(self.action, self.snapshot, &self.fingerprint);
        cursor.t = Some(position);
        cursor.id = Some(id.into());
        encode_cursor(&cursor)
    }
}

impl TimelineStore {
    /// Common access gate for new context projections. Only a trusted caller may select the reader.
    /// The write callback must check its target and apply the operation atomically; the gate grants
    /// the named operation only. For paged reads, fit the page to the scope budget before returning.
    pub fn with_context_access<R: Serialize>(
        &self,
        request: &ContextRequest,
        client_id: &str,
        reader: ContextAudience,
        count: impl Fn(&R) -> Option<i64>,
        project: impl FnOnce(&ContextAccess<'_>) -> Result<R>,
    ) -> Result<R> {
        let mut audit_args = request.args.clone();
        if request.writes() {
            for key in ["content", "text"] {
                if let Some(value) = audit_args.get_mut(key) {
                    *value = "<redacted>".into();
                }
            }
        }
        self.audited(request.action, client_id, &audit_args, count, |client| {
            if self.is_internal(client_id)? != (reader == ContextAudience::Owner) {
                return Err(TimelineError::Denied("out_of_scope".into()).into());
            }
            let scope = &client.scope;
            if request.writes() {
                if reader != ContextAudience::Owner
                    && (!scope.text
                        || !scope.derived
                        || !scope.writes.iter().any(|w| w == request.action))
                {
                    return Err(TimelineError::Denied("write_not_permitted".into()).into());
                }
            } else {
                if !scope.text {
                    return Err(TimelineError::Denied("text_scope".into()).into());
                }
                if !scope.derived {
                    return Err(TimelineError::Denied("out_of_scope".into()).into());
                }
            }
            let output = project(&ContextAccess {
                client,
                reader,
                action: request.action,
            })?;
            if !request.writes() && encoded_len(&output) as i64 > scope.max_result_bytes {
                return Err(TimelineError::Denied("max_result_bytes_too_small".into()).into());
            }
            Ok(output)
        })
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod wire_tests;

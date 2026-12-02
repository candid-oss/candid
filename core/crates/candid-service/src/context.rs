//! App-only bindings for core context projections (docs/specs/local-channel.md#local-channel).

use crate::catalog;
use crate::http::{HttpRequest, HttpResponse};
use crate::local::Core;
use crate::router::{describe, lock, run_tool, store_error};
use candid_store::{context_tools::ContextRequest, CalendarOccurrence, TimelineError};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct CalendarState {
    snapshot: Option<(Instant, Vec<CalendarOccurrence>)>,
    request: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CalendarUpdate {
    action: String,
    request: i64,
    items: Option<Vec<CalendarOccurrence>>,
}

fn reply(value: Value) -> HttpResponse {
    HttpResponse {
        status: 200,
        body: serde_json::to_vec(&value).expect("JSON response"),
    }
}

fn calendar_update(core: &Core, body: Value) -> HttpResponse {
    let Ok(update) = serde_json::from_value::<CalendarUpdate>(body) else {
        return HttpResponse::error(400, "calendar_snapshot", "日程快照无效。");
    };
    let items = update.items;
    if update.action != "calendar_snapshot"
        || update.request <= 0
        || items.as_ref().is_some_and(|items| {
            items.len() > 128
                || items.iter().any(|item| {
                    item.start > item.end
                        || item.title.len() > 500
                        || item.key.len() > 512
                        || item.calendar_id.len() > 256
                        || item.source_id.len() > 128
                        || item.attendees.len() > 12
                        || item.attendees.iter().any(|name| name.len() > 160)
                })
        })
    {
        return HttpResponse::error(400, "calendar_snapshot", "日程快照无效。");
    }
    let mut calendar = core
        .context_calendar
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if update.request < calendar.request {
        return HttpResponse::error(409, "calendar_snapshot_changed", "日程快照已经更新。");
    }
    calendar.request = update.request;
    calendar.snapshot = items.map(|items| (Instant::now(), items));
    drop(calendar);
    core.feed.announce("calendar_snapshot");
    reply(json!({"ok":true}))
}

pub(crate) fn handle(core: &Core, request: &HttpRequest) -> HttpResponse {
    if request.method != "POST" {
        return HttpResponse::error(405, "method", "请使用 POST /local/context。");
    }
    if request.headers.contains_key("authorization") {
        return HttpResponse::error(403, "internal_only", "这个接口只供 Candid App 使用。");
    }
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(body) => body,
        Err(error) => return HttpResponse::error(400, "invalid_input", &describe(&error)),
    };
    if body["action"] == "calendar_snapshot" {
        return calendar_update(core, body);
    }
    if body["action"] == "publish_collaboration_profile" {
        let (Some(preview), Some(expected)) = (
            body["preview_key"].as_str(),
            body["expected_version"].as_i64(),
        ) else {
            return store_error(&TimelineError::InvalidInput("缺少协作说明预览版本".into()));
        };
        let out =
            lock(&core.store).publish_context_profile(&core.internal_client, preview, expected);
        return match out {
            Ok(value) => {
                core.feed.publish("data");
                reply(value)
            }
            Err(TimelineError::Denied(code)) if code == "collaboration_preview_changed" => {
                HttpResponse::error(409, &code, "协作说明预览已经变化。")
            }
            Err(error) => store_error(&error),
        };
    }
    let command = match ContextRequest::from_local(body) {
        Ok(command) => command,
        Err(error) => return store_error(&error),
    };
    let action = command.action();
    if matches!(
        action,
        "today"
            | "day_timeline"
            | "now"
            | "status_glance"
            | "loops"
            | "attention"
            | "collaboration_profile"
            | "mute"
            | "answer"
            | "loop_state"
    ) {
        let calendar = core
            .context_calendar
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .as_ref()
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(900))
            .map(|(_, items)| items.clone())
            .unwrap_or_default();
        let result = lock(&core.store).context_delivery(&command, &core.internal_client, &calendar);
        return match result {
            Ok(value) => {
                if command.writes() {
                    core.feed.publish("data");
                }
                reply(value)
            }
            Err(error) => store_error(&error),
        };
    }
    // ContextRequest includes the legacy person name. Its v2 relationship expansion
    // is independent of the existing /v1/person interface.
    if action == "person" || catalog::tool(action).is_none() {
        return HttpResponse::error(404, "unknown_tool", "当前版本没有提供这个上下文操作。");
    }
    let args = serde_json::to_vec(command.args()).expect("JSON object serializes");
    let response = run_tool(&lock(&core.store), action, &args, &core.internal_client);
    if command.writes() && response.status == 200 {
        core.feed.announce("data");
    }
    response
}

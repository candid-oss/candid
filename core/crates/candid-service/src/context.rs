//! App-only bindings for core context projections (docs/specs/query.md#local-channel).

use crate::catalog;
use crate::http::{HttpRequest, HttpResponse};
use crate::local::Core;
use crate::router::{describe, lock, run_tool, store_error};
use candid_store::context_tools::ContextRequest;

pub(crate) fn handle(core: &Core, request: &HttpRequest) -> HttpResponse {
    if request.method != "POST" {
        return HttpResponse::error(405, "method", "请使用 POST /local/context。");
    }
    if request.headers.contains_key("authorization") {
        return HttpResponse::error(403, "internal_only", "这个接口只供 Candid App 使用。");
    }
    let body = match serde_json::from_slice(&request.body) {
        Ok(body) => body,
        Err(error) => return HttpResponse::error(400, "invalid_input", &describe(&error)),
    };
    let command = match ContextRequest::from_local(body) {
        Ok(command) => command,
        Err(error) => return store_error(&error),
    };
    let action = command.action();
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

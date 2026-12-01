use candid_service::{
    ai_conversations::{decode_request, ConversationPage, ConversationRequest, PATH},
    router::is_local_only,
    HttpRequest, MAX_BODY,
};
use serde_json::{json, Value};
use std::collections::HashMap;

const CHAT: &str = "7076c3b8-7b23-46d0-ae43-a262989a3b2b";
const PAGE: &str = include_str!("../../../fixtures/ai-chats/read-page.json");

fn post(body: Value) -> HttpRequest {
    HttpRequest {
        method: "POST".into(),
        path: PATH.into(),
        headers: HashMap::new(),
        body: serde_json::to_vec(&body).unwrap(),
    }
}

#[test]
fn requests_are_typed_and_bounded() {
    let request = post(json!({"action":"read","id":CHAT,"cursor":"synthetic-next-page","limit":1}));
    let ConversationRequest::Read { id, cursor, limit } = decode_request(&request).unwrap() else {
        panic!("expected a conversation read");
    };
    assert_eq!(id.as_str(), CHAT);
    assert_eq!(cursor.as_deref(), Some("synthetic-next-page"));
    assert_eq!(limit, Some(1));
    for bad in [
        json!({"action":"read","id":CHAT,"limit":0}),
        json!({"action":"read","id":CHAT,"limit":101}),
        json!({"action":"read","id":"../synthetic"}),
        json!({"action":"read","id":CHAT,"file":"/tmp/synthetic.json"}),
        json!({"action":"delete","id":CHAT}),
    ] {
        assert_eq!(decode_request(&post(bad)).unwrap_err().status, 400);
    }
    let mut too_large = request;
    too_large.body.resize(MAX_BODY + 1, b' ');
    assert_eq!(decode_request(&too_large).unwrap_err().status, 413);
}

#[test]
fn only_app_socket_requests_are_accepted() {
    assert!(is_local_only(PATH));
    let mut req = post(json!({"action":"list"}));
    req.headers
        .insert("authorization".into(), "Bearer synthetic".into());
    assert_eq!(decode_request(&req).unwrap_err().status, 403);
    req.headers.clear();
    req.method = "GET".into();
    assert_eq!(decode_request(&req).unwrap_err().status, 405);
}

#[test]
fn update_rejects_a_conflicting_message_or_an_app_generated_summary() {
    let page: Value = serde_json::from_str(PAGE).unwrap();
    let mut message = page["messages"][0].clone();
    let update = |upsert: Vec<Value>, remove| {
        post(
            json!({"action":"update","id":CHAT,"expected_revision":2,"upsert":upsert,"remove":remove}),
        )
    };
    assert_eq!(
        decode_request(&update(vec![message.clone()], json!([])))
            .unwrap_err()
            .status,
        400
    );
    message["summaryOnly"] = json!(false);
    assert_eq!(
        decode_request(&update(vec![message.clone()], json!([message["id"]])))
            .unwrap_err()
            .status,
        400
    );
    assert!(decode_request(&update(vec![message], json!([]))).is_ok());
}

#[test]
fn the_shared_page_carries_summary_provenance_and_millisecond_times() {
    let page: ConversationPage = serde_json::from_str(PAGE).unwrap();
    assert_eq!(page.conversation.id.as_str(), CHAT);
    assert!(page.messages[0].summary_only);
    assert_eq!(page.messages[0].references, ["synthetic-meeting"]);
    assert_eq!(
        page.conversation
            .updated
            .timestamp_millis()
            .rem_euclid(1000),
        125
    );
    assert_eq!(
        serde_json::to_value(page).unwrap(),
        serde_json::from_str::<Value>(PAGE).unwrap()
    );
}

use super::*;
use crate::fixtures::fixture_path;
use serde_json::json;

fn examples() -> Value {
    serde_json::from_slice(&std::fs::read(fixture_path("context-tools/app-wire.json")).unwrap())
        .unwrap()
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Reference {
    id: String,
    kind: String,
    revision: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    span: Option<Span>,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Span {
    start: i64,
    end: i64,
}

#[derive(Deserialize, Serialize)]
struct Page<Item> {
    items: Vec<Item>,
    next_cursor: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Loop {
    id: String,
    owner: String,
    counterpart: Option<String>,
    what: String,
    state: String,
    since: Option<i64>,
    due: Option<i64>,
    refs: Vec<Reference>,
}

#[derive(Deserialize, Serialize)]
struct Attention {
    id: String,
    kind: String,
    text: String,
    expires_at: Option<i64>,
    needs_user_action: bool,
    refs: Vec<Reference>,
    question_version: Option<i64>,
    options: Option<Vec<Choice>>,
}

#[derive(Deserialize, Serialize)]
struct Choice {
    id: String,
    label: String,
}

#[derive(Deserialize, Serialize)]
struct Today {
    date: String,
    now: Option<Value>,
    waiting_on_you: Option<Vec<Loop>>,
    waiting_on_you_total: Option<u64>,
    near_meetings: Option<Vec<Value>>,
    schedule: Vec<Value>,
    threads: Vec<Thread>,
    changes: Vec<Value>,
    gaps: Vec<ContextGap>,
    review: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    review_refs: Option<Vec<Reference>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    activity_blocks: Option<Page<Block>>,
}

#[derive(Deserialize, Serialize)]
struct Thread {
    id: String,
    title: String,
    summary: String,
    detail: Option<String>,
    state: ThreadState,
    last_active: Option<i64>,
    blocks: Vec<Block>,
    refs: Vec<Reference>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ThreadState {
    Active,
    Stalled,
    Closed,
}

#[derive(Deserialize, Serialize)]
struct Block {
    id: String,
    start: i64,
    end: i64,
    main: Option<String>,
    refs: Vec<Reference>,
}

#[derive(Deserialize, Serialize)]
struct ColdStart {
    state: String,
    sources: Vec<Progress>,
}

#[derive(Deserialize, Serialize)]
struct Progress {
    source: String,
    processed: u64,
    total: Option<u64>,
    phase: String,
    reason: Option<String>,
    needs_user_action: bool,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    id: String,
    question: String,
    line: String,
    paragraph: Option<String>,
    refs: Vec<Reference>,
    counterexamples: Vec<Reference>,
    status: String,
    audience: ContextAudience,
    version: i64,
    updated_at: i64,
    valid_from: Option<i64>,
    valid_to: Option<i64>,
    confirmed_at: Option<i64>,
    method: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct UnavailableReference {
    status: String,
    reason: String,
}

fn decode<T: serde::de::DeserializeOwned>(body: &Value) -> T {
    serde_json::from_value(body.clone()).unwrap()
}

fn assert_round_trip<T: serde::de::DeserializeOwned + Serialize>(fixture: &Value, name: &str) {
    let response = &fixture[name]["response"];
    assert_eq!(
        serde_json::to_value(decode::<T>(response)).unwrap(),
        *response,
        "{name}"
    );
}

#[test]
fn shared_results_have_the_same_fields_and_explicit_nulls_after_rust_serialization() {
    let fixture = examples();
    assert_round_trip::<Today>(&fixture, "today");
    assert_round_trip::<Today>(&fixture, "history");
    assert_round_trip::<Thread>(&fixture, "work_thread");
    assert_round_trip::<UnavailableReference>(&fixture, "context_reference");
    assert_round_trip::<Page<Loop>>(&fixture, "loops");
    assert_round_trip::<ColdStart>(&fixture, "coldstart");
    assert_round_trip::<Page<Entry>>(&fixture, "about_me");
    assert_round_trip::<Page<Attention>>(&fixture, "attention");
    assert_round_trip::<Page<Attention>>(&fixture, "attention_empty");
}

#[test]
fn shared_app_requests_pass_the_same_core_operation_parser() {
    let fixture = examples();
    for (name, example) in fixture.as_object().unwrap() {
        if name == "answer_invalid" {
            continue;
        }
        let body = &example["request"];
        let local = ContextRequest::from_local(body.clone()).unwrap();
        let mut args = body.as_object().unwrap().clone();
        args.remove("action");
        let tool = ContextRequest::from_tool(local.action(), Value::Object(args)).unwrap();
        assert_eq!(local.action(), body["action"].as_str().unwrap(), "{name}");
        assert_eq!(local.args(), tool.args(), "{name}");
        assert_eq!(local.answer(), tool.answer(), "{name}");
    }
}

#[test]
fn gap_references_and_lists_use_the_shared_response_shape() {
    let fixture = examples();
    let today = &fixture["today"]["response"];
    let history = &fixture["history"]["response"];
    let gap: ContextGap = decode(&today["gaps"][0]);
    assert_eq!(gap.end, None);
    assert_eq!(gap.step, 1);
    assert_eq!(gap.reason_code, "source_offline");
    assert!(!gap.filled);
    assert_eq!(serde_json::to_value(gap).unwrap(), today["gaps"][0]);
    assert_eq!(today["waiting_on_you"], json!([]));
    assert_eq!(history.get("waiting_on_you"), Some(&Value::Null));

    let mut expected = fixture["context_reference"]["request"].clone();
    expected.as_object_mut().unwrap().remove("action");
    assert_eq!(fixture["work_thread"]["response"]["blocks"][0]["refs"][1], expected);

    let loops: Page<Loop> = decode(&fixture["loops"]["response"]);
    let row = &loops.items[0];
    assert_eq!(
        (&*row.owner, &*row.state, row.since, row.due),
        ("other", "open", None, None)
    );
    assert_eq!(loops.next_cursor.as_deref(), Some("synthetic-page-two"));
    let thread_ref = &fixture["work_thread"]["response"]["blocks"][0]["refs"][0];
    assert_eq!(row.refs[0], decode::<Reference>(thread_ref));
    assert_eq!(row.refs[0].span, Some(Span { start: 4, end: 11 }));
    assert_eq!(serde_json::to_value(&row.refs[0]).unwrap(), *thread_ref);
    let reference = &fixture["about_me"]["response"]["items"][0]["refs"][0];
    assert_eq!(decode::<Reference>(reference).revision, 1);
    assert!(decode::<Reference>(reference).span.is_none());

    let empty = &fixture["attention_empty"]["response"];
    assert_eq!(
        serde_json::to_value(decode::<Page<Value>>(empty)).unwrap(),
        *empty
    );
    assert!(fixture["coldstart"]["response"]["sources"][0]["total"].is_null());
}

#[test]
fn answer_requires_the_current_question_version_and_authoritative_option() {
    let fixture = examples();
    let request = ContextRequest::from_local(fixture["answer"]["request"].clone()).unwrap();
    let answer = request.answer().unwrap();
    let attention: Page<Attention> = decode(&fixture["attention"]["response"]);
    let question = &attention.items[0];
    let version = question.question_version.unwrap();
    let choices = question.options.as_ref().unwrap();
    let options = || choices.iter().map(|option| option.id.as_str());
    assert!(choices.iter().all(|option| !option.label.is_empty()));
    assert_eq!(
        answer.validate_choice(&question.id, version, options()),
        Ok(())
    );
    for (id, current_version) in [
        ("synthetic-replacement", version),
        (question.id.as_str(), version + 1),
    ] {
        assert!(matches!(
            answer.validate_choice(id, current_version, options()),
            Err(TimelineError::InvalidInput(_))
        ));
    }
    assert!(matches!(
        answer.validate_choice(&question.id, version, ["now"]),
        Err(TimelineError::InvalidInput(_))
    ));

    for body in fixture["answer_invalid"].as_array().unwrap() {
        assert!(
            matches!(
                ContextRequest::from_local(body.clone()),
                Err(TimelineError::InvalidInput(_))
            ),
            "{body}"
        );
        let mut args = body.as_object().unwrap().clone();
        args.remove("action");
        assert!(
            matches!(
                ContextRequest::from_tool("answer", Value::Object(args)),
                Err(TimelineError::InvalidInput(_))
            ),
            "{body}"
        );
    }
}

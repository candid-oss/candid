//! A fresh owner-only calendar snapshot is required alongside the exact current timeline occurrence.
use candid_service::{
    local::local_request,
    serve::{ServeOptions, Service},
};
use candid_store::{uuid_v4, IngestBatch, IngestEvent, SourcePolicy};
use serde_json::{json, Value};

#[test]
fn live_calendar_retracts_meeting_briefing_on_move_cancellation_and_source_revocation() {
    let dir = std::path::PathBuf::from(format!("/tmp/candid-i2-delivery-{}", &uuid_v4()[..8]));
    let run = dir.join("run");
    let socket = run.join("core.sock");
    let mut options = ServeOptions::new(dir.join("timeline"), run);
    options.socket = Some(socket.clone());
    options.power = Some(true);
    let service = Service::start(&options, |_| {}).unwrap();
    let (source, start, end, modified, date) = {
        let store = service.store.lock().unwrap();
        let now = store.clock.now_ms();
        let start = now + 60_000;
        let end = start + 900_000;
        let source = store
            .register_source(
                "calendar.system",
                "SYNTHETIC calendar",
                &SourcePolicy {
                    agent_visible: false,
                    ..Default::default()
                },
            )
            .unwrap();
        let mut event = IngestEvent::new("synthetic-meeting", "calendar.event", Some(start));
        event.end_ms = Some(end);
        event.title = Some("SYNTHETIC briefing".into());
        event.time_basis = "source".into();
        event.payload = json!({"calendar_id":"synthetic","status":"confirmed","all_day":false,"source_modified_ms":now});
        store
            .ingest(&IngestBatch {
                source_id: source.clone(),
                events: vec![event],
                ..Default::default()
            })
            .unwrap();
        (
            source,
            start,
            end,
            now,
            store.clock.zone.local(start).date().to_string(),
        )
    };
    let call = |body: Value| {
        let (status, result) = local_request(
            &socket,
            "POST",
            "/local/context",
            body.to_string().as_bytes(),
        )
        .unwrap();
        (status, serde_json::from_slice::<Value>(&result).unwrap())
    };
    let slot = |start: i64, end: i64, modified: i64| {
        json!({"source_id":source,"calendar_id":"synthetic","key":"synthetic-meeting",
        "start":start,"end":end,"title":"SYNTHETIC briefing","modified":modified,"confirmed":true,"all_day":false,"attendees":["SYNTHETIC attendee"]})
    };
    let snapshot = |request, items| {
        call(json!({"action":"calendar_snapshot","request":request,"items":items}))
    };
    let day = || call(json!({"action":"today","date":date})).1;
    assert_eq!(day()["schedule"], json!([]));
    assert_eq!(snapshot(1, json!([slot(start, end, modified)])).0, 200);
    let active = day();
    assert_eq!(active["schedule"][0]["refs"][0]["revision"], 1);
    let mut reference = active["schedule"][0]["refs"][0].clone();
    reference["action"] = json!("context_reference");
    assert!(reference["revision_fingerprint"].is_string());
    assert_eq!(call(reference).1["status"], "available");
    assert_eq!(
        active["schedule"][0]["briefing"],
        "与会者：SYNTHETIC attendee"
    );
    assert_eq!(
        call(json!({"action":"attention"})).1["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        snapshot(2, json!([slot(start + 60_000, end + 60_000, modified + 1)])).0,
        200
    );
    assert_eq!(day()["schedule"][0]["start"], start + 60_000);
    assert!(day()["schedule"][0]["briefing"].is_null());
    assert_eq!(call(json!({"action":"attention"})).1["items"], json!([]));
    assert_eq!(snapshot(3, json!([])).0, 200);
    assert_eq!(snapshot(2, json!([slot(start, end, modified)])).0, 409);
    assert_eq!(day()["schedule"], json!([]));

    assert_eq!(snapshot(4, json!([slot(start, end, modified)])).0, 200);
    service
        .store
        .lock()
        .unwrap()
        .set_source_status(&source, "revoked", None)
        .unwrap();
    assert_eq!(day()["schedule"], json!([]));
    assert_eq!(call(json!({"action":"attention"})).1["items"], json!([]));
    let profile = call(json!({"action":"collaboration_profile"})).1;
    assert_eq!(profile["version"], 0);
    assert_eq!(profile["text"], "");
    let preview = profile["preview_key"].as_str().unwrap();
    assert_eq!(call(json!({"action":"publish_collaboration_profile","preview_key":preview,"expected_version":99})).0,409);
    let (status, published) = call(
        json!({"action":"publish_collaboration_profile","preview_key":preview,"expected_version":0}),
    );
    assert_eq!(status, 200);
    assert_eq!(published["version"], 1);
    assert_eq!(published["text"], profile["preview"]);
    assert!(published["preview_key"].is_null());
    assert_eq!(
        call(json!({"action":"answer","question":"synthetic","version":1,"choice":"yes"})).0,
        403
    );
    service.stop();
    std::fs::remove_dir_all(dir).unwrap();
}

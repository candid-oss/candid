//! A mixed SYNTHETIC desktop and mail interval through the real worker and a loopback model.
use candid_service::{background::Background, router::SharedStore};
use candid_store::{context_blocks::DayBlocksRequest, fixtures, testing::RowExt, *};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

fn answer(stream: &mut TcpStream) -> Value {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(&mut *stream);
    let mut len = 0;
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                len = value.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body).unwrap();
    let request: Value = serde_json::from_slice(&body).unwrap();
    let packet = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find_map(|msg| {
            msg["content"]
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .filter(|v| v["evidence"].is_array())
        });
    let reply = if let Some(packet) = &packet {
        let evidence = packet["evidence"].as_array().unwrap();
        let sent = evidence
            .iter()
            .find(|v| v["source"] == "mail" && v["outcome"] == "sent")
            .unwrap();
        let screen = evidence.iter().find(|v| v["source"] == "screen").unwrap();
        json!({"main":{"statement":"SYNTHETIC wrote and sent the report","refs":[screen["id"],sent["id"]]},
               "steps":[],"links":[{"from":[screen["id"]],"to":[sent["id"]],"kind":"related","statement":"SYNTHETIC related report"}],
               "outputs":[{"statement":"SYNTHETIC sent the report","kind":"sent","refs":[sent["id"]]}],
               "side":[],"pending":[],"new":[]})
    } else {
        json!({"title":"SYNTHETIC old model","summary":"SYNTHETIC old summary","citations":[]})
    };
    let response=json!({"choices":[{"message":{"content":reply.to_string()}}],"usage":{"prompt_tokens":31,"completion_tokens":17}}).to_string();
    write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len()).unwrap();
    json!({"context":packet.is_some()})
}

fn drain(store: &SharedStore, worker: &mut Background) {
    for _ in 0..200 {
        if !worker.pass(store, 0, &|| {}) {
            return;
        }
    }
    panic!("the synthetic worker did not settle");
}

#[test]
fn mixed_desktop_and_mail_get_one_model_call_and_both_day_views() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(Mutex::new(Vec::new()));
    let server = {
        let stop = stop.clone();
        let calls = calls.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // macOS can inherit the listener's nonblocking mode on accepted sockets.
                        stream.set_nonblocking(false).unwrap();
                        calls.lock().unwrap().push(answer(&mut stream));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("loopback stub: {e}"),
                }
            }
        })
    };
    let root = fixtures::temp_root("context-worker");
    let at = fixtures::at(10.0);
    let now = Arc::new(AtomicI64::new(at - 60_000));
    let clock = {
        let now = now.clone();
        Clock::with(
            move || now.load(Ordering::SeqCst),
            Zone::named("Asia/Shanghai").unwrap(),
        )
    };
    let store = TimelineStore::open(&root, "SYNTHETIC", true, clock).unwrap();
    store.power_declare(Some(true)).unwrap();
    let desktop = store
        .register_source("mac.desktop", "SYNTHETIC desktop", &SourcePolicy::default())
        .unwrap();
    let mail = store
        .register_source("mail.imap", "SYNTHETIC mail", &SourcePolicy::default())
        .unwrap();
    let client = store
        .register_client("SYNTHETIC reader", "mcp", &ClientScope::unbounded(), None)
        .unwrap()
        .client_id;
    store.model_command(&json!({"action":"save","config":{"version":1,"roles":[
        {"role":"summary","model":{"provider_id":"stub","model_id":"synthetic"}}
    ],"models":[{"provider_id":"stub","model_id":"synthetic"}],"providers":[
        {"provider_id":"stub","name":"SYNTHETIC","api":"openai-chat","base_url":format!("http://127.0.0.1:{port}/v1"),"destination":"on_device","enabled":true}
    ]}})).unwrap();
    let mut features = store.feature_settings().unwrap();
    for feature in features["items"].as_object_mut().unwrap().values_mut() {
        feature["enabled"] = json!(false);
    }
    features["items"]["screen-episodes"]["enabled"] = json!(true);
    features["items"]["screen-episodes"]["sources"] = json!(["*"]);
    store.save_feature_settings(&features).unwrap();
    let mut focus = IngestEvent::new("app", "app.focus", Some(at));
    focus.end_ms = Some(at + 55_000);
    focus.app_name = Some("SYNTHETIC editor".into());
    let mut screen = IngestEvent::new("screen", "screen.text", Some(at + 10_000));
    screen.app_name = focus.app_name.clone();
    screen.title = Some("SYNTHETIC report".into());
    screen.text.push(IngestText::new(
        "body",
        "SYNTHETIC editor body with the report",
    ));
    let mut later = screen.clone();
    later.source_key = "screen-later".into();
    later.start_ms = Some(at + 30_000);
    later.text[0] = IngestText::new("body", "SYNTHETIC editor body with updated results");
    let desktop_batch = IngestBatch {
        source_id: desktop,
        events: vec![focus, screen, later],
        ..Default::default()
    };
    store.ingest(&desktop_batch).unwrap();
    let mut sent = IngestEvent::new("send", "mail.message", Some(at + 22_000));
    sent.payload = json!({"direction":"sent"});
    sent.text
        .push(IngestText::new("body", "SYNTHETIC email with report"));
    let mail_batch = IngestBatch {
        source_id: mail.clone(),
        events: vec![sent],
        ..Default::default()
    };
    store.ingest(&mail_batch).unwrap();
    now.store(at + 15 * 60_000, Ordering::SeqCst);
    let store: SharedStore = Arc::new(Mutex::new(store));
    let mut worker = Background::default();
    store
        .lock()
        .unwrap()
        .workflow_command(&json!({"action":"set_organization","enabled":false}))
        .unwrap();
    drain(&store, &mut worker);
    {
        let s = store.lock().unwrap();
        assert_eq!(
            s.raw_db()
                .scalar("SELECT COUNT(*) FROM blocks", &[])
                .unwrap(),
            0
        );
        s.workflow_command(&json!({"action":"set_organization","enabled":true}))
            .unwrap();
    }
    drain(&store, &mut worker);
    {
        let s = store.lock().unwrap();
        let views = s
            .day_blocks(
                &DayBlocksRequest {
                    date: "2027-01-15".into(),
                    ..Default::default()
                },
                &client,
            )
            .unwrap();
        let blocks = views["blocks"].as_array().unwrap();
        assert_eq!(blocks.len(), 1, "{views}");
        assert_eq!(blocks[0]["sources"], json!(["mail", "screen"]));
        assert_eq!(blocks[0]["outputs"][0]["kind"], "sent", "{views}");
        assert_eq!(blocks[0]["links"][0]["kind"], "related");
        let old = s
            .day(
                &DayRequest {
                    date: Some("2027-01-15".into()),
                    ..Default::default()
                },
                &client,
            )
            .unwrap();
        assert!(!old["blocks"].as_array().unwrap().is_empty(), "{old}");
        assert_eq!(old["blocks"][0]["by"], "rule");
        assert!(old["blocks"][0]["episode_id"]
            .as_str()
            .unwrap()
            .starts_with("screen:"));
        let ledger=s.raw_db().query("SELECT kind,COUNT(*),SUM(cpu_ms) FROM jobs WHERE kind GLOB 'context.*' AND state='done' GROUP BY kind ORDER BY kind",&[],|r|(r.text(0),r.int(1),r.opt_int(2))).unwrap();
        assert_eq!(
            ledger
                .iter()
                .map(|(k, n, _)| (k.as_str(), *n))
                .collect::<Vec<_>>(),
            [("context.cut", 1), ("context.read", 1)]
        );
        assert!(ledger.iter().all(|(_, _, cpu)| cpu.is_some()));
        // The glance reads the same block: organized up to its end, its main line as the latest.
        let app = s.internal_client("SYNTHETIC App", &ClientScope::unbounded()).unwrap();
        let glance = s
            .context_delivery(&context_tools::ContextRequest::from_local(json!({"action":"status_glance"})).unwrap(), &app, &[])
            .unwrap();
        assert_eq!(glance["latest"]["main"], "SYNTHETIC wrote and sent the report", "{glance}");
        assert_eq!(glance["organized_until"], json!(blocks[0]["end"].as_i64().unwrap().min(now.load(Ordering::SeqCst))), "{glance}");
        eprintln!("I1a lifecycle kind,count,CPU-ms {ledger:?}");
        assert_eq!(
            s.raw_db()
                .scalar("SELECT COUNT(*) FROM ai_calls WHERE feature<>'memory-organize'", &[])
                .unwrap(),
            1,
            "the block is read with one model call"
        );
        // Understanding reads the whole batch in one call of its own.
        assert!(s.raw_db().scalar("SELECT COUNT(*) FROM ai_calls WHERE feature='memory-organize'", &[]).unwrap() <= 1);
        s.ingest(&desktop_batch).unwrap();
        s.ingest(&mail_batch).unwrap();
    }
    drain(&store, &mut worker);
    {
        let s = store.lock().unwrap();
        let source_event = s.event_id(&mail, "send").unwrap().unwrap();
        s.delete_events(&[source_event], "user").unwrap();
        let views = s
            .day_blocks(
                &DayBlocksRequest {
                    date: "2027-01-15".into(),
                    ..Default::default()
                },
                &client,
            )
            .unwrap();
        assert!(views["blocks"].as_array().unwrap().is_empty());
    }
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    // The block reading is the one `context` call; understanding adds one batch call of its own.
    let seen = calls.lock().unwrap().clone();
    assert_eq!(seen.iter().filter(|c| **c == json!({"context":true})).count(), 1);
    assert!(seen.len() <= 2, "understanding makes at most one extra call");
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

/// A busy SYNTHETIC day at real scale: more blocks than one result can hold and capture moments
/// recorded as gaps without an end. Today still answers within the client's budget, pages the
/// remaining blocks, and shows only real coverage gaps, on that day and not on later days.
#[test]
fn busy_day_fits_today_and_point_gaps_stay_on_their_day() {
    let root = fixtures::temp_root("busy-day");
    let at = fixtures::at(9.0);
    let now = Arc::new(AtomicI64::new(at));
    let clock = {
        let now = now.clone();
        Clock::with(move || now.load(Ordering::SeqCst), Zone::named("Asia/Shanghai").unwrap())
    };
    let store = TimelineStore::open(&root, "SYNTHETIC", true, clock).unwrap();
    store.power_declare(Some(true)).unwrap();
    let desktop = store
        .register_source("mac.desktop", "SYNTHETIC desktop", &SourcePolicy::default())
        .unwrap();
    let mut events = Vec::new();
    for i in 0..40i64 {
        let start = at + i * 15 * 60_000;
        let mut focus = IngestEvent::new(&format!("focus-{i}"), "app.focus", Some(start));
        focus.end_ms = Some(start + 6 * 60_000);
        focus.app_name = Some(format!("SYNTHETIC app {i}"));
        events.push(focus);
        // A moment capture could not read: no end, followed by readable text a minute later.
        let mut moment = IngestEvent::new(&format!("moment-{i}"), "coverage.gap", Some(start + 60_000));
        moment.payload = json!({"reason_code":"text_unavailable"});
        events.push(moment);
        for k in 0..3i64 {
            let mut screen = IngestEvent::new(&format!("screen-{i}-{k}"), "screen.text", Some(start + (2 + k) * 60_000));
            screen.app_name = Some(format!("SYNTHETIC app {i}"));
            screen.title = Some(format!("SYNTHETIC window {i}-{k}"));
            screen.text.push(IngestText::new("body", &format!("SYNTHETIC body {i} {k} with enough words to keep")));
            events.push(screen);
        }
    }
    let mut paused = IngestEvent::new("paused", "coverage.gap", Some(at + 3 * 60 * 60_000 + 7 * 60_000));
    paused.end_ms = Some(at + 3 * 60 * 60_000 + 14 * 60_000);
    paused.payload = json!({"reason_code":"paused"});
    events.push(paused);
    store
        .ingest(&IngestBatch { source_id: desktop.clone(), events, ..Default::default() })
        .unwrap();
    let date = store.clock.zone.local(at).date();
    now.store(at + 11 * 60 * 60_000, Ordering::SeqCst);
    let store: SharedStore = Arc::new(Mutex::new(store));
    let mut worker = Background::default();
    drain(&store, &mut worker);
    let s = store.lock().unwrap();
    let all = s
        .day_blocks(&DayBlocksRequest { date: date.to_string(), limit: Some(200), ..Default::default() },
            &s.internal_client("SYNTHETIC all", &ClientScope::unbounded()).unwrap())
        .unwrap()["blocks"]
        .as_array()
        .unwrap()
        .len();
    assert!(all >= 20, "the synthetic day should cut into many blocks, got {all}");

    let client = s
        .internal_client("SYNTHETIC app", &ClientScope { max_result_bytes: 12_000, ..ClientScope::unbounded() })
        .unwrap();
    let today = |date: String| {
        s.context_delivery(&context_tools::ContextRequest::from_local(json!({"action":"today","date":date})).unwrap(), &client, &[])
    };
    let day = today(date.to_string()).expect("a busy day must not overflow the page");
    assert!(serde_json::to_vec(&day).unwrap().len() <= 12_000);
    let shown = day["activity_blocks"]["items"].as_array().map_or(0, Vec::len);
    assert!(shown > 0 && shown < all, "fit some blocks and page the rest: {shown} of {all}");
    assert!(day["activity_blocks"]["next_cursor"].is_string());
    let gaps = day["gaps"].as_array().unwrap();
    assert_eq!(gaps.len(), 1, "only the real pause is a gap: {gaps:?}");
    assert_eq!(gaps[0]["reason_code"], "paused");
    // Readable without a model: front-app time, and unnamed blocks named after their app and window.
    let glance = &day["glance"];
    assert!(glance["screen_seconds"].as_i64().unwrap() >= 40 * 6 * 60 - 60, "{glance}");
    assert!(glance["apps"][0]["name"].as_str().unwrap().starts_with("SYNTHETIC app"));
    let named = day["activity_blocks"]["items"].as_array().unwrap().iter()
        .filter(|b| b["main"].is_null()).filter_map(|b| b["label"].as_str()).collect::<Vec<_>>();
    assert!(!named.is_empty() && named.iter().all(|l| l.starts_with("SYNTHETIC app") && l.contains(" · SYNTHETIC window")), "{named:?}");
    // The timeline reads the whole day at once: every block, compact (no references), each named after its window.
    let roomy = s
        .internal_client("SYNTHETIC timeline", &ClientScope { max_result_bytes: 64_000, ..ClientScope::unbounded() })
        .unwrap();
    let timeline = s
        .context_delivery(&context_tools::ContextRequest::from_local(json!({"action":"day_timeline","date":date.to_string()})).unwrap(), &roomy, &[])
        .expect("the timeline read fits a busy day");
    let rows = timeline["items"].as_array().unwrap();
    assert_eq!(rows.len(), all, "all blocks in one page");
    assert!(timeline["next_cursor"].is_null());
    assert!(serde_json::to_vec(&timeline).unwrap().len() <= 64_000);
    assert!(rows.iter().all(|b| b.get("refs").is_none() && b["read"] == false && b["title"].is_null()), "{:?}", rows[0]);
    assert!(rows.iter().all(|b| b["label"].as_str().is_some_and(|l| l.starts_with("SYNTHETIC app"))), "{:?}", rows[0]);
    assert!(timeline["organized_until"].is_null(), "nothing has been read yet");
    // The menu bar and floating ball glance: no reading yet, so nothing is organized and the latest block is named
    // after its app and window; no calendar and no open commitments, so no next thing.
    let glance = s
        .context_delivery(&context_tools::ContextRequest::from_local(json!({"action":"status_glance"})).unwrap(), &client, &[])
        .unwrap();
    assert!(glance["organized_until"].is_null(), "{glance}");
    assert!(glance["next"].is_null(), "{glance}");
    let latest = &glance["latest"];
    assert!(latest["title"].as_str().is_some_and(|t| t.starts_with("SYNTHETIC app") && t.contains(" · SYNTHETIC window")), "{glance}");
    assert!(latest["main"].is_null() && latest["end"].as_i64() > latest["start"].as_i64(), "{glance}");
    assert!(latest["apps"][0]["name"].as_str().is_some_and(|n| n.starts_with("SYNTHETIC app")), "{glance}");
    let narrow = s
        .internal_client("SYNTHETIC narrow", &ClientScope { sources: vec![desktop.clone()], ..ClientScope::unbounded() })
        .unwrap();
    let limited = s
        .context_delivery(&context_tools::ContextRequest::from_local(json!({"action":"today","date":date.to_string()})).unwrap(), &narrow, &[])
        .unwrap();
    let other = limited["glance"]["screen_seconds"].as_i64().unwrap_or(0);
    assert!(other > 0, "a client allowed this source reads the same app time through its scope: {}", limited["glance"]);
    let blind = s
        .internal_client("SYNTHETIC blind", &ClientScope { sources: vec!["SYNTHETIC elsewhere".into()], ..ClientScope::unbounded() })
        .unwrap();
    let hidden = s
        .context_delivery(&context_tools::ContextRequest::from_local(json!({"action":"today","date":date.to_string()})).unwrap(), &blind, &[]);
    if let Ok(hidden) = hidden {
        assert_eq!(hidden["glance"]["screen_seconds"].as_i64().unwrap_or(0), 0, "no app time from sources outside the scope");
    }
    let hidden = s
        .context_delivery(&context_tools::ContextRequest::from_local(json!({"action":"status_glance"})).unwrap(), &blind, &[]);
    if let Ok(hidden) = hidden {
        assert!(hidden["latest"].is_null(), "no block from sources outside the scope: {hidden}");
    }

    let next = date.succ_opt().unwrap().to_string();
    let ledger = s
        .context_delivery(&context_tools::ContextRequest::from_local(json!({"action":"today","date":next})).unwrap(), &client, &[])
        .unwrap();
    assert_eq!(ledger["gaps"], json!([]), "old moments must not reappear on later days");
    drop(s);
    let _ = std::fs::remove_dir_all(&root);
}

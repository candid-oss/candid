use super::*;

#[test]
fn organization_holds_automatic_jobs_and_keeps_explicit_requests_under_the_usual_guards() {
    let world: Value =
        serde_json::from_str(include_str!("../../../../fixtures/lifecycle/world.json")).unwrap();
    let mut replies: Value =
        serde_json::from_str(include_str!("../../../../fixtures/lifecycle/replies.json")).unwrap();
    replies["rules"].as_array_mut().unwrap().push(json!({
        "step":"unknown", "when":[], "reply":"SYNTHETIC manual screenshot"
    }));
    let stub = Stub::with_rules(replies);
    let days: Vec<_> = world["days"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_str().unwrap().to_string())
        .collect();
    let now = Arc::new(AtomicI64::new(local_ms(&days[0], "06:00")));
    let read_clock = now.clone();
    let clock = Clock::with(
        move || read_clock.load(Ordering::SeqCst),
        Zone::named("Asia/Shanghai").unwrap(),
    );
    let root = fixtures::temp_root("organization");
    let s = TimelineStore::open(&root, "candid/lifecycle-test", true, clock).unwrap();
    let source = s
        .register_source(
            "mac.desktop",
            "SYNTHETIC desktop",
            &SourcePolicy::new(true, true),
        )
        .unwrap();
    s.model_command(&json!({"action":"save", "config": model_config(&stub.base_url())}))
        .unwrap();
    let mut features = s.feature_settings().unwrap();
    features["items"]["screen-excerpt"]["enabled"] = json!(true);
    features["items"]["screenshot"]["daily_calls"] = json!(1);
    s.save_feature_settings(&features).unwrap();
    s.power_declare(Some(false)).unwrap();
    assert_eq!(
        s.workflow_command(&json!({"action":"organization"}))
            .unwrap(),
        json!({"enabled":true})
    );
    assert_eq!(
        s.raw_db()
            .scalar(
                "SELECT COUNT(*) FROM store_meta WHERE key='workflows.organization/1'",
                &[]
            )
            .unwrap(),
        0
    );
    let drafts = s
        .workflow_command(&json!({"action":"status", "include_activity":false}))
        .unwrap()["settings"]
        .clone();
    let image = snapshot::fixtures_dir().join("lifecycle/screenshot.jpg");
    let mut shots = day_batches(&world, 1, &days, &source, &image, &s)
        .into_iter()
        .filter(|(_, batch)| batch.events.iter().any(|e| e.kind == "screen.shot"));
    let store = Arc::new(Mutex::new(s));
    let mut worker = background::Background::default();
    let capture = |(at, batch): (i64, IngestBatch)| {
        now.store(at + 60_000, Ordering::SeqCst);
        assert_eq!(
            store.lock().unwrap().ingest(&batch).unwrap().inserted,
            batch.events.len()
        );
    };
    let job = |id: &str| {
        store
            .lock()
            .unwrap()
            .job_command(&json!({"action":"get", "id":id}))
            .unwrap()
    };
    let excerpt_ids = || {
        store.lock().unwrap().raw_db().query(
        "SELECT j.job_id FROM jobs j JOIN events e ON e.event_id=j.input_ref WHERE j.kind='screen.excerpt' ORDER BY e.start_ms", &[], |r| r.text(0)).unwrap()
    };
    let set = |enabled| {
        store
            .lock()
            .unwrap()
            .workflow_command(&json!({"action":"set_organization", "enabled":enabled}))
            .unwrap()
    };
    let enqueue_image = || {
        let s = store.lock().unwrap();
        let id = uuid_v4();
        s.media_command(&json!({"action":"import", "id":id, "filename":"SYNTHETIC.jpg", "kind":"image", "source":"import", "path":image})).unwrap();
        s.workflow_command(&json!({"action":"enqueue", "step":"screenshot", "id":id}))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    drain(&store, &mut worker);
    capture(shots.next().unwrap());
    drain(&store, &mut worker);
    now.fetch_add(60_000, Ordering::SeqCst);
    drain(&store, &mut worker);
    let first = excerpt_ids().remove(0);
    assert_eq!(
        job(&first)["error_code"],
        "waiting_power",
        "a library with no setting still runs at the usual pace"
    );
    let requested = enqueue_image();
    store
        .lock()
        .unwrap()
        .raw_db()
        .execute(
            "UPDATE jobs SET manual=0 WHERE job_id=?",
            &[testing::rusqlite::types::Value::Text(requested.clone())],
        )
        .unwrap();
    assert_eq!(set(false), json!({"enabled":false,"changed":true}));
    capture(shots.next().unwrap());
    drain(&store, &mut worker);
    let pending = excerpt_ids();
    assert_eq!(
        pending.len(),
        2,
        "capture and enqueue continue while paused"
    );
    assert_eq!(pending[0], first);
    for id in &pending {
        let waiting = job(id);
        assert_eq!(
            (
                &waiting["state"],
                &waiting["error_code"],
                &waiting["attempt"]
            ),
            (&json!("queued"), &json!("waiting_organization"), &json!(0))
        );
    }
    assert!(stub.calls().is_empty());
    assert!(store
        .lock()
        .unwrap()
        .job_command(&json!({"action":"claim", "id":first, "owner":"fixture-worker"}))
        .unwrap()
        .is_null());
    assert_eq!(
        job(&requested)["error_code"],
        "waiting_power",
        "a pending request from an older core retains its original power rules"
    );
    assert_eq!(
        job(&requested)["manual"],
        false,
        "a regular request grants no power override"
    );
    store.lock().unwrap().power_declare(Some(true)).unwrap();
    drain(&store, &mut worker);
    assert_eq!(job(&requested)["state"], "done");
    let limited = enqueue_image();
    drain(&store, &mut worker);
    assert_eq!(
        job(&limited)["error_code"],
        "waiting_feature_budget",
        "an explicit enqueue still uses the feature budget"
    );
    assert_eq!(stub.calls().len(), 1);

    store.lock().unwrap().power_declare(Some(false)).unwrap();
    store
        .lock()
        .unwrap()
        .job_command(&json!({"action":"run_now", "id":first}))
        .unwrap();
    drain(&store, &mut worker);
    assert_eq!(job(&first)["state"], "done");
    assert_eq!(job(&pending[1])["error_code"], "waiting_organization");
    assert_eq!(stub.calls().len(), 2);
    assert!(
        !worker.due_now(&store, 0),
        "waiting settles without polling"
    );

    now.fetch_add(60_000, Ordering::SeqCst);
    assert_eq!(set(true), json!({"enabled":true,"changed":true}));
    assert!(
        worker.due_now(&store, 0),
        "the settings write wakes the existing scheduler steps"
    );
    drain(&store, &mut worker);
    assert_eq!(job(&pending[1])["error_code"], "waiting_power");
    assert_eq!(stub.calls().len(), 2);
    store.lock().unwrap().power_declare(Some(true)).unwrap();
    drain(&store, &mut worker);
    assert_eq!(
        excerpt_ids(),
        pending,
        "resumption uses the original job IDs"
    );
    for id in &pending {
        assert_eq!(job(id)["state"], "done");
        assert_eq!(job(id)["attempt"], 1);
    }
    assert_eq!(stub.calls().len(), 3);
    assert!(stub.calls().iter().all(|c| !c["reply"].is_null()));
    let s = store.lock().unwrap();
    assert_eq!(s.feature_settings().unwrap(), features);
    assert_eq!(
        s.workflow_command(&json!({"action":"status", "include_activity":false}))
            .unwrap()["settings"],
        drafts
    );
    let cpu = s.raw_db().query("SELECT kind,COUNT(*),SUM(cpu_ms),MAX(cpu_ms) FROM jobs WHERE state='done' GROUP BY kind ORDER BY kind",
        &[], |r| (r.text(0), r.int(1), r.opt_int(2), r.opt_int(3))).unwrap();
    assert_eq!(
        cpu.iter()
            .map(|(kind, count, ..)| (kind.as_str(), *count))
            .collect::<Vec<_>>(),
        [("screen.excerpt", 2), ("workflow.screenshot", 1)]
    );
    assert!(cpu
        .iter()
        .all(|(_, _, sum, max)| sum.is_some() && max.is_some()));
    eprintln!("Organization lifecycle CPU baseline (kind, count, sum ms, max ms): {cpu:?}");
    drop(s);
    drop(store);
    stub.stop();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn organization_holds_existing_automatic_skills_but_allows_explicit_skills() {
    let root = fixtures::temp_root("organization-skills");
    let s =
        TimelineStore::open(&root, "candid/lifecycle-test", true, fixtures::test_clock()).unwrap();
    s.power_declare(Some(true)).unwrap();
    let mut config = serde_json::to_value(s.automation_config().unwrap()).unwrap();
    config["skills"]["daily-review"]["automatic"] = json!(true);
    config["skills"]["daily-review"]["time"] = json!("00:00");
    s.automation_command(&json!({"action":"config", "config":config}))
        .unwrap();
    let mut report = s
        .automation_command(&json!({"action":"evaluation_scope"}))
        .unwrap();
    report.as_object_mut().unwrap().extend(json!({"format":"candid-context-evaluation/1",
        "dataset":"SYNTHETIC", "queries":30, "relevant":30, "retrieved_relevant":30,
        "noise_checked":30, "noise_correct":30, "summary_checked":10, "summary_errors":0, "grounded":true
    }).as_object().unwrap().clone());
    assert_eq!(
        s.automation_command(&json!({"action":"quality", "report":report}))
            .unwrap()["passed"],
        true
    );
    s.automation_scan().unwrap();
    let automatic = s.automation_rows(10).unwrap().remove(0)["id"]
        .as_str()
        .unwrap()
        .to_owned();
    s.workflow_command(&json!({"action":"set_organization", "enabled":false}))
        .unwrap();
    assert!(s.automation_claim().unwrap().is_null());
    let job = || {
        s.job_command(&json!({"action":"get", "id":automatic}))
            .unwrap()
    };
    assert_eq!(job()["error_code"], "waiting_organization");
    assert_eq!(job()["attempt"], 0);
    let manual = s
        .automation_command(&json!({"action":"run", "skill":"daily-review"}))
        .unwrap();
    assert_eq!(s.automation_claim().unwrap()["id"], manual["id"]);
    s.workflow_command(&json!({"action":"set_organization", "enabled":true}))
        .unwrap();
    assert_eq!(s.automation_claim().unwrap()["id"], automatic);
    assert_eq!(job()["state"], "running");
    assert!(job()["error_code"].is_null());
    s.automation_finish(&automatic, 1, "failed", &Value::Null, Some("offline"))
        .unwrap();
    s.workflow_command(&json!({"action":"set_organization", "enabled":false}))
        .unwrap();
    s.automation_command(&json!({"action":"retry", "id":automatic}))
        .unwrap();
    assert_eq!(s.automation_claim().unwrap()["id"], automatic);
    assert_eq!(job()["attempt"], 2);
    drop(s);
    let _ = std::fs::remove_dir_all(&root);
}

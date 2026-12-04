//! Synthetic persisted v17 rows with ordinary, audience-limited and source-limited evidence.
use super::*;
use crate::{
    fixtures, query::context_tools::ContextRequest, ClientScope, Clock, IngestBatch, IngestEvent,
    SourcePolicy, Zone,
};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, time::Instant};

const NOW: i64 = fixtures::FIXED_NOW_MS;
const DAY: i64 = 86_400_000;

struct Corpus {
    root: PathBuf,
    store: TimelineStore,
    owner: String,
    external: String,
}

impl Corpus {
    fn make(count: usize) -> Self {
        let root = fixtures::temp_root("memory-pages");
        let clock = Clock::fixed(NOW, Zone::named("UTC").unwrap());
        let store = TimelineStore::open(&root, "candid/test", true, clock).unwrap();
        let owner = store
            .internal_client("SYNTHETIC owner", &ClientScope::unbounded())
            .unwrap();
        let source_for = |label| {
            let source = store
                .register_source("mail.imap", label, &SourcePolicy::default())
                .unwrap();
            let mut input = IngestEvent::new("synthetic-mail", "mail.message", Some(NOW - 1));
            input.time_basis = "source".into();
            input.payload = json!({"direction":"sent"});
            store
                .ingest(&IngestBatch::events(&source, vec![input]))
                .unwrap();
            let event_id = store.event_id(&source, "synthetic-mail").unwrap().unwrap();
            (
                source,
                Ref {
                    id: event_id.clone(),
                    kind: "mail.message".into(),
                    revision: store.fingerprint_stored(&event_id).unwrap(),
                    span: None,
                },
            )
        };
        let (source, allowed) = source_for("SYNTHETIC granted evidence");
        let (_, withheld) = source_for("SYNTHETIC withheld evidence");
        let external = store
            .register_client(
                "SYNTHETIC external",
                "mcp",
                &ClientScope {
                    sources: vec![source],
                    ..ClientScope::unbounded()
                },
                None,
            )
            .unwrap()
            .client_id;

        // Seed the existing on-disk format directly, including the redacted SQLite body and
        // immutable Markdown file. This isolates read timing from running or scheduling a model.
        fs::create_dir(root.join("memory/versions")).unwrap();
        store
            .db
            .transaction(|| {
                for index in 0..count {
                    let id = format!("K{index:04}");
                    let date =
                        NOW - (index / 2) as i64 * 60_000 - if index < 8 { 0 } else { 2 * DAY };
                    let reference = if matches!(index, 0 | 2) {
                        &withheld
                    } else {
                        &allowed
                    };
                    let inputs = BTreeSet::from([reference.id.clone()]);
                    let claim = Assertion {
                        statement: format!("SYNTHETIC {id}"),
                        refs: vec![reference.clone()],
                    };
                    let audience = if index == 4 {
                        Audience::LocalAi
                    } else {
                        Audience::External
                    };
                    let entry = EntryVersion {
                        entry: EntryDraft {
                            id: id.clone(),
                            question: format!("SYNTHETIC question {id}"),
                            line: claim.clone(),
                            paragraph: vec![claim.clone()],
                            audience,
                        },
                        status: EntryStatus::Preliminary,
                        version: 1,
                        updated_at: date,
                    };
                    let md = entry.markdown(|reference| &reference.id)?;
                    let mut entry = MemoryRecord::Entry(entry);
                    redact_entry_body(&mut entry);
                    let digest = seed_version(&root, &md);
                    store.write_version(
                        "entry",
                        &id,
                        Some(&encode(&entry)?),
                        Some(&digest),
                        audience,
                        &inputs,
                        &BTreeSet::new(),
                    )?;

                    let thread_id = format!("thread:{id}");
                    let thread = MemoryRecord::Thread(WorkThread {
                        id: thread_id.clone(),
                        title: claim.statement.clone(),
                        state: if index == 5 {
                            ThreadState::Closed
                        } else {
                            ThreadState::Active
                        },
                        first_seen: date - 60_000,
                        last_active: date,
                        summary: ThreadSummary {
                            line: claim,
                            paragraph: vec![],
                        },
                        people: vec![],
                        blocks: vec![],
                        pending: vec![],
                        relations: vec![],
                        refs: vec![reference.clone()],
                    });
                    store.write_version(
                        "thread",
                        &thread_id,
                        Some(&encode(&thread)?),
                        None,
                        Audience::External,
                        &inputs,
                        &BTreeSet::new(),
                    )?;

                    let mut note = ChangeNote {
                        id: format!("change:{id}"),
                        at: date,
                        changed: BTreeSet::from([ObjectKey::Entry(id)]),
                        statement: format!("SYNTHETIC change {index:04}"),
                        run_id: "synthetic".into(),
                        undoable: true,
                    };
                    let digest = seed_version(&root, &note.markdown()?);
                    let change_id = note.id.clone();
                    note.statement.clear();
                    let saved = StoredChange {
                        note,
                        revisions: vec![],
                    };
                    store.write_version(
                        "change",
                        &change_id,
                        Some(&encode(&saved)?),
                        Some(&digest),
                        Audience::Owner,
                        &inputs,
                        &BTreeSet::new(),
                    )?;
                }
                Ok(())
            })
            .unwrap();
        Self {
            root,
            store,
            owner,
            external,
        }
    }

    fn call(&self, tool: &str, args: Value) -> Value {
        self.store
            .call_tool(tool, &serde_json::to_vec(&args).unwrap(), &self.external)
            .unwrap_or_else(|err| panic!("{tool}: {err:?}"))
    }

    fn today(&self) -> Value {
        let request = ContextRequest::from_tool("today", json!({"date":"today"})).unwrap();
        self.store
            .context_delivery(&request, &self.owner, &[])
            .unwrap()
    }
}

impl Drop for Corpus {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn seed_version(root: &std::path::Path, markdown: &str) -> String {
    let digest = crate::sha256_hex(markdown);
    let file = VersionFile::try_from(digest.clone()).unwrap();
    fs::write(root.join(file.relative_path()), markdown).unwrap();
    digest
}

fn ids(rows: &Value) -> Vec<&str> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect()
}

fn sample(corpus: &Corpus, count: usize, label: &str, read: impl Fn() -> Value) -> Value {
    let expected = read(); // Warm the filesystem and SQLite statement cache for both versions.
    let mut samples = Vec::new();
    for _ in 0..7 {
        let before = corpus.store.statement_count();
        VERSION_READS.set(0);
        let start = Instant::now();
        let result = read();
        let elapsed = start.elapsed().as_micros();
        let statements = corpus.store.statement_count() - before;
        samples.push((elapsed, statements, VERSION_READS.get()));
        assert_eq!(result, expected);
    }
    samples.sort_unstable();
    let (elapsed, statements, reads) = samples[samples.len() / 2];
    eprintln!(
        "{count} rows per kind / {label}: {statements} SQL, {reads} version reads, {elapsed} µs"
    );
    expected
}

#[test]
fn persisted_memory_selects_the_same_authorized_rows_at_two_scales() {
    for count in [48, 1536] {
        let corpus = Corpus::make(count);
        VERSION_READS.set(0);
        corpus.store.memory_coldstart(&corpus.external, Audience::External).unwrap();
        assert_eq!(VERSION_READS.get(), 1);
        let first = sample(&corpus, count, "about_me first page", || {
            corpus.call("about_me", json!({"limit":2}))
        });
        assert_eq!(ids(&first["items"]), ["K0001", "K0003"]);
        let next = sample(&corpus, count, "about_me continuation", || {
            corpus.call("about_me", json!({"limit":2,"cursor":first["next_cursor"]}))
        });
        assert_eq!(ids(&next["items"]), ["K0005", "K0006"]);
        let single = sample(&corpus, count, "about_me by ID", || {
            corpus.call("about_me", json!({"entries":["K0003"]}))
        });
        assert_eq!(
            single,
            json!({"items":[first["items"][1]],"next_cursor":null})
        );
        let threads = sample(&corpus, count, "work_threads active page", || {
            corpus.call("work_threads", json!({"state":"active","limit":2}))
        });
        assert_eq!(ids(&threads["items"]), ["thread:K0001", "thread:K0003"]);
        let today = sample(&corpus, count, "today", || corpus.today());
        assert_eq!(
            ids(&today["threads"]),
            (0..8)
                .map(|index| format!("thread:K{index:04}"))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            ids(&today["changes"]),
            [
                "change:K0006",
                "change:K0007",
                "change:K0004",
                "change:K0005",
                "change:K0002",
                "change:K0003",
                "change:K0000",
                "change:K0001"
            ]
        );
        assert_eq!(today["now"]["thread"]["id"], "thread:K0001");
    }
}

#[test]
fn a_byte_limited_page_resumes_at_the_last_returned_row_and_skips_hidden_batches() {
    let corpus = Corpus::make(48);
    corpus.store.db.execute(
        "UPDATE memory_heads SET audience='self' WHERE kind='entry' AND id BETWEEN 'K0005' AND 'K0024'",
        &[],
    ).unwrap();

    let one = corpus.call("about_me", json!({"level":"evidence","limit":1}));
    let (client, revoked) = corpus.store.load_client(&corpus.external).unwrap().unwrap();
    assert!(!revoked);
    let max_result_bytes = crate::query::core::encoded_len(&one) as i64;
    corpus
        .store
        .update_scope(
            &corpus.external,
            &ClientScope {
                max_result_bytes,
                ..client.scope
            },
        )
        .unwrap();

    let mut req = json!({"level":"evidence","limit":2});
    for expected in ["K0001", "K0003", "K0025", "K0026"] {
        let page = corpus.call("about_me", req.clone());
        assert_eq!(ids(&page["items"]), [expected]);
        assert!(page["next_cursor"].is_string());
        req["cursor"] = page["next_cursor"].clone();
    }
    for entries in [json!([]), json!(["K0000", "K0002", "K9999"])] {
        assert_eq!(
            corpus.call("about_me", json!({"entries":entries})),
            json!({"items":[],"next_cursor":null})
        );
    }
}

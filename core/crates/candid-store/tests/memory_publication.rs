//! Synthetic protocol fixture. Its key/value rows stand in for the future timeline tables.
//! The transaction, immutable files, recovery, and concurrent VACUUM INTO are real.

use candid_store::fixtures::temp_root;
use candid_store::memory_publication::{
    publish, recover, MemoryManifest, MemorySnapshot, VersionFile,
};
use candid_store::memory_rules::{ChangeNote, FinishMemoryRun, ObjectKey};
use candid_store::{Result, TimelineError};
use rusqlite::Connection;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

struct Library(PathBuf);

impl Library {
    fn new() -> Self {
        let root = temp_root("memory-publication");
        fs::create_dir(&root).unwrap();
        let conn = Connection::open(root.join("fixture.sqlite")).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE fixture (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;",
        )
        .unwrap();
        Self(root)
    }

    fn connect(&self) -> Connection {
        Connection::open(self.0.join("fixture.sqlite")).unwrap()
    }

    fn recover(&self) -> Result<()> {
        recover(&self.0, || get(&self.connect(), "manifest"))
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn get<T: DeserializeOwned + Default>(db: &Connection, key: &str) -> Result<T> {
    let result = db.query_row("SELECT value FROM fixture WHERE key=?", [key], |r| {
        r.get::<_, String>(0)
    });
    match result {
        Ok(value) => Ok(serde_json::from_str(&value)?),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(T::default()),
        Err(error) => Err(error.into()),
    }
}

fn put(db: &Connection, key: &str, value: &impl Serialize) -> Result<()> {
    db.execute(
        "INSERT INTO fixture VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        (key, serde_json::to_string(value)?),
    )?;
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Receipt {
    request_key: String,
    watermark: i64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Fault {
    None,
    FilesPrepared,
    BeforeCommit,
    LostReceipt,
}

const OLD: &str = "SYNTHETIC original [ref: obs:1]\n";
const NEW: &str = "SYNTHETIC update [ref: obs:2]\n";
const COMMENTS: &str = "SYNTHETIC notes changed [ref: obs:2]";

fn finish(
    library: &Library,
    run_id: &str,
    attempt: i64,
    document: Option<&str>,
    fault: Fault,
    before_commit: impl FnOnce(),
) -> Result<Receipt> {
    let db = library.connect();
    let request = FinishMemoryRun {
        run_id: run_id.into(),
        attempt,
        change_note: document.map(|_| COMMENTS.to_string()),
    };
    let request_key = request.request_key()?;
    let receipt = publish(&library.0, &db, |tx, files| {
        if let Some(receipt) = get::<Option<Receipt>>(tx, run_id)? {
            return if receipt.request_key == request_key {
                Ok(receipt)
            } else {
                Err(TimelineError::Denied("conflicting_completion".into()))
            };
        }
        if let Some(reason) = get::<Option<String>>(tx, "stop_reason")? {
            return Err(TimelineError::Denied(reason));
        }
        let current: i64 = get(tx, "watermark")?;
        if get::<bool>(tx, "pinned")? || get::<i64>(tx, "attempt")? != attempt {
            return Err(TimelineError::Denied("stale_attempt".into()));
        }
        let mut manifest: MemoryManifest = get(tx, "manifest")?;
        let watermark = current + 1;
        let changed = if document.is_some() {
            BTreeSet::from([
                ObjectKey::Entry("A2".into()),
                ObjectKey::Thread("thread:fixture".into()),
            ])
        } else {
            BTreeSet::new()
        };
        let note = request.note_for(&changed)?;
        if let (Some(document), Some(statement)) = (document, note) {
            let entry = files.stage(document)?;
            let change_note = ChangeNote {
                // The fixture intentionally deduplicates identical note bytes between runs.
                id: "change:fixture".into(),
                at: 100,
                changed,
                statement: statement.into(),
                run_id: "run:fixture".into(),
                undoable: true,
            };
            let change = files.stage(&change_note.markdown()?)?;
            if fault == Fault::FilesPrepared {
                return Err(TimelineError::SimulatedCrash);
            }
            if let Some(previous) = manifest.entries.insert("A2".into(), entry) {
                manifest.history.insert(previous);
            }
            manifest.changes.insert(format!("change:{run_id}"), change);
            put(tx, "manifest", &manifest)?;
            put(tx, "thread_revision", &watermark)?;
            put(tx, "observation_revision", &watermark)?;
        }
        put(tx, "watermark", &watermark)?;
        let receipt = Receipt {
            request_key,
            watermark,
        };
        put(tx, run_id, &Some(&receipt))?;
        before_commit();
        if fault == Fault::BeforeCommit {
            return Err(TimelineError::SimulatedCrash);
        }
        Ok(receipt)
    });
    if fault == Fault::LostReceipt && receipt.is_ok() {
        return Err(TimelineError::SimulatedCrash);
    }
    receipt
}

fn state(db: &Connection) -> (i64, i64, i64) {
    (
        get(db, "watermark").unwrap(),
        get(db, "thread_revision").unwrap(),
        get(db, "observation_revision").unwrap(),
    )
}

fn memory_file_count(root: &Path) -> usize {
    fs::read_dir(root.join("memory/versions")).unwrap().count()
}

#[test]
fn unpublished_files_and_uncommitted_rows_leave_the_old_generation_visible() {
    for fault in [Fault::FilesPrepared, Fault::BeforeCommit] {
        let library = Library::new();
        finish(&library, "first", 0, Some(OLD), Fault::None, || {}).unwrap();
        library.recover().unwrap();
        let db = library.connect();
        let before: MemoryManifest = get(&db, "manifest").unwrap();
        let see_old = || {
            assert_eq!(get::<MemoryManifest>(&db, "manifest").unwrap(), before);
            assert_eq!(state(&db), (1, 1, 1));
            assert!(get::<Option<Receipt>>(&db, "second").unwrap().is_none());
        };
        assert_eq!(
            finish(&library, "second", 0, Some(NEW), fault, see_old),
            Err(TimelineError::SimulatedCrash)
        );
        see_old();
        assert_eq!(memory_file_count(&library.0), 3);
        let view = library.0.join("memory/entries/A2.md");
        assert_eq!(fs::read_to_string(&view).unwrap(), OLD);
        library.recover().unwrap();
        assert_eq!(memory_file_count(&library.0), 2);
        assert_eq!(fs::read_to_string(view).unwrap(), OLD);
    }
}

#[test]
fn lost_receipt_replays_the_committed_attempt_and_no_change_only_moves_the_watermark() {
    let library = Library::new();
    assert_eq!(
        finish(&library, "first", 0, Some(NEW), Fault::LostReceipt, || {}),
        Err(TimelineError::SimulatedCrash)
    );
    let view = library.0.join("memory/entries/A2.md");
    assert!(!view.exists());
    let db = library.connect();
    let manifest: MemoryManifest = get(&db, "manifest").unwrap();
    let reader = MemorySnapshot::open(&library.0).unwrap();
    assert_eq!(
        reader.read(&manifest.entries["A2"]).unwrap(),
        NEW.as_bytes()
    );
    drop(reader);
    library.recover().unwrap();
    assert_eq!(fs::read_to_string(view).unwrap(), NEW);

    let replay = finish(&library, "first", 0, Some(NEW), Fault::None, || {
        panic!("applied twice")
    })
    .unwrap();
    assert_eq!(replay.watermark, 1);
    assert_eq!(state(&db), (1, 1, 1));
    assert!(finish(&library, "first", 0, None, Fault::None, || {}).is_err());

    finish(&library, "unchanged", 0, None, Fault::None, || {}).unwrap();
    assert_eq!(state(&db), (2, 1, 1));
    assert_eq!(get::<MemoryManifest>(&db, "manifest").unwrap(), manifest);
    assert_eq!(memory_file_count(&library.0), 2);
}

#[test]
fn cancellation_revocation_and_user_pin_prevent_a_late_attempt_from_publishing() {
    for reason in ["cancelled", "source_revoked", "pinned", "superseded"] {
        let library = Library::new();
        finish(&library, "first", 0, Some(OLD), Fault::None, || {}).unwrap();
        let db = library.connect();
        let manifest: MemoryManifest = get(&db, "manifest").unwrap();
        // Usage has already been charged, independently of whether a publication succeeds.
        put(&db, "usage", &17).unwrap();
        match reason {
            "pinned" => put(&db, "pinned", &true),
            "superseded" => put(&db, "attempt", &1),
            _ => put(&db, "stop_reason", &Some(reason)),
        }
        .unwrap();
        let expected = if matches!(reason, "pinned" | "superseded") {
            "stale_attempt"
        } else {
            reason
        };
        assert_eq!(
            finish(&library, "late", 0, Some(NEW), Fault::None, || panic!(
                "accepted late write"
            )),
            Err(TimelineError::Denied(expected.into()))
        );
        assert_eq!(get::<MemoryManifest>(&db, "manifest").unwrap(), manifest);
        assert_eq!(state(&db), (1, 1, 1));
        assert_eq!(get::<i64>(&db, "usage").unwrap(), 17);
        assert!(get::<Option<Receipt>>(&db, "late").unwrap().is_none());
        assert_eq!(memory_file_count(&library.0), 2);
    }
}

#[test]
fn a_backup_copies_its_own_manifest_while_publication_advances_and_recovery_waits() {
    let library = Library::new();
    finish(&library, "first", 0, Some(OLD), Fault::None, || {}).unwrap();
    library.recover().unwrap();

    let archive = Library::new();
    let archive_db = archive.0.join("archive.sqlite");
    let pin = MemorySnapshot::open(&library.0).unwrap();
    library
        .connect()
        .execute("VACUUM INTO ?1", [archive_db.to_str().unwrap()])
        .unwrap();
    let exported = Connection::open(archive_db).unwrap();
    let exported_manifest: MemoryManifest = get(&exported, "manifest").unwrap();

    finish(&library, "second", 0, Some(NEW), Fault::None, || {}).unwrap();
    let live = library.connect();
    let mut live_manifest: MemoryManifest = get(&live, "manifest").unwrap();
    live_manifest.history.clear();
    live_manifest.changes.remove("change:first");
    put(&live, "manifest", &live_manifest).unwrap();
    assert_eq!(state(&live), (2, 2, 2));

    std::thread::scope(|scope| {
        let (started_tx, started_rx) = mpsc::channel();
        let (loaded_tx, loaded_rx) = mpsc::channel();
        let source = &library;
        let worker = scope.spawn(move || {
            started_tx.send(()).unwrap();
            recover(&source.0, || {
                loaded_tx.send(()).unwrap();
                get(&source.connect(), "manifest")
            })
        });
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            loaded_rx.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        for version in exported_manifest.versions() {
            let path = archive.0.join(version.relative_path());
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, pin.read(version).unwrap()).unwrap();
        }
        drop(pin);
        loaded_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        worker.join().unwrap().unwrap();
    });

    assert_eq!(state(&exported), (1, 1, 1));
    assert_eq!(
        get::<MemoryManifest>(&exported, "manifest").unwrap(),
        exported_manifest
    );
    recover(&archive.0, || get(&exported, "manifest")).unwrap();
    assert_eq!(
        fs::read_to_string(archive.0.join("memory/entries/A2.md")).unwrap(),
        OLD
    );
    assert_eq!(
        fs::read_to_string(library.0.join("memory/entries/A2.md")).unwrap(),
        NEW
    );
    assert!(!library
        .0
        .join(exported_manifest.entries["A2"].relative_path())
        .exists());
    assert!(!library.0.join("memory/changes/change:first.md").exists());
}

#[test]
fn recovery_rejects_missing_or_corrupt_manifest_files_before_changing_projections() {
    let library = Library::new();
    finish(&library, "first", 0, Some(OLD), Fault::None, || {}).unwrap();
    library.recover().unwrap();
    finish(&library, "second", 0, Some(NEW), Fault::None, || {}).unwrap();
    let manifest: MemoryManifest = get(&library.connect(), "manifest").unwrap();
    let committed = library.0.join(manifest.entries["A2"].relative_path());
    let view = library.0.join("memory/entries/A2.md");

    fs::write(&committed, b"SYNTHETIC corrupted").unwrap();
    assert!(matches!(
        library.recover(),
        Err(TimelineError::Integrity(_))
    ));
    assert_eq!(fs::read_to_string(&view).unwrap(), OLD);
    fs::remove_file(committed).unwrap();
    assert!(library.recover().is_err());
    assert_eq!(fs::read_to_string(view).unwrap(), OLD);
    assert!(serde_json::from_str::<VersionFile>(r#""../../outside""#).is_err());
}

#[test]
fn empty_manifest_recovers_without_synthesizing_documents() {
    let library = Library::new();
    library.recover().unwrap();
    for directory in ["entries", "changes", "versions"] {
        assert!(!library.0.join("memory").join(directory).exists());
    }
}

#[test]
fn process_exit_before_and_after_commit_recovers_the_selected_generation() {
    const ROOT: &str = "CANDID_SYNTHETIC_MEMORY_CRASH_ROOT";
    const POINT: &str = "CANDID_SYNTHETIC_MEMORY_CRASH_POINT";
    const EXIT: i32 = 73;
    if let Some(root) = std::env::var_os(ROOT) {
        let root = PathBuf::from(root);
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        assert!(root
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("timeline-store-synthetic-memory-publication-")));
        assert!(root.join("fixture.sqlite").is_file());
        // The parent owns cleanup, including when a child assertion fails.
        let library = std::mem::ManuallyDrop::new(Library(root));
        let point = std::env::var(POINT).unwrap();
        finish(&library, "second", 0, Some(NEW), Fault::None, || {
            if point == "before" {
                std::process::exit(EXIT);
            }
        })
        .unwrap();
        assert_eq!(point, "after");
        std::process::exit(EXIT);
    }

    for (point, watermark, markdown) in [("before", 1, OLD), ("after", 2, NEW)] {
        let library = Library::new();
        finish(&library, "first", 0, Some(OLD), Fault::None, || {}).unwrap();
        library.recover().unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "process_exit_before_and_after_commit_recovers_the_selected_generation",
            ])
            .env(ROOT, &library.0)
            .env(POINT, point)
            .output()
            .unwrap();
        assert_eq!(
            child.status.code(),
            Some(EXIT),
            "{}",
            String::from_utf8_lossy(&child.stderr)
        );
        assert_eq!(state(&library.connect()), (watermark, watermark, watermark));
        library.recover().unwrap();
        assert_eq!(
            fs::read_to_string(library.0.join("memory/entries/A2.md")).unwrap(),
            markdown
        );
        assert_eq!(
            memory_file_count(&library.0),
            if point == "before" { 2 } else { 3 }
        );
    }
}

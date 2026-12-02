//! `candid fresh-start`: dry run, archive and new library, refusal while a core holds the library, and `--undo`,
//! on a synthetic library in a temporary support directory (every call passes `--support`).
use candid_store::fixtures;
use candid_store::TimelineStore;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn candid(args: &[&str], support: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_candid")).args(args).arg("--support").arg(support).arg("--json").output().unwrap()
}

fn last(out: &Output) -> Value {
    let line = String::from_utf8_lossy(&out.stdout).lines().last().unwrap_or("").to_string();
    serde_json::from_str(&line).unwrap_or(Value::Null)
}

fn library() -> PathBuf {
    let support = std::env::temp_dir().join(format!("candid-fresh-{}", candid_store::uuid_v4()));
    let mut store = TimelineStore::open(support.join("timeline"), "test", true, fixtures::test_clock()).unwrap();
    fixtures::load_world(&store, &fixtures::fixture_path("world.json")).unwrap();
    store.close();
    support
}

fn events(root: &Path) -> i64 {
    let db = candid_store::fresh_start::open_archive(root).unwrap();
    db.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0)).unwrap()
}

#[test]
fn fresh_start_archives_read_only_builds_a_new_library_and_undo_swaps_back() {
    let support = library();
    let before = events(&support.join("timeline"));

    let plan = last(&candid(&["fresh-start", "--dry-run", "--days", "3"], &support));
    assert_eq!(plan["ok"], true, "{plan}");
    assert_eq!(plan["days"], 3);
    assert!(plan["estimate"]["calls"].is_number());
    assert_eq!(events(&support.join("timeline")), before, "a dry run changes nothing");

    // A core holding the library makes the command refuse without touching anything.
    let held = TimelineStore::open(support.join("timeline"), "test", false, fixtures::test_clock()).unwrap();
    let refused = candid(&["fresh-start"], &support);
    assert!(!refused.status.success());
    drop(held);
    assert!(fs::read_dir(&support).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains("archive")));

    let done = candid(&["fresh-start", "--days", "3"], &support);
    let result = last(&done);
    assert_eq!(result["ok"], true, "{}", String::from_utf8_lossy(&done.stderr));
    let archive = PathBuf::from(result["archive"].as_str().unwrap());
    assert_eq!(archive.parent(), Some(support.as_path()), "the archive sits next to the library, nothing copied");
    assert_eq!(events(&archive), before, "the archive is the old library, whole");
    assert!(archive.join(candid_store::fresh_start::ARCHIVE_MARKER).is_file());
    assert!(fs::metadata(archive.join("timeline.sqlite")).unwrap().permissions().readonly());
    assert!(TimelineStore::open(&archive, "test", false, fixtures::test_clock()).is_err(), "an archive is never opened as a library");
    let fresh = TimelineStore::open(support.join("timeline"), "test", false, fixtures::test_clock()).unwrap();
    assert!(fresh.fresh_start_archive().unwrap().is_some());
    drop(fresh);

    let undone = last(&candid(&["fresh-start", "--undo"], &support));
    assert_eq!(undone["ok"], true, "{undone}");
    assert!(!archive.exists());
    assert_eq!(events(&support.join("timeline")), before, "undo brings the old library back as it was");
    assert!(PathBuf::from(undone["set_aside"].as_str().unwrap()).join("timeline.sqlite").is_file(), "the new library is kept aside");
    let reopened = TimelineStore::open(support.join("timeline"), "test", false, fixtures::test_clock()).unwrap();
    assert!(reopened.fresh_start_archive().unwrap().is_none());
    drop(reopened);
    let _ = fs::remove_dir_all(&support);
}

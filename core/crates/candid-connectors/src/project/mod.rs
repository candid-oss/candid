//! Consent, scoped scans and on-demand reads for project folders.
mod cards;
mod files;

use self::cards::Card;
use self::files::{Folder, Identity, Stamp, allowed, ignored_name, valid_relative, within};
use crate::{Failure, Shared, lock};
use candid_store::{
    ConnectorSource, IngestBatch, IngestCursor, IngestEvent, SourcePolicy, TimelineStore,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const KIND: &str = "project.folder";
pub const JOB_KIND: &str = "connector.project_scan";
const EVENT: &str = "project.file_change";
const STREAM: &str = "project.inventory/1";
const MAX_READ_BYTES: u64 = 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Options {
    path: PathBuf,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    git_email: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Consent {
    #[serde(flatten)]
    options: Options,
    root_identity: Identity,
    generation: String,
}

#[derive(Default, Deserialize, Serialize, PartialEq, Eq)]
struct Inventory {
    generation: String,
    files: BTreeMap<String, Stamp>,
    repos: BTreeSet<String>,
    cards: Vec<Card>,
}

fn failure(code: &'static str) -> Failure {
    let status = match code {
        "invalid_project_config" | "invalid_project_path" | "invalid_project_paths" => 400,
        "project_file_unavailable" => 404,
        "project_file_too_large" => 413,
        "project_format_unsupported" => 415,
        _ => 409,
    };
    Failure::new(status, code)
}

fn source(store: &TimelineStore, id: &str) -> Result<ConnectorSource, Failure> {
    store
        .connector_source(id)?
        .filter(|s| s.kind == KIND)
        .ok_or_else(|| Failure::new(404, "unknown_source"))
}

fn writable(src: &ConnectorSource) -> Result<(), Failure> {
    match src.status.as_str() {
        "active" | "error" => Ok(()),
        _ => Err(Failure::new(409, "source_not_writable")),
    }
}

fn consent(src: &ConnectorSource) -> Result<Consent, Failure> {
    serde_json::from_value(src.config.clone()).map_err(|_| failure("invalid_project_config"))
}

fn open(consent: &Consent) -> Result<Folder, Failure> {
    let folder = Folder::open(&consent.options.path).map_err(failure)?;
    if folder.identity != consent.root_identity {
        return Err(failure("project_folder_replaced"));
    }
    Ok(folder)
}

fn options(value: &Value, store_root: &Path) -> Result<Options, Failure> {
    let mut options: Options =
        serde_json::from_value(value.clone()).map_err(|_| failure("invalid_project_config"))?;
    if !options.path.is_absolute() || options.path.as_os_str().len() > 4096 {
        return Err(failure("invalid_project_path"));
    }
    let chosen =
        std::fs::symlink_metadata(&options.path).map_err(|_| failure("project_folder_missing"))?;
    if !chosen.is_dir() || chosen.file_type().is_symlink() {
        return Err(failure("invalid_project_path"));
    }
    options.path = options
        .path
        .canonicalize()
        .map_err(|_| failure("project_folder_missing"))?;
    let mut components = options.path.components().skip(1);
    let first = components
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .ok_or_else(|| failure("invalid_project_path"))?;
    if matches!(
        first,
        "etc" | "usr" | "bin" | "sbin" | "dev" | "proc" | "sys"
    ) || ["private", "var", "Volumes", "Users"].contains(&first)
        && components.clone().next().is_none()
        || options
            .path
            .iter()
            .skip(1)
            .any(|p| p.to_str().is_none_or(ignored_name))
    {
        return Err(failure("invalid_project_path"));
    }
    let store_root = store_root
        .canonicalize()
        .unwrap_or_else(|_| store_root.to_owned());
    if options.path.starts_with(&store_root) {
        return Err(failure("invalid_project_path"));
    }
    if options.exclude.len() > 128
        || options.exclude.iter().any(|p| !valid_relative(p))
        || options.git_email.as_ref().is_some_and(|s| {
            s.len() > 254 || !s.contains('@') || s.chars().any(char::is_whitespace)
        })
    {
        return Err(failure("invalid_project_config"));
    }
    if let Ok(relative) = store_root.strip_prefix(&options.path) {
        if let Some(path) = relative.to_str() {
            options.exclude.push(path.to_string());
        }
    }
    options.exclude = options
        .exclude
        .into_iter()
        .map(|s| s.to_lowercase())
        .collect();
    options.exclude.sort_unstable();
    options.exclude.dedup();
    Ok(options)
}

// Preview receipts live only in this core process. They bind the selection to the store, options and directory
// identity. Storage is bounded and a core restart simply asks the user to preview again.
struct Receipt {
    store_id: String,
    consent: Consent,
}

static PREVIEWS: Mutex<VecDeque<Receipt>> = Mutex::new(VecDeque::new());

pub(super) fn dry_run(store: &Shared, config: &Value) -> Result<Value, Failure> {
    let (root, store_id) = {
        let s = lock(store);
        (s.root.clone(), s.identity.store_id.clone())
    };
    let options = options(config, &root)?;
    let folder = Folder::open(&options.path).map_err(failure)?;
    let scan = folder
        .scan(&[String::new()], &options.exclude)
        .map_err(failure)?;
    let (projects, documents) = cards::counts(&scan.files, &scan.repos);
    let mut nonce = [0u8; 16];
    getrandom::getrandom(&mut nonce).map_err(|_| Failure::new(500, "project_preview_receipt"))?;
    let generation = nonce.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let receipt = Receipt {
        store_id,
        consent: Consent {
            options,
            root_identity: folder.identity,
            generation: generation.clone(),
        },
    };
    let mut previews = PREVIEWS.lock().unwrap_or_else(|p| p.into_inner());
    if previews.len() >= 64 {
        previews.pop_front();
    }
    previews.push_back(receipt);
    Ok(
        json!({"kind": KIND, "result": {"projects": projects, "documents": documents, "files": scan.files.len(),
        "confirmation": generation}}),
    )
}

fn confirmed(store: &Shared, v: &Value) -> Result<(Consent, String), Failure> {
    let confirmation = v["confirmation"]
        .as_str()
        .ok_or_else(|| failure("project_preview_required"))?;
    let (root, store_id) = {
        let s = lock(store);
        (s.root.clone(), s.identity.store_id.clone())
    };
    let options = options(&v["config"], &root)?;
    let consent = PREVIEWS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .find(|receipt| receipt.store_id == store_id && receipt.consent.generation == confirmation)
        .map(|receipt| receipt.consent.clone())
        .filter(|c| c.options == options)
        .ok_or_else(|| failure("project_preview_required"))?;
    open(&consent)?;
    Ok((consent, store_id))
}

fn consume(consent: &Consent, store_id: &str) -> Result<(), Failure> {
    let mut previews = PREVIEWS.lock().unwrap_or_else(|p| p.into_inner());
    let index = previews
        .iter()
        .position(|r| r.store_id == store_id && r.consent.generation == consent.generation)
        .ok_or_else(|| failure("project_preview_required"))?;
    previews.remove(index);
    Ok(())
}

pub(super) fn authorize(store: &Shared, v: &Value) -> Result<Value, Failure> {
    let (consent, store_id) = confirmed(store, v)?;
    let config = serde_json::to_value(&consent).unwrap();
    let dir_name = consent
        .options
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("项目文件夹");
    let name = v["display_name"].as_str().unwrap_or(dir_name);
    let s = lock(store);
    let sources = s.connector_sources(&[KIND])?;
    let existing = sources
        .iter()
        .find(|src| src.config["path"] == config["path"]);
    for other in sources.iter().filter(|other| other.status != "revoked") {
        if let Some(path) = other.config["path"].as_str() {
            if Path::new(path).starts_with(&consent.options.path)
                || consent.options.path.starts_with(path)
            {
                return Err(failure(if config["path"] == path {
                    "already_authorized"
                } else {
                    "project_scope_overlaps"
                }));
            }
        }
    }
    consume(&consent, &store_id)?;
    let id = if let Some(src) = existing {
        s.set_source_config(&src.source_id, &config, Some(name))?;
        s.set_source_status(&src.source_id, "active", None)?;
        src.source_id.clone()
    } else {
        let policy = SourcePolicy {
            store_text: false,
            agent_visible: false,
            ..Default::default()
        };
        s.register_source_with(KIND, name, &policy, None, None, None, &config, None)?
    };
    Ok(json!({"source_id": id, "probe": {"ok": true}}))
}

pub(super) fn update(store: &Shared, id: &str, v: &Value) -> Result<Value, Failure> {
    let (consent, store_id) = confirmed(store, v)?;
    let s = lock(store);
    let src = source(&s, id)?;
    writable(&src)?;
    let old = serde_json::from_value::<Consent>(src.config)
        .map_err(|_| failure("invalid_project_config"))?;
    if old.options.path != consent.options.path || old.root_identity != consent.root_identity {
        return Err(failure("project_new_folder_requires_authorization"));
    }
    consume(&consent, &store_id)?;
    s.set_source_config(
        id,
        &serde_json::to_value(&consent).unwrap(),
        v["display_name"].as_str(),
    )?;
    Ok(json!({"saved": true, "rescan": true}))
}

fn source_id(v: &Value) -> Result<&str, Failure> {
    v["source_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Failure::new(400, "source_id"))
}

fn inventory(store: &TimelineStore, id: &str) -> Result<Inventory, Failure> {
    store
        .cursor(id, STREAM)?
        .filter(|raw| !raw.is_empty())
        .map_or_else(
            || Ok(Inventory::default()),
            |raw| {
                serde_json::from_str(&raw)
                    .map_err(|_| Failure::new(500, "invalid_project_inventory"))
            },
        )
}

fn dirty_paths(v: &Value, consent: &Consent) -> Result<(Vec<String>, BTreeSet<String>), Failure> {
    let Some(value) = v.get("paths") else {
        return Ok((vec![String::new()], BTreeSet::new()));
    };
    let paths = value
        .as_array()
        .filter(|p| p.len() <= 4096)
        .ok_or_else(|| failure("invalid_project_paths"))?;
    let mut dirty = BTreeSet::new();
    let mut git = BTreeSet::new();
    for path in paths {
        let path = path
            .as_str()
            .ok_or_else(|| failure("invalid_project_paths"))?;
        let relative = Path::new(path)
            .strip_prefix(&consent.options.path)
            .map_err(|_| failure("invalid_project_paths"))?;
        let relative = relative
            .to_str()
            .ok_or_else(|| failure("invalid_project_paths"))?;
        if relative.is_empty() {
            return Ok((vec![String::new()], BTreeSet::new()));
        }
        if !valid_relative(relative) {
            return Err(failure("invalid_project_paths"));
        }
        if let Some((project, _)) = relative.split_once("/.git/") {
            if allowed(project, &consent.options.exclude) {
                git.insert(project.into());
            }
        } else if relative == ".git" || relative.starts_with(".git/") {
            git.insert(String::new());
        } else if let Some(project) = relative.strip_suffix("/.git") {
            if allowed(project, &consent.options.exclude) {
                git.insert(project.into());
            }
        } else if allowed(relative, &consent.options.exclude) {
            dirty.insert(relative.to_string());
        }
    }
    let mut reduced = Vec::<String>::new();
    for path in dirty {
        if !std::iter::successors(Some(files::split(&path).0), |p| {
            (!p.is_empty()).then(|| files::split(p).0)
        })
        .any(|p| reduced.binary_search_by(|s| s.as_str().cmp(p)).is_ok())
        {
            reduced.push(path);
        }
    }
    Ok((reduced, git))
}

fn evidence(
    path: &str,
    stamp: &Stamp,
    previous: Option<&Stamp>,
    root_identity: Identity,
) -> IngestEvent {
    let operation = if previous.is_some() {
        "modified"
    } else {
        "appeared"
    };
    let stamp_json = serde_json::to_vec(&(path, stamp, operation)).unwrap();
    let key = format!("file:{:x}", Sha256::digest(stamp_json));
    let mut event = IngestEvent::new(&key, EVENT, Some(stamp.modified_ms));
    event.title = Some(files::split(path).1.to_string());
    event.time_basis = "source".into();
    event.actor = "unknown".into();
    event.sensitivity = "sensitive".into();
    event.payload =
        json!({"relative_path": path, "operation": operation, "root_identity": root_identity});
    event
}

// Only one scan runs at a time. A revoke or reconfiguration can proceed while the filesystem is being read;
// the second consent check prevents that old scan from writing results later.
static SCAN: Mutex<()> = Mutex::new(());

pub(super) fn sync(store: &Shared, v: &Value) -> Result<Value, Failure> {
    let id = source_id(v)?;
    let _scan = SCAN.lock().unwrap_or_else(|p| p.into_inner());
    let (consent, old) = {
        let s = lock(store);
        let src = source(&s, id)?;
        writable(&src)?;
        let cost = candid_store::job_priority::job_cost(JOB_KIND);
        if let Err(err) = s.power_allows(cost, v["manual"] == true) {
            if matches!(err, candid_store::TimelineError::Denied(_)) {
                return Ok(json!({"source_id": id, "state": "waiting", "reason": err.code()}));
            }
            return Err(err.into());
        }
        (consent(&src)?, inventory(&s, id)?)
    };
    let result = collect(&consent, &old, v);
    let s = lock(store);
    let current = source(&s, id)?;
    writable(&current)?;
    if self::consent(&current)? != consent {
        return Err(failure("project_scope_changed"));
    }
    let (next, events) = match result {
        Ok(collected) => collected,
        Err(err) => {
            s.note_source_error(id, Some(&err.code))?;
            return Err(err);
        }
    };
    open(&consent)?;
    let mut inserted = 0;
    let changed = next != old;
    if changed {
        let batch = IngestBatch {
            source_id: id.into(),
            cursor_after: Some(IngestCursor::new(
                STREAM,
                &serde_json::to_string(&next).unwrap(),
            )),
            events,
            ..Default::default()
        };
        inserted = s.ingest(&batch)?.inserted;
    }
    let recovered = s.note_source_error(id, None)?;
    Ok(
        json!({"source_id": id, "state": "synced", "inserted": inserted, "changed": changed || recovered,
        "files": next.files.len(), "projects": next.cards.len(),
        "documents": next.cards.iter().map(|c| c.document_count).sum::<usize>()}),
    )
}

fn collect(
    consent: &Consent,
    old: &Inventory,
    v: &Value,
) -> Result<(Inventory, Vec<IngestEvent>), Failure> {
    let (mut paths, mut git) = dirty_paths(v, consent)?;
    let first = old.generation != consent.generation;
    if first {
        paths = vec![String::new()];
    }
    let full = paths.first().is_some_and(String::is_empty);
    let folder = open(consent)?;
    let scan = folder
        .scan(&paths, &consent.options.exclude)
        .map_err(failure)?;
    let mut files = if full {
        BTreeMap::new()
    } else {
        old.files.clone()
    };
    let mut repos = if full {
        BTreeSet::new()
    } else {
        old.repos.clone()
    };
    for path in &paths {
        if !path.is_empty() {
            files.remove(path);
            let prefix = format!("{path}/");
            let removed = files
                .range(prefix.clone()..)
                .take_while(|(p, _)| p.starts_with(&prefix))
                .map(|(p, _)| p.clone())
                .collect::<Vec<_>>();
            for path in removed {
                files.remove(&path);
            }
            repos.retain(|r| !within(r, path));
        }
    }
    let mut events = Vec::new();
    if !first {
        for (path, stamp) in &scan.files {
            let prior = old.files.get(path);
            if prior.is_none_or(|p| {
                p.modified_ms != stamp.modified_ms || p.changed_content_since(stamp)
            }) {
                events.push(evidence(path, stamp, prior, consent.root_identity));
            }
        }
    }
    files.extend(scan.files);
    git.extend(
        scan.repos
            .iter()
            .filter(|path| full || !old.repos.contains(*path))
            .cloned(),
    );
    repos.extend(scan.repos);
    for path in &git {
        let git_path = files::join(path, ".git");
        if !files::excluded(&git_path, &consent.options.exclude) && folder.is_repository(path) {
            repos.insert(path.clone());
        } else {
            repos.remove(path);
        }
    }
    let previous_cards = if first { &[] } else { old.cards.as_slice() };
    let cards = cards::build(
        &folder,
        &files,
        &repos,
        &old.files,
        previous_cards,
        &git,
        consent.options.git_email.as_deref(),
        &consent.options.exclude,
    );
    Ok((
        Inventory {
            generation: consent.generation.clone(),
            files,
            repos,
            cards,
        },
        events,
    ))
}

pub(super) fn catalog(store: &Shared, v: &Value) -> Result<Value, Failure> {
    let id = source_id(v)?;
    let s = lock(store);
    let src = source(&s, id)?;
    writable(&src)?;
    let inventory = inventory(&s, id)?;
    if inventory.generation != consent(&src)?.generation {
        return Ok(
            json!({"source_id": id, "ready": false, "projects": [], "files": 0, "documents": 0}),
        );
    }
    Ok(
        json!({"source_id": id, "ready": true, "projects": inventory.cards, "files": inventory.files.len(),
        "documents": inventory.cards.iter().map(|c| c.document_count).sum::<usize>()}),
    )
}

pub(super) fn read(store: &Shared, v: &Value) -> Result<Value, Failure> {
    let event_id = v["event_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Failure::new(400, "event_id"))?;
    let (id, path, consent) = {
        let s = lock(store);
        let (id, path) = s
            .project_file_reference(event_id)?
            .ok_or_else(|| failure("project_file_unavailable"))?;
        let src = source(&s, &id)?;
        writable(&src)?;
        (id, path, consent(&src)?)
    };
    if !allowed(&path, &consent.options.exclude) {
        return Err(failure("project_file_unavailable"));
    }
    let folder = open(&consent)?;
    let file = folder
        .open_file(&path)
        .map_err(failure)?
        .ok_or_else(|| failure("project_file_unavailable"))?;
    let mut data = Vec::new();
    file.take(MAX_READ_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| failure("project_read_failed"))?;
    if data.len() as u64 > MAX_READ_BYTES {
        return Err(failure("project_file_too_large"));
    }
    let content = files::text(data).ok_or_else(|| failure("project_format_unsupported"))?;
    let s = lock(store);
    let current = source(&s, &id)?;
    writable(&current)?;
    if self::consent(&current)? != consent
        || s.project_file_reference(event_id)? != Some((id, path.clone()))
    {
        return Err(failure("project_file_unavailable"));
    }
    Ok(json!({"event_id": event_id, "relative_path": path, "content": content}))
}

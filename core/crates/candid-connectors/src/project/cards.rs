use super::files::{Folder, Stamp, excluded, join, split};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const CARD_FILES: usize = 24;
const CARD_BYTES: usize = 8192;
const GIT_LOG_BYTES: u64 = 128 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Card {
    pub(super) path: String,
    pub(super) document_count: usize,
    previews: BTreeMap<String, Preview>,
    commits: Vec<Commit>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Preview {
    kind: String,
    title: String,
    opening: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Commit {
    oid: String,
    timestamp_ms: i64,
    subject: String,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Material {
    Readme,
    Manifest,
    Document,
}

fn material(path: &str) -> Option<Material> {
    let name = split(path).1.to_ascii_lowercase();
    if name == "readme" || name.starts_with("readme.") {
        Some(Material::Readme)
    } else if matches!(
        name.as_str(),
        "cargo.toml"
            | "package.json"
            | "pyproject.toml"
            | "go.mod"
            | "pom.xml"
            | "composer.json"
            | "gemfile"
            | "makefile"
            | "cmakelists.txt"
            | "project.pbxproj"
            | "build.gradle"
            | "build.gradle.kts"
    ) {
        Some(Material::Manifest)
    } else if matches!(
        Path::new(&name).extension().and_then(|s| s.to_str()),
        Some("md" | "markdown" | "rst" | "txt" | "adoc" | "org" | "pdf" | "docx" | "pages")
    ) {
        Some(Material::Document)
    } else {
        None
    }
}

pub(super) fn is_document(path: &str) -> bool {
    matches!(material(path), Some(Material::Readme | Material::Document))
}

fn project_members<'a>(
    files: &'a BTreeMap<String, Stamp>,
    repos: &'a BTreeSet<String>,
) -> BTreeMap<&'a str, Vec<&'a str>> {
    let mut markers: BTreeSet<&str> = repos.iter().map(String::as_str).collect();
    for path in files.keys() {
        let (parent, _) = split(path);
        if material(path) == Some(Material::Manifest)
            || (material(path) == Some(Material::Readme) && !parent.contains('/'))
        {
            markers.insert(parent);
        }
    }
    let mut projects = BTreeMap::<_, Vec<_>>::new();
    for path in files.keys() {
        let mut parent = split(path).0;
        while !parent.is_empty() && !markers.contains(parent) {
            parent = split(parent).0;
        }
        projects.entry(parent).or_default().push(path.as_str());
    }
    projects
}

pub(super) fn counts(files: &BTreeMap<String, Stamp>, repos: &BTreeSet<String>) -> (usize, usize) {
    (
        project_members(files, repos).len(),
        files.keys().filter(|p| is_document(p)).count(),
    )
}

pub(super) fn build(
    folder: &Folder,
    files: &BTreeMap<String, Stamp>,
    repos: &BTreeSet<String>,
    previous_files: &BTreeMap<String, Stamp>,
    previous_cards: &[Card],
    update_git: &BTreeSet<String>,
    email: Option<&str>,
    exclude: &[String],
) -> Vec<Card> {
    let previous: BTreeMap<_, _> = previous_cards
        .iter()
        .map(|c| (c.path.as_str(), c))
        .collect();
    project_members(files, repos)
        .into_iter()
        .map(|(path, entries)| {
            let document_count = entries.iter().filter(|p| is_document(p)).count();
            let mut candidates: Vec<_> = entries
                .into_iter()
                .filter_map(|p| material(p).map(|m| (m, p)))
                .collect();
            candidates.sort_unstable();
            let previous = previous.get(path).copied();
            let previews = candidates
                .into_iter()
                .take(CARD_FILES)
                .filter_map(|(kind, path)| {
                    let old = previous.and_then(|c| c.previews.get(path));
                    let next = match old {
                        Some(p) if previous_files.get(path) == files.get(path) => Some(p.clone()),
                        _ => preview(folder, path, kind),
                    };
                    next.map(|p| (path.to_string(), p))
                })
                .collect();
            let commits = if !repos.contains(path) {
                Vec::new()
            } else if let Some(old) = previous.filter(|_| !update_git.contains(path)) {
                old.commits.clone()
            } else {
                own_commits(folder, path, email, exclude)
            };
            Card {
                path: path.into(),
                document_count,
                previews,
                commits,
            }
        })
        .collect()
}

fn shorten(s: &str, limit: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

fn preview(folder: &Folder, path: &str, kind: Material) -> Option<Preview> {
    if matches!(
        Path::new(path).extension().and_then(|s| s.to_str()),
        Some("pdf" | "docx" | "pages")
    ) {
        return None;
    }
    let text = folder.text_prefix(path, CARD_BYTES).ok()??;
    let name = split(path).1;
    let (title, opening) = if kind == Material::Manifest {
        let allowed = ["name", "version", "description", "module"];
        let fields = if name.eq_ignore_ascii_case("package.json")
            || name.eq_ignore_ascii_case("composer.json")
        {
            let parsed: serde_json::Value = serde_json::from_str(&text).ok()?;
            allowed
                .iter()
                .filter_map(|key| {
                    parsed[key]
                        .as_str()
                        .map(|s| format!("{key}={}", shorten(s, 80)))
                })
                .collect::<Vec<_>>()
        } else {
            text.lines()
                .filter_map(|line| {
                    let (key, value) = line.split_once('=')?;
                    let key = key.trim();
                    allowed.contains(&key).then(|| {
                        format!(
                            "{key}={}",
                            shorten(value.trim_matches([' ', '"', '\'', '\t']), 80)
                        )
                    })
                })
                .take(4)
                .collect()
        };
        (
            name.to_string(),
            (!fields.is_empty()).then(|| fields.join(", ")),
        )
    } else {
        let mut lines = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && *l != "---");
        let first = lines.next()?;
        let (title, opening) = if first.starts_with("# ") {
            (
                shorten(first.trim_start_matches('#'), 120),
                lines.next().map(|s| shorten(s, 240)),
            )
        } else {
            (name.to_string(), Some(shorten(first, 240)))
        };
        (title, opening)
    };
    Some(Preview {
        kind: match kind {
            Material::Readme => "readme",
            Material::Manifest => "config",
            Material::Document => "document",
        }
        .into(),
        title,
        opening,
    })
}

// Parse only the local user section. No include directives, hooks, filters, remotes or Git subprocesses.
fn local_email(folder: &Folder, repository: &str, exclude: &[String]) -> Option<String> {
    let path = join(repository, ".git/config");
    if excluded(&path, exclude) {
        return None;
    }
    let text = folder.text_prefix(&path, CARD_BYTES).ok()??;
    let mut user = false;
    let mut email = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            user = line.eq_ignore_ascii_case("[user]");
        } else if user {
            if let Some((key, value)) = line.split_once('=') {
                if key.trim().eq_ignore_ascii_case("email") {
                    email = Some(value.trim().trim_matches('"').to_string());
                }
            }
        }
    }
    email
}

/// The HEAD reflog is a bounded, local record of commits made in this checkout. Only explicit commit entries
/// with the configured committer email qualify. Linked worktrees and external Git directories are not followed.
fn own_commits(
    folder: &Folder,
    repository: &str,
    email: Option<&str>,
    exclude: &[String],
) -> Vec<Commit> {
    let path = join(repository, ".git/logs/HEAD");
    if excluded(&path, exclude) {
        return Vec::new();
    }
    let email = email
        .map(String::from)
        .or_else(|| local_email(folder, repository, exclude));
    let Some(email) = email else {
        return Vec::new();
    };
    let Ok(Some(mut file)) = folder.open_file(&path) else {
        return Vec::new();
    };
    let Ok(end) = file.seek(SeekFrom::End(0)) else {
        return Vec::new();
    };
    let start = end.saturating_sub(GIT_LOG_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if file.take(GIT_LOG_BYTES).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let log = String::from_utf8_lossy(&buf);
    let log = if start == 0 {
        log.as_ref()
    } else {
        log.split_once('\n').map_or("", |p| p.1)
    };
    let mut seen = BTreeSet::new();
    log.lines()
        .rev()
        .filter_map(|line| {
            let (fields, message) = line.split_once('\t')?;
            let (oid_and_author, date) = fields.rsplit_once('>')?;
            if !oid_and_author
                .rsplit_once('<')?
                .1
                .eq_ignore_ascii_case(&email)
            {
                return None;
            }
            let oid = oid_and_author.split_whitespace().nth(1)?;
            if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let (action, subject) = message.split_once(": ")?;
            if !matches!(
                action,
                "commit" | "commit (initial)" | "commit (amend)" | "commit (merge)"
            ) || !seen.insert(oid)
            {
                return None;
            }
            let timestamp_ms = date
                .split_whitespace()
                .next()?
                .parse::<i64>()
                .ok()?
                .checked_mul(1000)?;
            Some(Commit {
                oid: oid.into(),
                timestamp_ms,
                subject: shorten(subject, 160),
            })
        })
        .take(12)
        .collect()
}

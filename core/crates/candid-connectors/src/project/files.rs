use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Stat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path};

const MAX_DEPTH: usize = 64;
const MAX_ENTRIES: usize = 500_000;

pub(super) type ReadResult<T> = Result<T, &'static str>;

fn error(e: Errno) -> &'static str {
    match e {
        Errno::ACCESS | Errno::PERM => "project_access_denied",
        _ => "project_read_failed",
    }
}

fn unavailable(e: Errno) -> bool {
    matches!(e, Errno::NOENT | Errno::NOTDIR | Errno::LOOP)
}

fn open_directory(parent: &OwnedFd, name: &str) -> ReadResult<Option<OwnedFd>> {
    match fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => Ok(Some(fd)),
        Err(e) if unavailable(e) => Ok(None),
        Err(e) => Err(error(e)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Identity {
    dev: u64,
    ino: u64,
}

fn identity(stat: &Stat) -> Identity {
    Identity {
        dev: stat.st_dev as u64,
        ino: stat.st_ino as u64,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stamp {
    identity: Identity,
    pub(super) modified_ms: i64,
    modified_ns: i64,
    changed_ms: i64,
    changed_ns: i64,
    bytes: u64,
}

impl Stamp {
    pub(super) fn changed_content_since(&self, next: &Self) -> bool {
        self.identity != next.identity
            || self.modified_ns != next.modified_ns
            || self.bytes != next.bytes
    }
}

fn stamp(stat: &Stat) -> Stamp {
    Stamp {
        identity: identity(stat),
        modified_ms: (stat.st_mtime as i64).saturating_mul(1000)
            + stat.st_mtime_nsec as i64 / 1_000_000,
        modified_ns: stat.st_mtime_nsec as i64,
        changed_ms: (stat.st_ctime as i64).saturating_mul(1000)
            + stat.st_ctime_nsec as i64 / 1_000_000,
        changed_ns: stat.st_ctime_nsec as i64,
        bytes: stat.st_size as u64,
    }
}

/// Every lookup is relative to an open directory. Symlinks, other mounts and special files are skipped.
pub(super) struct Folder {
    root: OwnedFd,
    pub(super) identity: Identity,
}

impl Folder {
    pub(super) fn open(path: &Path) -> ReadResult<Self> {
        let mut root = fs::open(
            "/",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(error)?;
        for part in path.components().skip(1) {
            let Component::Normal(name) = part else {
                return Err("invalid_project_path");
            };
            let name = name.to_str().ok_or("invalid_project_path")?;
            root = open_directory(&root, name)?.ok_or("project_folder_missing")?;
        }
        let id = identity(&fs::fstat(&root).map_err(error)?);
        Ok(Self { root, identity: id })
    }

    fn directory(&self, path: &str) -> ReadResult<Option<OwnedFd>> {
        let mut current = rustix::io::dup(&self.root).map_err(error)?;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            let Some(next) = open_directory(&current, part)? else {
                return Ok(None);
            };
            if identity(&fs::fstat(&next).map_err(error)?).dev != self.identity.dev {
                return Ok(None);
            }
            current = next;
        }
        Ok(Some(current))
    }

    fn walk(&self, dir: OwnedFd, path: &str, exclude: &[String], out: &mut Scan) -> ReadResult<()> {
        let entries = Dir::read_from(&dir).map_err(|_| "project_read_failed")?;
        for entry in entries {
            let entry = entry.map_err(|_| "project_read_failed")?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if name == ".git" && !excluded(&join(path, name), exclude) && self.is_repository(path) {
                out.repos.insert(path.to_string());
            }
            if ignored_name(name) || !valid_relative(name) {
                continue;
            }
            let child = join(path, name);
            if !excluded(&child, exclude) {
                self.visit(&dir, name, &child, exclude, out)?;
            }
        }
        Ok(())
    }

    fn visit(
        &self,
        parent: &OwnedFd,
        name: &str,
        path: &str,
        exclude: &[String],
        out: &mut Scan,
    ) -> ReadResult<()> {
        out.visited += 1;
        if out.visited > MAX_ENTRIES || path.split('/').count() > MAX_DEPTH {
            return Err("project_scan_limit");
        }
        let stat = match fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(e) if unavailable(e) => return Ok(()),
            Err(e) => return Err(error(e)),
        };
        if identity(&stat).dev != self.identity.dev {
            return Ok(());
        }
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => {
                if let Some(dir) = open_directory(parent, name)? {
                    if identity(&fs::fstat(&dir).map_err(error)?) == identity(&stat) {
                        self.walk(dir, path, exclude, out)?;
                    }
                }
            }
            FileType::RegularFile if stat.st_nlink <= 1 => {
                out.files.insert(path.into(), stamp(&stat));
            }
            _ => {}
        }
        Ok(())
    }

    /// Includes only the requested subtrees. Missing paths are represented by no entries.
    pub(super) fn scan(&self, paths: &[String], exclude: &[String]) -> ReadResult<Scan> {
        let mut result = Scan::default();
        for path in paths {
            if path.is_empty() {
                self.walk(
                    self.directory("")?.ok_or("project_folder_missing")?,
                    "",
                    exclude,
                    &mut result,
                )?;
            } else if allowed(path, exclude) {
                let (parent, name) = split(path);
                if let Some(dir) = self.directory(parent)? {
                    self.visit(&dir, name, path, exclude, &mut result)?;
                }
            }
        }
        Ok(result)
    }

    pub(super) fn is_repository(&self, path: &str) -> bool {
        self.directory(path).ok().flatten().is_some_and(|dir| {
            fs::statat(&dir, ".git", AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|stat| {
                matches!(
                    FileType::from_raw_mode(stat.st_mode),
                    FileType::Directory | FileType::RegularFile
                )
            })
        })
    }

    /// Opens only regular, single-link files inside the same volume. The caller validates the path's purpose.
    pub(super) fn open_file(&self, path: &str) -> ReadResult<Option<File>> {
        let (parent, name) = split(path);
        let Some(parent) = self.directory(parent)? else {
            return Ok(None);
        };
        let fd = match fs::openat(
            &parent,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(e) if unavailable(e) => return Ok(None),
            Err(e) => return Err(error(e)),
        };
        let stat = fs::fstat(&fd).map_err(error)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_nlink > 1
            || identity(&stat).dev != self.identity.dev
        {
            return Ok(None);
        }
        Ok(Some(File::from(fd)))
    }

    pub(super) fn text_prefix(&self, path: &str, bytes: usize) -> ReadResult<Option<String>> {
        let Some(file) = self.open_file(path)? else {
            return Ok(None);
        };
        let mut data = Vec::new();
        file.take(bytes as u64)
            .read_to_end(&mut data)
            .map_err(|_| "project_read_failed")?;
        if let Err(err) = std::str::from_utf8(&data) {
            if err.error_len().is_none() && data.len() == bytes {
                data.truncate(err.valid_up_to());
            }
        }
        Ok(text(data))
    }
}

pub(super) fn text(data: Vec<u8>) -> Option<String> {
    let s = String::from_utf8(data).ok()?;
    if s.chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return None;
    }
    Some(s)
}

#[derive(Default)]
pub(super) struct Scan {
    pub(super) files: BTreeMap<String, Stamp>,
    pub(super) repos: BTreeSet<String>,
    visited: usize,
}

pub(super) fn join(parent: &str, item: &str) -> String {
    if parent.is_empty() {
        item.into()
    } else {
        format!("{parent}/{item}")
    }
}

pub(super) fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

pub(super) fn within(path: &str, prefix: &str) -> bool {
    prefix.is_empty()
        || path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.starts_with('/'))
}

pub(super) fn valid_relative(path: &str) -> bool {
    path.len() <= 4096
        && path
            .split('/')
            .all(|p| !p.is_empty() && !matches!(p, "." | "..") && !p.chars().any(char::is_control))
}

pub(super) fn excluded(path: &str, exclude: &[String]) -> bool {
    if exclude.is_empty() {
        return false;
    }
    let path = path.to_lowercase();
    exclude.iter().any(|prefix| within(&path, prefix))
}

pub(super) fn allowed(path: &str, exclude: &[String]) -> bool {
    valid_relative(path) && !path.split('/').any(ignored_name) && !excluded(path, exclude)
}

pub(super) fn ignored_name(name: &str) -> bool {
    let name = name.to_lowercase();
    name.starts_with('.')
        || matches!(
            name.as_str(),
            "library"
                | "system"
                | "applications"
                | "caches"
                | "cache"
                | "node_modules"
                | "bower_components"
                | "vendor"
                | "target"
                | "build"
                | "dist"
                | "deriveddata"
                | "__pycache__"
                | "venv"
                | "secrets"
                | "secret"
                | "credentials"
                | "keychains"
                | "keychain"
                | "passwords"
                | "password"
                | "env"
                | "environment"
                | "id_rsa"
                | "id_ed25519"
                | "id_dsa"
                | "id_ecdsa"
        )
        || [
            ".env",
            ".envrc",
            ".pem",
            ".key",
            ".p12",
            ".pfx",
            ".p8",
            ".jks",
            ".keystore",
            ".kdb",
            ".kdbx",
            ".1pif",
            ".1pux",
            ".agilekeychain",
            ".opvault",
            ".photoslibrary",
            ".photolibrary",
            ".aplibrary",
            ".secret",
            ".secrets",
            ".credentials",
            ".mobileprovision",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || [
            "secrets.",
            "credentials.",
            "passwords.",
            "private-key.",
            "private_key.",
            "id_rsa.",
            "id_ed25519.",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

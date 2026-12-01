use crate::{sha256_hex, uuid_v4, Result, TimelineError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const MEMORY: &str = "memory";
const VERSIONS: &str = "versions";
const ENTRIES: &str = "entries";
const CHANGES: &str = "changes";

/// A file reference stored by the committed manifest. The relative path is derived from
/// the content digest, so a corrupted or untrusted path cannot escape the memory tree.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct VersionFile(String);

impl TryFrom<String> for VersionFile {
    type Error = &'static str;

    fn try_from(digest: String) -> std::result::Result<Self, Self::Error> {
        if digest.len() != 64 || !digest.bytes().all(is_hex) {
            return Err("invalid memory version digest");
        }
        Ok(Self(digest))
    }
}

impl From<VersionFile> for String {
    fn from(file: VersionFile) -> Self {
        file.0
    }
}

impl VersionFile {
    pub fn digest(&self) -> &str {
        &self.0
    }

    fn name(&self) -> String {
        format!("{}.md", self.0)
    }

    /// Relative to the timeline root, including when copied to an archive.
    pub fn relative_path(&self) -> PathBuf {
        Path::new(MEMORY).join(VERSIONS).join(self.name())
    }
}

/// The files committed by a single SQLite snapshot. Retained revisions are included even when
/// they have no current projection. The caller must exclude purged files from this manifest.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct MemoryManifest {
    pub entries: BTreeMap<String, VersionFile>,
    pub changes: BTreeMap<String, VersionFile>,
    pub history: BTreeSet<VersionFile>,
}

impl MemoryManifest {
    pub fn versions(&self) -> BTreeSet<&VersionFile> {
        self.entries
            .values()
            .chain(self.changes.values())
            .chain(&self.history)
            .collect()
    }
}

/// Keeps immutable files available until a read or backup has finished. Acquire this guard
/// before opening the SQLite read snapshot and hold it until all selected files are copied.
pub struct MemorySnapshot {
    memory: PathBuf,
    pin: File,
}

impl MemorySnapshot {
    pub fn open(root: &Path) -> Result<Self> {
        Self::lock(root, libc::LOCK_SH)
    }

    fn lock(root: &Path, mode: libc::c_int) -> Result<Self> {
        let memory = root.join(MEMORY);
        let pin = open_dir(&memory)?;
        loop {
            // SAFETY: the descriptor remains open for the whole guard.
            if unsafe { libc::flock(pin.as_raw_fd(), mode) } == 0 {
                return Ok(Self { memory, pin: pin });
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error.into());
            }
        }
    }

    pub fn read(&self, version: &VersionFile) -> Result<Vec<u8>> {
        let directory = self.memory.join(VERSIONS);
        open_dir(&directory)?;
        read_version(&directory, version)?.ok_or_else(|| {
            TimelineError::Integrity(vec![format!(
                "memory version missing: {}",
                version.digest()
            )])
        })
    }
}

fn read_version(directory: &Path, version: &VersionFile) -> Result<Option<Vec<u8>>> {
    let path = directory.join(version.name());
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !file.metadata()?.is_file() {
        return Err(TimelineError::Integrity(vec![
            "memory version must be a regular file".into(),
        ]));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if sha256_hex(&bytes) != version.digest() {
        return Err(TimelineError::Integrity(vec![format!(
            "memory version hash: {}",
            version.digest()
        )]));
    }
    Ok(Some(bytes))
}

/// Prepare an immutable version while holding a shared pin. Keep the returned guard alive
/// through the SQLite commit, or recovery may reclaim the file before it is published.
pub struct MemoryPublication(MemorySnapshot);

pub(super) fn start_publication(root: &Path) -> Result<MemoryPublication> {
    ensure_dir(&root.join(MEMORY))?;
    // A different caller may have just made the directory without flushing the parent yet.
    File::open(root)?.sync_all()?;
    Ok(MemoryPublication(MemorySnapshot::open(root)?))
}

impl MemoryPublication {
    pub fn stage(&self, markdown: &str) -> Result<VersionFile> {
        let snapshot = &self.0;
        let directory = snapshot.memory.join(VERSIONS);
        ensure_dir(&directory)?;
        snapshot.pin.sync_all()?;

        let version = VersionFile(sha256_hex(markdown));
        let target = directory.join(version.name());
        if read_version(&directory, &version)?.is_none() {
            write_staged(
                &directory,
                markdown.as_bytes(),
                |staged| match fs::hard_link(staged, &target) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        snapshot.read(&version)?;
                        Ok(())
                    }
                    Err(error) => Err(error.into()),
                },
            )?;
        }
        // Also flush a directory entry installed by a racing successful writer.
        open_dir(&directory)?.sync_all()?;
        Ok(version)
    }
}

/// Rebuild projections and collect files unreachable from the live manifest. The loader runs
/// under the exclusive pin, after any publisher or backup finishes. It must read the current
/// SQLite state at that point, outside any previously opened read or write transaction.
pub fn recover(root: &Path, load: impl FnOnce() -> Result<MemoryManifest>) -> Result<()> {
    ensure_dir(&root.join(MEMORY))?;
    let snapshot = MemorySnapshot::lock(root, libc::LOCK_EX)?;
    let manifest = load()?;
    validate_projection_ids(&manifest.entries, safe_id)?;
    validate_projection_ids(&manifest.changes, |id| {
        id.strip_prefix("change:").is_some_and(safe_id)
    })?;
    // Verify everything before writing any projection or collecting any orphan.
    let versions = manifest.versions();
    for version in &versions {
        snapshot.read(version)?;
    }

    recover_projections(&snapshot, ENTRIES, &manifest.entries)?;
    recover_projections(&snapshot, CHANGES, &manifest.changes)?;
    let retained: BTreeSet<_> = versions.into_iter().map(VersionFile::name).collect();
    let directory = snapshot.memory.join(VERSIONS);
    if directory.try_exists()? {
        remove_unlisted(&directory, &retained, |name| {
            name.strip_suffix(".md")
                .is_some_and(|stem| stem.len() == 64 && stem.bytes().all(is_hex))
        })?;
    }
    snapshot.pin.sync_all()?;
    Ok(())
}

fn recover_projections(
    snapshot: &MemorySnapshot,
    subdirectory: &str,
    versions: &BTreeMap<String, VersionFile>,
) -> Result<()> {
    let directory = snapshot.memory.join(subdirectory);
    if versions.is_empty() && !directory.try_exists()? {
        return Ok(());
    }
    ensure_dir(&directory)?;
    let retained = versions.keys().map(|id| format!("{id}.md")).collect();
    remove_unlisted(&directory, &retained, |name| {
        name.strip_suffix(".md").is_some_and(|id| {
            if subdirectory == CHANGES {
                id.strip_prefix("change:").is_some_and(safe_id)
            } else {
                safe_id(id)
            }
        })
    })?;
    for (id, version) in versions {
        let target = directory.join(format!("{id}.md"));
        let bytes = snapshot.read(version)?;
        write_staged(&directory, &bytes, |new| {
            fs::rename(new, &target)?;
            Ok(())
        })?;
    }
    open_dir(&directory)?.sync_all()?;
    Ok(())
}

fn write_staged(
    directory: &Path,
    bytes: &[u8],
    install: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let path = directory.join(format!(".staged-{}", uuid_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        install(&path)
    })();
    if let Err(error) = fs::remove_file(&path) {
        if error.kind() != io::ErrorKind::NotFound && result.is_ok() {
            return Err(error.into());
        }
    }
    result
}

fn remove_unlisted(
    directory: &Path,
    retained: &BTreeSet<String>,
    owns: impl Fn(&str) -> bool,
) -> Result<()> {
    let dir = open_dir(directory)?;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if (owns(name) || is_staged(name)) && !retained.contains(name) {
            fs::remove_file(entry.path())?;
        }
    }
    dir.sync_all()?;
    Ok(())
}

fn open_dir(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

fn ensure_dir(path: &Path) -> Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            open_dir(path)?;
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn validate_projection_ids(
    versions: &BTreeMap<String, VersionFile>,
    valid: impl Fn(&str) -> bool,
) -> Result<()> {
    let mut names = BTreeSet::new();
    if versions
        .keys()
        .any(|id| !valid(id) || !names.insert(id.to_ascii_lowercase()))
    {
        return Err(TimelineError::InvalidStore(
            "invalid or conflicting memory projection id".into(),
        ));
    }
    Ok(())
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_hex(b: u8) -> bool {
    b.is_ascii_digit() || matches!(b, b'a'..=b'f')
}

fn is_staged(name: &str) -> bool {
    name.strip_prefix(".staged-").is_some_and(|id| {
        id.len() == 36
            && id.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    is_hex(byte)
                }
            })
    })
}

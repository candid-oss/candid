use super::{invalid, Result};
use crate::memory_publication::{MemoryManifest, MemorySnapshot, VersionFile};
use rusqlite::Connection;
use std::path::Path;

pub fn archive_manifest(db: &Connection) -> Result<MemoryManifest> {
    if archive_epoch(db)?.is_none() {
        return Ok(MemoryManifest::default());
    }
    let mut statement = db.prepare(
        "SELECT r.kind,r.id,r.file_hash,
          EXISTS(SELECT 1 FROM memory_heads h WHERE h.kind=r.kind AND h.id=r.id
                 AND h.revision=r.revision AND h.denied=0)
         FROM memory_revisions r WHERE r.unavailable=0 AND r.file_hash IS NOT NULL",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, bool>(3)?,
        ))
    })?;
    let mut manifest = MemoryManifest::default();
    for row in rows {
        let (kind, id, hash, current) = row?;
        let file = VersionFile::try_from(hash).map_err(invalid)?;
        match (kind.as_str(), current) {
            ("entry", true) => {
                manifest.entries.insert(id, file);
            }
            ("change", true) => {
                manifest.changes.insert(id, file);
            }
            _ => {
                manifest.history.insert(file);
            }
        }
    }
    Ok(manifest)
}

pub fn archive_epoch(db: &Connection) -> Result<Option<i64>> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='memory_export_epoch')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(None);
    }
    Ok(Some(db.query_row(
        "SELECT epoch FROM memory_export_epoch",
        [],
        |row| row.get(0),
    )?))
}

pub fn prepare_archive_snapshot(db: &Connection) -> Result<()> {
    if archive_epoch(db)?.is_some() {
        db.execute(
            "UPDATE memory_runs SET state='cancelled',staged='[]' WHERE state='running'",
            [],
        )?;
    }
    Ok(())
}

pub fn verify_archive(db: &Connection, root: &Path) -> Result<()> {
    let manifest = archive_manifest(db)?;
    let versions = manifest.versions();
    if !versions.is_empty() {
        let snapshot = MemorySnapshot::open(root)?;
        for version in versions {
            snapshot.read(version)?;
        }
    }
    Ok(())
}

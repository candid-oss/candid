//! File side of the memory publication protocol in ADR-025.
//!
//! The caller owns the SQLite transaction and is responsible for choosing the authorized committed
//! manifest. A directory listing or a current Markdown projection cannot stand in for that manifest.

mod files;

pub use files::{recover, MemoryManifest, MemoryPublication, MemorySnapshot, VersionFile};

use crate::Result;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use std::path::Path;

/// Run the final validation, file preparation and writes that install a committed manifest in
/// one SQLite transaction. The caller also writes any derived rows, watermarks and receipt in
/// this transaction. Check for an existing receipt before preparing files or applying changes.
///
/// A rejected or interrupted transaction may leave prepared versions on disk. Readers only use
/// committed references, and recovery can reclaim those versions after this pin is released.
pub fn publish<T>(
    root: &Path,
    db: &Connection,
    apply: impl FnOnce(&Transaction<'_>, &MemoryPublication) -> Result<T>,
) -> Result<T> {
    let files = files::start_publication(root)?;
    let transaction = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    let receipt = apply(&transaction, &files)?;
    transaction.commit()?;
    Ok(receipt)
}

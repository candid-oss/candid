# Memory publication and recovery

[中文](memory-publication.md) · **English**

**Status**: Partially implemented. The Rust storage primitives and cold-start phase rules have isolated synthetic tests.

This specification covers publishing Markdown versions with a SQLite commit, recovering and backing them up from a manifest, and calculating the recent cold-start window. Memory objects, runtime authorization, and product entry points are covered by the [shared design](../plans/respec-seams.md#objects).

<a id="overview"></a>

## 1. Overview

A publication takes a shared file lock on the library's `memory/` directory before opening a SQLite write transaction. Within it, the caller reads any existing receipt, revalidates the batch, and writes the manifest, derived rows, watermark, and receipt. Files are persisted before SQLite commits. Reads and backups use the committed manifest.

<a id="files"></a>

## 2. Version files and recovery

- Versions are stored in `memory/versions/<SHA-256>.md`. Naming files by content hash lets retries reuse a prepared version. The publisher writes and flushes a staging file in the same directory, atomically installs the version with a link, and flushes the directory. Reads verify the content hash.
- Snapshot readers take a shared file lock before taking the SQLite snapshot and release it after reading or copying the selected files. Publication can proceed during a backup. Recovery takes an exclusive lock on the same directory and loads the live manifest only after acquiring it, so it cannot collect files that are being published or copied.
- Recovery first checks current and retained historical files listed in the manifest. It then rebuilds the current projections at `memory/entries/<id>.md` and `memory/changes/<id>.md` and removes unreferenced versions and staging files left by an interruption. Recovery returns an error for a missing or corrupt file in the manifest.
- Current paths are rebuildable projections. Recovery uses the old manifest after an interruption before SQLite commits and the new manifest after an interruption following that commit. Closing the descriptor releases the file lock, including when a process exits.

<a id="coldstart"></a>

## 3. Cold-start phases

The recent window covers 14 local calendar dates including today, as a half-open interval of UTC milliseconds. Recoverable waits leave a pass in progress. Once the recent pass settles and yields a grounded result, it can report the preliminary phase before older backfill starts. If the recent pass settles without a grounded result, the phase follows the remaining backfill work.

<a id="code"></a>

## 4. Implementation

| Behavior | Code | Tests |
|---|---|---|
| Publication transaction, version files, manifest, and recovery | [Memory publication](../../core/crates/candid-store/src/memory_publication/mod.rs) | [Synthetic SQLite and file tests](../../core/crates/candid-store/tests/memory_publication.rs) |
| Recent window and cold-start phases | [Cold start](../../core/crates/candid-store/src/memory_coldstart.rs) | Daylight saving and phase tests in the same file |

<a id="open"></a>

## 5. Open work

| Item | Status | Details |
|---|---|---|
| Production memory tables, reads and writes, cold-start watermarks, and production backup and restore | Not implemented | The current tests use an isolated SQLite fixture. Integration must use I1a's provenance and the existing job, deletion, and authorization entry points and verify migration, undo, backup export authorization, and the standard day. [Roadmap](../roadmap.md#memory-publication) |

<a id="sources"></a>

## 6. Sources

- [ADR-025](../decisions/025-memory-publication.md)
- [Shared design](../plans/respec-seams.md#agent-runs)
- [Cross-review](../plans/design-review.md#implementation)

# Memory publication and recovery

[中文](memory-publication.md) · **English**

**Status**: Partially implemented. The Rust publication, cold-start, and memory candidate rules have isolated synthetic tests.

This specification covers publishing Markdown versions with a SQLite commit, recovering and backing them up from a manifest, and the core cold-start, candidate, and batch rules. Product entry points are covered by the [shared design](../plans/respec-seams.md#objects).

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

<a id="rules"></a>

## 4. Candidates and batch validation

- Thread candidates use the reading of an exact block revision. The core provides the verified goal, action time, and evidence families. A candidate links only progress, output, or pending statements whose references include that action. A second independent block can support starting a thread with the same goal. Multiple matching threads require review. A side topic qualifies for review when it spans at least three independent blocks and two days within seven local dates including today, with at least one purposeful occurrence. An active thread is projected as stalled after 14 local days without confirmed activity when coverage is complete and no continuation is planned.
- Observations retain occurrence, validity, and learned time. Additional confirmation preserves the known window and learned time and records a new revision time. Only an explicit new boundary in the same setting closes a prior state. Late or conflicting evidence cannot truncate a confirmed window. Event deduplication uses occurrence and evidence families.
- Authorized user entry points assign self-note identity, time, and origin. Denials match stable targets, normalized claims, and repeated evidence families. A lost source is traced through reverse dependencies, including generation inputs, to historical revisions and other affected objects. Reads require the caller, framework ceiling, task relevance, and every dependency to be permitted.
- Batch validation rechecks the attempt, lease, authorization fingerprint, frozen inputs including uncited material, object revisions, and protections. Proposals may cite permitted frozen references or observations staged earlier in the same batch. Block links require the exact block revision and citation. Thread splits and merges reject missing endpoints and cycles. C1 entries and supporting observations require self-note references. The persistence adapter supplies provenance, object scope, sensitive data policy, and witness authority.
- Entry Markdown contains the agreed header and a citation for each sentence. The core derives affected objects from actual changes and writes a change note only for a changed batch. The successful receipt keeps the completion request fingerprint for replay and conflict detection.

<a id="code"></a>

## 5. Implementation

| Behavior | Code | Tests |
|---|---|---|
| Publication transaction, version files, manifest, and recovery | [Memory publication](../../core/crates/candid-store/src/memory_publication/mod.rs) | [Synthetic SQLite and file tests](../../core/crates/candid-store/tests/memory_publication.rs) |
| Candidates, read and write types, and batch validation | [Memory rules](../../core/crates/candid-store/src/memory_rules/mod.rs) | [Synthetic rules tests](../../core/crates/candid-store/tests/memory_rules.rs) |
| Recent window and cold-start phases | [Cold start](../../core/crates/candid-store/src/memory_coldstart.rs) | Daylight saving and phase tests in the same file |

<a id="open"></a>

## 6. Open work

| Item | Status | Details |
|---|---|---|
| Production memory tables, reads and writes, cold-start watermarks, and production backup and restore | Not implemented | The current tests use an isolated SQLite fixture. Integration must use I1a's provenance and the existing job, deletion, and authorization entry points and verify migration, undo, backup export authorization, and the standard day. [Core interface handoff](../plans/memory-rules-handoff.md#interfaces) · [Roadmap](../roadmap.md#memory-publication) |

<a id="sources"></a>

## 7. Sources

- [ADR-025](../decisions/025-memory-publication.md)
- [Shared design](../plans/respec-seams.md#agent-runs)
- [Cross-review](../plans/design-review.md#implementation)

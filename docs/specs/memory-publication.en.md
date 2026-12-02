# Memory publication and recovery

[中文](memory-publication.md) · **English**

**Status**: Partially implemented. v17 memory storage, publication, backup and restore, cold start and batch validation are implemented; automatic organization runs as a fixed core workflow (see [memory organization and deliverables](memory-runtime.en.md)) and is read externally through query tools; field-level undo, controlled history reads and a real trigger for contextual questions are not implemented.

This specification covers publishing Markdown versions with a SQLite commit, recovering and backing them up from a manifest, and the core cold-start, candidate, and batch rules. Product entry points are covered by the [shared design](../design/seams.md#objects).

<a id="overview"></a>

## 1. Overview

A publication takes a shared file lock on the library's `memory/` directory before opening a SQLite write transaction. Within it, the caller reads any existing receipt, revalidates the batch, and writes the manifest, derived rows, watermark, and receipt. Files are persisted before SQLite commits. Reads and backups use the committed manifest.

<a id="files"></a>

## 2. Version files and recovery

- Versions are stored in `memory/versions/<SHA-256>.md`. Naming files by content hash lets retries reuse a prepared version. The publisher writes and flushes a staging file in the same directory, atomically installs the version with a link, and flushes the directory. Reads verify the content hash.
- Snapshot readers take a shared file lock before taking the SQLite snapshot and release it after reading or copying the selected files. Publication can proceed during a backup. Recovery takes an exclusive lock on the same directory and loads the live manifest only after acquiring it, so it cannot collect files that are being published or copied.
- Recovery first checks current and retained historical files listed in the manifest. It then rebuilds the current projections at `memory/entries/<id>.md` and `memory/changes/<id>.md` and removes unreferenced versions and staging files left by an interruption. Recovery returns an error for a missing or corrupt file in the manifest.
- Current paths are rebuildable projections. Recovery uses the old manifest after an interruption before SQLite commits and the new manifest after an interruption following that commit. Closing the descriptor releases the file lock, including when a process exits.
- Explicit record deletion, source withdrawal, or source policy changes immediately make affected versions unavailable in SQLite. Current projections and unreachable versions are then collected after the transaction.
- `candid backup` copies and verifies immutable files selected by its database snapshot and checks the authorization epoch before publishing the archive. It clears staged runs from the archive. Restore checks the archive manifest and files before opening the library and rebuilding current paths. Older archives use the existing upgrade chain.

<a id="coldstart"></a>

## 3. Cold-start phases

Progress and successful input IDs are persisted per source and pass. Successful completion including no change advances the cursor in the publication transaction. Recoverable waits can be recorded independently. The recent window covers 14 local calendar dates including today, as a half-open interval of UTC milliseconds. Recoverable waits leave a pass in progress. Once the recent pass settles and yields a grounded result, it can report the preliminary phase before older backfill starts. If the recent pass settles without a grounded result, the phase follows the remaining backfill work.

<a id="rules"></a>

## 4. Candidates and batch validation

- Thread candidates use the reading of an exact block revision. The core provides the verified goal, action time, and evidence families. A candidate links only progress, output, or pending statements whose references include that action. A second independent block can support starting a thread with the same goal. Multiple matching threads require review. A side topic qualifies for review when it spans at least three independent blocks and two days within seven local dates including today, with at least one purposeful occurrence. An active thread is projected as stalled after 14 local days without confirmed activity when coverage is complete and no continuation is planned.
- Observations retain occurrence, validity, and learned time. Additional confirmation preserves the known window and learned time and records a new revision time. Only an explicit new boundary in the same setting closes a prior state. Late or conflicting evidence cannot truncate a confirmed window. Event deduplication uses occurrence and evidence families.
- Authorized user entry points assign self-note identity, time, and origin. Denials match stable targets, normalized claims, and repeated evidence families. A lost source is traced through reverse dependencies, including generation inputs, to historical revisions and other affected objects. Reads require the caller, framework ceiling, task relevance, and every dependency to be permitted.
- Batch validation rechecks the attempt, lease, authorization fingerprint, frozen inputs including uncited material, object revisions, and protections. Proposals may cite permitted frozen references or observations staged earlier in the same batch. Block links require the exact block revision and citation. Thread splits and merges reject missing endpoints and cycles. C1 entries and supporting observations require self-note references. The persistence adapter supplies provenance, object scope, sensitive data policy, and witness authority.
- Entry Markdown contains the agreed header and a citation for each sentence. The core derives affected objects from actual changes and writes a change note only for a changed batch. The successful receipt keeps the completion request fingerprint for replay and conflict detection.

- The core can issue one contextual question per seven days on an explicit floating panel expansion. Its answer transaction rechecks the live rule, caller, evidence revisions, deadline, offered version, and option ID. The workflow receipt records the version and selected option. Skip closes the offer without a self-note.

<a id="code"></a>

## 5. Implementation

| Behavior | Code | Tests |
|---|---|---|
| Publication transaction, version files, manifest, and recovery | [Memory publication](../../core/crates/candid-store/src/memory_publication/mod.rs) | [Synthetic SQLite and file tests](../../core/crates/candid-store/tests/memory_publication.rs) |
| v17 memory store and receipts | [Memory store](../../core/crates/candid-store/src/memory_store/mod.rs) | [Publication from a cross-source block](../../core/crates/candid-store/tests/memory_store.rs), [upgrade rollback](../../core/crates/candid-store/tests/schema_upgrade.rs) |
| CLI backup and restore | [Migration commands](../../core/crates/candid-cli/src/migrate.rs) | [CLI archives](../../core/crates/candid-cli/tests/migrate.rs) |
| Candidates, read and write types, and batch validation | [Memory rules](../../core/crates/candid-store/src/memory_rules/mod.rs) | [Synthetic rules tests](../../core/crates/candid-store/tests/memory_rules.rs) |
| Recent window and cold-start phases | [Cold start](../../core/crates/candid-store/src/memory_coldstart.rs) | Daylight saving and phase tests in the same file |
| Contextual question offer and answer transaction | [Question core](../../core/crates/candid-store/src/memory_store/questions.rs) | [Synthetic question cases](../../core/crates/candid-store/tests/context_questions.rs) |

<a id="open"></a>

## 6. Open work

| Item | Status | Details |
|---|---|---|
| Scheduled runs and public entry points | Partly implemented | Automatic organization is the core job `memory.organize`, behind the power gate and the ledger (see [memory organization and deliverables](memory-runtime.en.md#fixed-flow)); external reads go through `about_me`, `work_threads`, `work_thread` and related tools with the same permissions and audit as other tools (see [query](query.en.md#published-memory)). The fixed workflow writes only understanding A1–A4; it produces no threads or observations (not implemented) |
| Complete feedback and retrieval | Partially implemented | The core supports notes, corrections, denials, reader limits, and undo by object revision. Field-level undo, controlled history, configurable promotion, and file reclamation within retention jobs remain open. [Roadmap](../roadmap.md#memory-publication) |
| Production contextual question | Not implemented | A grounded rule and delivery binding are pending. |

<a id="sources"></a>

## 7. Sources

- [ADR-025](../decisions/025-memory-publication.md)
- [Shared design](../design/seams.md#agent-runs)
- [Cross-review](../records/design-review.md#implementation)

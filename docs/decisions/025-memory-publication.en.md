# ADR-025: Publish memory through a single committed manifest

**English** · [中文](025-memory-publication.md)

**Status**: Decided (2026-12-02). Implementation belongs to phase C.

## Context

A memory run can update work threads and observations in SQLite, as well as entries and change notes in Markdown. The process can stop at any step, and the standalone backup command can read the library during a run. The app, tools, and backups need a consistent view of one run.

## Considered options

| Option | Trade-off |
|---|---|
| Replace current Markdown before updating SQLite | Current files are easy to locate, but independent readers can mix versions between the two writes |
| Keep everything in SQLite and export Markdown | Simple transactions, with a different storage model from the initial decision to keep cited entries in Markdown |
| Write immutable Markdown and commit its manifest in SQLite | Keeps readable files and gives readers and backups one publication point, with extra recovery and manifest handling |

## Decision

The core persists immutable version files and their hashes, then commits the file manifest, object revisions, change note, processing watermark, and idempotency result in one SQLite transaction. Reads and backups follow the committed manifest. The current entry path can be recovered from that version. Revocation and deletion take effect for reads and publication immediately, followed by removal of inaccessible files and index entries.

## Consequences

Implement orphan cleanup, manifest validation, and restore compatibility. Test interruption before commit, interruption after commit but before acknowledgement, and backup concurrent with publication.

## Affected documentation

- [Memory runs](../plans/respec-seams.md#agent-runs)
- [Design review](../plans/design-review.md#run)

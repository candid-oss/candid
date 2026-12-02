# Fresh start and the first processing run

[中文](fresh-start.md) · **English**

**Status**: implemented (2026-12-02). Import, undo and the processing path were verified on a copy of a real library; a whole three-day run has not finished on a copy yet (see [Not implemented and open](#open)).

This spec covers the two steps of a cold start: the **fresh start** (archive the library whole and start a new one with only the last few days) and the **first processing run** (one click from the user organizes those days in one go, and About me shows a first understanding). It does not cover how each curation step works (see [Curation](curation.en.md)), job scheduling and the power gate themselves (see [Model calls](models.en.md)), or how the understanding is published (see [memory organization and deliverables](memory-runtime.en.md)).

<a id="overview"></a>

## 1. Overview

When the history is long, organizing all of it at once costs too much power and takes too long. A cold start does only the last few days:

1. `candid fresh-start` ("Start from the last few days" in the App) archives the library whole, read-only and as it was, and builds a new library in its place with only the raw records of the last few days.
2. The first processing run does the screenshot excerpts, blocks and their readings, items, people and understanding for those days in one go. It adds no job kind and no loop of its own; it only admits those days' data-layer jobs like Run Now.
3. While it runs, About me shows which day it is reading, what it is doing and how long is left; when it ends, About me shows the first understanding and its evidence.

An old library can also skip the archive and start the first run on its last few days from About me.

<a id="archive"></a>

## 2. Archive and new library

- **Days**: 3 by default, 1 to 30. The window starts at local midnight of the Nth day back, counting today.
- **Archive**: the library folder is renamed in place to `<name>-archive-<time>` (same volume, instant, nothing copied), gets `ARCHIVED.json`, and its database, `store.json` and marker become read-only. The core refuses to open a folder with this marker as a library.
- **Preconditions**: no core may be using the library. The command first waits for a core that is shutting down, upgrades to the current schema, empties the WAL, then locks. An archive with a non-empty WAL is not read.
- **What the new library carries**: settings, sources, connector progress (`source_cursors` and the AI session checkpoints), AI providers and models, clients, your corrections, tombstones and media deletions come over whole. From `store_meta` only setting keys come over (models, features, power, budget, voiceprints, skill authorizations and the like), not derived state such as scan progress.
- **Raw records**: only those that started, ended or were ingested from midnight of the first kept day on: events with their text, originals (hard links into the archive, copies only where a link is impossible), threads, media and AI chats. The records they point to (a screenshot's parent, a transcript's recording, a prompt's work) come with them, so no reference dangles; a foreign-key check runs at the end.
- **What it does not carry**: conversations, excerpts, blocks, items, people, understanding and jobs never come over; the [first processing run](#first-run) rebuilds them from the kept days.
- **Identifiers kept**: event ids and ingest sequence numbers keep their values and new records continue the archive's sequence, so backfilling the archive later causes no collision. The new library records the archive path, the first kept day, the days and what it carried in `store_meta` under `fresh_start.archive/1`.

<a id="history-floor"></a>

## 3. History floor

In the new library, connectors that re-read their whole history (AI sessions, mail, calendar, reminders, browser history, project folders) cannot bring in new records that ended before the first kept day; records already in the library update as usual, and children of a held-back record are held back with it. The user's own capture (screenshots, apps, recordings) and manual imports are not limited.

Without the floor, the AI session connector rebuilds a whole session whenever its file changes and sends over a thousand old records from outside the window back into the new library at once.

<a id="undo"></a>

## 4. Failure and undo

- Any failure removes the half-built new library and renames the archive back; the library is as before.
- `candid fresh-start --undo` moves the new library to `<name>-fresh-<time>` (kept, with the processing results of those days) and makes the archive the library again, writable.
- `--dry-run` only reads the current library and reports what would be carried and the processing estimate; it changes nothing.

Command-line flags are in [Data migration](../data-migration.md#fresh-start).

<a id="first-run"></a>

## 5. First processing run

It starts with one click on "Start organizing" from the user (or `candid fresh-start --process`); no timer starts it. It lives in `candid-store/src/fresh_start/run.rs`; the App uses `POST /local/fresh_start` (`status`, `plan`, `start`, `pause`, `resume`; local channel only, tokens refused).

- **Start**: needs models for the `vision` and `summary` roles, otherwise `waiting_model`. Starting turns on "Let Candid organize" and the four data-layer features (screenshot excerpts, block summaries, item extraction, people judgement); when the configured model is in the cloud, the four may use it and the skills' remote sources gain every source not revoked ([decision log 2026-12-01](../decisions/log.md): a configured model means the data layer is on and may use the configured cloud service). The automatic-processing start of excerpts and block reading, the excerpt cursor and the item floor move to the first day of the window, so older data in the window is processed. An old library whose data layer is off gets it turned on here, with no separate entry point.
- **Admission**: while it runs, data-layer jobs in the window (`screen.excerpt`, `context.read`, `items.extract`, `people.judge`, `memory.organize`) are admitted like Run Now: they do not wait for mains power, are not held by the saver pace, and are not cut off by a feature's daily call limit. The money limit, source authorization and model availability are checked as usual, and CPU and wall time are accounted as usual (`jobs.cpu_ms`). Recordings and their workflows are not part of it. All these job kinds are registered in `JOB_CLASSES` and the parallel rules are unchanged: at most four at once in the cloud, and excerpts of one window read in order.
- **History screenshots go to the vision model only for chat windows**: of the screenshots taken before the start, only chat clients' windows (WeChat, QQ) are read for excerpts, and only frames that pass the [novelty check and rate cap](curation.en.md#screen-excerpt-gate); other windows are not read, since their OCR text is already stored and block cutting and block readings use it. New screenshots after the start follow the ordinary rule.
- **The newest day goes through first**: while the run goes, jobs are ordered by day first, newest on top, then by job kind and time within a day; so the newest day goes from excerpts, blocks, readings, items and people to understanding first, About me shows a first version, and the older days follow. A chat window whose excerpts are still unread holds back only the blocks that contain that window.
- **Parallelism**: jobs on a cloud model run up to `REMOTE_PARALLEL` at once (4 in the App; trial copies can set the environment variable `CANDID_REMOTE_PARALLEL` from 1 to 32), a model on this Mac one at a time.
- **Pause and resume**: pausing hands these jobs back to the usual background rules and holds them queued; resuming admits them again, and paused time does not count as elapsed.
- **End**: from three minutes after the start, once every input in the window is organized (no queued job, no block left to cut or read, every reading given to memory, every screenshot scanned), the run ends and later data follows ordinary background rules.
- **Understanding**: readings are read many at a time and written into the understanding by the core's fixed workflow ([memory organization and deliverables](memory-runtime.en.md#fixed-flow)). Understanding jobs created during the run queue like Run Now and skip the automatic quality gate.

<a id="progress"></a>

## 6. Progress and estimate

- **Status**: days known (counted back from the newest day, consecutive days with no pending input), the day being read, four stages (screenshots, blocks, items and people, understanding, each done/total), the estimate made before starting, the calls and CPU spent, the time used, the minutes left, and why it waits.
- **Estimate**: before starting, no time or call count is shown, only who gets the content; the estimate (from raw records and each role's measured latency) stays in the status for the command line and experiments, never on screen.
- **Time left** (while running): after twenty jobs and at least five minutes, from the measured pace; before that, not shown.
- **App**: shows only days, stage and time as sentences, never raw counts.

<a id="app"></a>

## 7. In the App

- **Offer**: after onboarding, a library with more than seven days that never had a first run and is not a demo is offered "Start from the last few days" once: what will be archived, how many days to keep (1, 3 or 7), and which provider gets the content. "Not now" closes it; About me can open it later.
- **While archiving**: recording pauses, the core stops, `candid fresh-start --process` runs, and the step shows as "checking the library / archiving the old library / bringing the last days / starting to organize". When it finishes the core and recording come back without relaunching the App, and About me opens.
- **About me before the run**: that it reads the newest day first, who gets the content, and one "Start organizing" button; without a model, "Set up a model" instead.
- **About me during the run**: the title "Getting to know you: reading the most recent day first", which becomes "Know the last 1 days · reading the earlier 2" once the newest day is done, a progress bar, one sentence such as "Working out what each stretch of time was" (with "· about X left" once the pace is measured), pause and resume; while waiting for a model, authorization or budget, the matching sentence. Never a blank page or a spinner.
- **About me after the run**: above the list, one line "This is Candid's first understanding, written from the last N days since <date>"; each entry expands to its evidence.

<a id="code"></a>

## 8. Where it lives

| Part | Location |
|---|---|
| Archive, import, history-floor record | `core/crates/candid-store/src/fresh_start/mod.rs` |
| First run, admission, progress and estimate | `core/crates/candid-store/src/fresh_start/run.rs` |
| History floor enforcement | `core/crates/candid-store/src/ingest.rs` |
| Command line | `core/crates/candid-cli/src/fresh_start.rs` |
| Local channel | `/local/fresh_start` in `core/crates/candid-service/src/local.rs` |
| App | `apps/macos/Sources/Candid/Views/Onboarding/FreshStart*.swift`, `Views/Context/ContextAboutView.swift` |
| Tests | `core/crates/candid-store/tests/fresh_start.rs`, `core/crates/candid-cli/tests/fresh_start.rs` |

<a id="open"></a>

## 9. Not implemented and open

- **Backfilling the archive** (not implemented): the archive path is recorded; the command and rules to bring it back are not built.
- **Screenshot volume**: with the new-content check and the per-window rate cap, three days on a real copy dropped from about 4,300 excerpt jobs to about 1,741; one AI chat window is still about 700, read in order, about 3.6 hours, and the estimate shows that time.
- **Understanding step**: with the core's fixed workflow ([memory organization and deliverables](memory-runtime.en.md#fixed-flow)) the first About me appeared about 2 minutes after the start on the three-day copy. It writes A1–A4 only; observations and threads are not written (not implemented). Incremental updates are no longer refused: an old entry's evidence carries over; A3 is written from the list of people the user deals with.
- **Understanding with LM Studio on this Mac** (open): understanding accepts only Ollama on this Mac or HTTPS cloud; with the summary role on a local LM Studio, the understanding step waits forever.
- **Estimate error** (unverified): the estimate has not been checked against a whole run on a real copy.

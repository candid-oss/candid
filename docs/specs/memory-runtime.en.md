# Pi memory runs and deliverables

[中文](memory-runtime.md)

**Status**. Understanding is written by the core's fixed workflow (below; implemented). The old per-block path through Pi in the app is switched off and its code awaits deletion. Publication still goes through v17. The deliverables currently serve the app.

<a id="fixed-flow"></a>

## Fixed workflow (current)

`memory.organize` is registered as a core job (`JOB_CLASSES`, cost by model) and the app no longer claims it. The flow: prepare → one summary-role call → complete.

- **Prepare**: the core renders the readings of the queued blocks (newest first, at most 48, one job per block) and of the blocks that carry the evidence of the current A1–A4 (at most 24, as context so old sentences keep their old citations) as text, each statement with an evidence number (`e12`), plus the current text of A1–A4. The model calls no tools and there is no multi-turn loop. The prompt lives in `memory_store/flow.rs`; it says what each of the four entries holds, that every sentence must cite a number, that contact cannot show what others think, that no evidence means leaving it out, and it fixes the JSON output.
- **Complete**: the core maps numbers back to evidence references, drops sentences with no citation, assembles entry drafts for A1–A4 and publishes through the existing stage and finish calls (`stage_memory`, `finish_memory_run`); the checks on provenance, audience and protected entries are unchanged. A rejected entry is only counted. All block jobs of the batch finish together.
- **One batch at a time**: every batch rewrites the same four entries, so one batch runs at once (also with a cloud model); parallelism inside a batch comes from reading many blocks in one call.
- **Large blocks**: a block with more than 256 events from one source is no longer excluded; progress records an evenly sampled 256, the reading itself is unaffected.
- **Scope**: this version writes A1–A4 only; observations and threads are not written (not implemented). Each batch's counts (blocks, entries accepted and rejected, sentences, sentences with a citation) are kept under `memory.flow/1:<run>`.
- **Models on this Mac**: a loopback model no longer has to be Ollama; a non-loopback one must be HTTPS and source-approved.


## Claiming and authorization

Once a block has a reading, the app claims on core connection, data, power, or Pi-idle events. The existing job queue deduplicates each block revision and prioritizes the latest 14 days. Automatic claiming checks the organization setting, current quality report, and existing power policy. An explicit Run Now uses the existing manual admission and still checks sources, models, and spend. Automatic Pi uses the local background lane or one of the four shared remote slots. Jobs stay queued while paused or waiting for power, authorization, or a model.

The core freezes the exact block revision, all required underlying evidence, readable prior versions, and permitted write targets through v17. Sources that support older versions require authorization for the current attempt too. The first pass handles A1–A4 and bounded observations. A new thread requires two blocks with independent evidence for the same explicit goal. An existing thread requires a verified goal match and current reader access. Prior versions provide context for the task.

Trusted code supplies the app with a single-use ticket. The app uses the existing Pi RPC launcher. Its token grants access only to the batch's private tools and model calls. Each attempt uses a separate working directory. Tool arguments, results, and model text stay out of chat history. When the installed Pi matches the supported major and minor version, the app atomically prepares its bundled extension beside the installed dependencies using a content-addressed filename. Concurrent app versions can load their own extension. Development overrides load their specified extension directly.

Production on-device runs use a configured loopback Ollama server. The core checks the model format, tool support, and remote metadata with a data-free probe, and rechecks before sending any model request. The connection is direct and follows no redirects. A remote run requires a configured HTTPS model and explicit remote permission for every source in the batch. Pi never receives the provider key. [Ollama model metadata](https://docs.ollama.com/api/show)

## Accounting and publication

The core checks authorization and usage before each call, including the existing daily spend reservation. The batch caps model calls, tool calls, request bytes, output tokens, and the attempt duration. Counters are durable and missing model usage retains the reserved maximum. Process shutdown waits for the exit notification or a one-shot deadline and terminates the process if needed. Cancelled or revoked attempts lose tool access immediately. The ledger settles late usage and withholds the reply.

Memory tools write only to v17 staging. A validated completion commits object revisions, the change note, job state, and source progress together. An unchanged batch also settles work and advances progress. Cancellation, a missing completion, timeout, or invalidation discards staging. The app can read the most recent status and accounting. The energy ledger combines sampled Pi process CPU with measured core thread CPU and keeps wall time separate.

## App deliverables

- Today shows accessible threads, change notes, open commitments, and coverage gaps. A closed day's review reuses cited main claims from its block readings. Empty days have no review.
- Today fits the client's per-result limit: the other sections are computed first and the activity blocks take the remaining budget. Each block carries its first 12 references (`ref_count` is still the total; `day_blocks` returns them all), and further blocks continue through `day_blocks` from `next_cursor`. Gaps merge per step when they overlap or lie within a minute, spans under five minutes drop, and at most 20 remain. A gap without an end ends when the same source records anything else (the ledger counts it the same way), so it no longer carries into later days.
- <a id="today-glance"></a>A client that may read text also gets a model-free `glance` on Today: the day's total foreground app time, seconds for the top five apps, prompts written to AI and mails received. Activity blocks carry `apps` (seconds for the block's top three apps), and a block organizing has not named carries `label` (the block's longest app plus its most frequent window title, as "App · window", the title cut at 48 characters). App time uses the same calculation as `overview`, from raw focus switches and window titles, so it exists as soon as they are recorded without waiting for background work; everything is read through the caller's scope. The App's Today page shows only sentences written for people: the organized name, otherwise the `label` and app time, never raw counts such as numbers of records.
- <a id="day-timeline"></a>The Today timeline also reads `day_timeline(date, cursor?)` (App only): one row per block of the day, without references: times, `read`, the name `title`, the main line `main`, `steps`, `outputs` (kind and sentence), `pending`, `side` (topic and count); with text access it adds `label` and `apps`. A page holds at most 96 blocks within the result limit and gives `next_cursor` when more remain; `organized_until` is the end of the day's last read block, for "organized up to" in the toolbar.
- <a id="status-glance"></a>The App-only `status_glance` gives the menu bar and floating ball the three things they show at a glance, all written for people: `organized_until` (the latest end among today's blocks that have a main line, no later than now; the panel says "Organized up to 15:20"; empty when today has none); `next` (the next thing: a calendar event starting within 30 minutes, or begun within 10 and not over, with its title, start and up to three attendees; with no meeting, the latest person and thing waiting on you, an open `owner=self` commitment, with `who`, `title` and `since`; empty when neither); `latest` (today's most recent block: start, end, name, main line, and the top three apps' names and bundles). The name is organizing's `title`, else "App · window" by the same rule as `label`; `main` is empty without a main line. Blocks are filtered through the caller's scope; events go through the same calendar snapshot and source checks as Today. The App only formats times as "16:00" and "in 28 minutes".
- Meeting preparation requires opted-in calendar capture and a fresh, complete EventKit snapshot. The core shows confirmed attendees for a current, upcoming occurrence only when it can verify the source revision. A reschedule, cancellation, source revocation, expired snapshot, or missing revision withdraws the briefing. A currently authorized schedule can still be shown.
- Actionable meeting preparation and confirmed upcoming deadlines are available as pull-based attention items. Each occurrence and timing has a stable ID. The app exposes up to two new items per local day. Categories can be muted.
- Collaboration instructions support preview, manual publishing, and installation. A candidate uses the selected edited, externally readable entries, with general methods available as a fallback. A changed preview requires a new confirmation. Revoking reader access hides affected published text. The user manages already-installed copies.

## Pending work

- Cross-source meeting topics and prior agreements, recipient-specific collaboration context, week and month deliverables, and multiple-choice triggers remain pending. Unknown or expired question submissions are denied.
- External background runners still need their own isolation and accounting checks. [I2 handoff](../plans/i2-runtime-preflight.md)

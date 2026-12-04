# Memory organization and deliverables

[中文](memory-runtime.md)

**Status**: Partially implemented. The core writes four kinds of insights. About Me reads insights and their evidence on Mac and opens Working With Me for preview, publishing and file management.

<a id="fixed-flow"></a>

## Fixed workflow (current)

`memory.organize` is registered as a core job (`JOB_CLASSES`, cost by model) and the app no longer claims it. The flow: prepare → one summary-role call → complete.

- **Prepare**: the core renders the readings of the queued blocks (newest first, at most 48, one job per block) and of the blocks that carry the evidence of the current A1–A4 (at most 24, as context so old sentences keep their old citations) as text, each statement with an evidence number (`e12`), plus the current text of A1–A4. The model calls no tools and there is no multi-turn loop. The prompt lives in `memory_store/flow.rs`; it says what each of the four entries holds, that every sentence must cite a number, that contact cannot show what others think, that no evidence means leaving it out, and it fixes the JSON output.
- **People list**: Prepare also gives the model a list of the people the user deals with (name, channel, their and the user's message counts, last day), built from the chats and mail of the blocks in the call, each with two citable messages; A3 is written from it.
- **Incremental runs are not refused**: an old entry's own evidence counts as citable in this run when the event still exists unchanged and is readable by the reader (for a cloud model, from an authorized source), together with the blocks' evidence; old sentences keep their old citations. Old sentences whose evidence is gone are marked in the prompt, and keeping one needs new evidence from the new readings. An entry whose old version became unavailable because blocks were recut can be rewritten whole. While a block is recut and its new reading is pending, entries stay shown: only whether the reader may still see the block's events counts, not whether the new reading is invalidated.
- **Complete**: the core maps numbers back to evidence references, drops sentences with no citation, assembles entry drafts for A1–A4 and publishes through the existing stage and finish calls (`stage_memory`, `finish_memory_run`); the checks on provenance, audience and protected entries are unchanged. A rejected entry is only counted. All block jobs of the batch finish together.
- **One batch at a time**: every batch rewrites the same four entries, so one batch runs at once (also with a cloud model); parallelism inside a batch comes from reading many blocks in one call.
- **Large blocks**: a block with more than 256 events from one source is no longer excluded; progress records an evenly sampled 256, the reading itself is unaffected.
- **Scope**: this version writes four kinds of insights (A1–A4): roles, current work, people you deal with, and who is waiting on whom. Structured observations and ongoing work threads are not implemented. Each batch's counts (blocks, entries accepted and rejected, sentences, sentences with a citation) are kept under `memory.flow/1:<run>`.
- **Models on this Mac**: a loopback model no longer has to be Ollama; a non-loopback one must be HTTPS and source-approved.


<a id="publication"></a>

## Accounting and publication

Model calls go through the core's budget and accounting (`ai_calls`, the job's `cpu_ms`); the power gate, source authorization and money limit are the same as for other background jobs, and after the user clicks "Start organizing" the job is admitted like Run Now (see [Fresh start and the first processing run](fresh-start.en.md#first-run)). After validation, one publication saves the real object revisions, the change note, the job's end state and the watermarks of the sources involved; cancelled, stale and refused entries leave nothing staged. Each batch's counts are stored under `memory.flow/1:<run>`.

<a id="delivery"></a>

## Data the core can deliver

- The core's Today query returns accessible threads, change notes, open commitments, and coverage gaps. A closed day's review reuses cited main claims from its block readings. Empty days have no review. See the [UI spec](design-system.en.md#timeline-lanes) for the current Mac page.
- Today fits the client's per-result limit: the other sections are computed first and the activity blocks take the remaining budget. Each block carries its first 12 references (`ref_count` is still the total; `day_blocks` returns them all), and further blocks continue through `day_blocks` from `next_cursor`. Gaps merge per step when they overlap or lie within a minute, spans under five minutes drop, and at most 20 remain. A gap without an end ends when the same source records anything else (the ledger counts it the same way), so it no longer carries into later days.
- <a id="today-glance"></a>A client that may read text also gets a model-free `glance` on Today: the day's total foreground app time, seconds for the top five apps, prompts written to AI and mails received. Activity blocks carry `apps` (seconds for the block's top three apps), and a block organizing has not named carries `label` (the block's longest app plus its most frequent window title, as "App · window", the title cut at 48 characters). App time uses the same calculation as `overview`, from raw focus switches and window titles, so it exists as soon as they are recorded without waiting for background work; everything is read through the caller's scope. The vertical homepage is in the [design](../design/today.md#today).
- <a id="day-timeline"></a>The Today timeline also reads `day_timeline(date, cursor?)` (App only): one row per block of the day, without references: times, `read`, the name `title`, the main line `main`, `steps`, `outputs` (kind and sentence), `pending`, `side` (topic and count); with text access it adds `label` and `apps`. A page holds at most 96 blocks within the result limit and gives `next_cursor` when more remain; `organized_until` is the end of the day's last read block, for "organized up to" in the toolbar.
- <a id="status-glance"></a>The App-only `status_glance` gives the menu bar and floating ball the three things they show at a glance, all written for people: `organized_until` (the latest end among today's blocks that have a main line, no later than now; the panel says "Organized up to 15:20"; empty when today has none); `next` (the next thing: a calendar event starting within 30 minutes, or begun within 10 and not over, with its title, start and up to three attendees; with no meeting, the latest person and thing waiting on you, an open `owner=self` commitment, with `who`, `title` and `since`; empty when neither); `latest` (today's most recent block: start, end, name, main line, and the top three apps' names and bundles). The name is organizing's `title`, else "App · window" by the same rule as `label`; `main` is empty without a main line. Blocks are filtered through the caller's scope; events go through the same calendar snapshot and source checks as Today. The App only formats times as "16:00" and "in 28 minutes".
- Meeting preparation requires opted-in calendar capture and a fresh, complete EventKit snapshot. The core shows confirmed attendees for a current, upcoming occurrence only when it can verify the source revision. A reschedule, cancellation, source revocation, expired snapshot, or missing revision withdraws the briefing. A currently authorized schedule can still be shown.
- Actionable meeting preparation and confirmed upcoming deadlines are available as pull-based attention items. Each occurrence and timing has a stable ID. The app exposes up to two new items per local day. Categories can be muted.
<a id="collaboration"></a>

## Working With Me

- New edits start private. When the owner explicitly chooses to share an edit with allowed external AI, clients with access to its sources can read that revision. A later edit needs its own choice. Working With Me previews use selected current, edited and shareable entries, with general instructions when none qualify. Changes to the preview require confirmation, and revocation or another edit withdraws affected published text in the core.
- From About Me, open Working With Me to preview and publish, then install, update or remove the file in a chosen folder. The app rechecks the publication before writing. After revocation the user can manage the installed copy from the same screen. The app preserves a same-named file that the user has edited manually.
- Implementation: [core read and write operations](../../core/crates/candid-store/src/query/context_delivery.rs), [Mac entry point](../../apps/macos/Sources/Candid/Views/Home/HomeRootView.swift), and [file operations](../../apps/macos/Sources/Candid/Views/Context/ContextProfileInstallation.swift).

<a id="open"></a>

## Pending work

- Health, finances, and family are excluded from long-term insights by default in the selected design. Per-domain opt-in and enforcement in the core are pending. [Scope of insights](../understanding.md#not-asked)
- Cross-source meeting topics and prior agreements, recipient-specific collaboration context, week and month deliverables, and multiple-choice triggers remain pending. Unknown or expired question submissions are denied.

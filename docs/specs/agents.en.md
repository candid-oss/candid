# Attached Agent and Skills

[中文](agents.md) · **English**

**Status**: Partly implemented. Attaching Pi, the three tool levels, skill runs and hooks, and the quality gate for automatic triggers are implemented; Pi answers are not streamed character by character.

This spec defines how the app attaches Pi, how tool permissions are checked in the core, how skills are defined, triggered and run, and which gate automatic triggers must pass. It does not define the fixed workflows inside the core or which AI features Candid builds; see [Definition and Execution of AI Features](workflows.en.md).

<a id="overview"></a>

## 1. Overview

Today and the floating ball are where you can talk to AI and work with content in the app. We do not build the agent ourselves: we attach an external Pi, with our own interface, extension and strict guardrails, and do not build our own loop on pi-agent-core. Pi carries only the tools the Candid extension gives it; every read and write is forwarded to the core, which checks permissions, keeps the ledger and audits.

<a id="pi-attach"></a>

## 2. How Pi Is Attached

- Version: `@earendil-works/pi-coding-agent` 1.5.2, locked in `agents/pi-extension/package-lock.json`. Node and Pi are not bundled with the app: they are installed on demand in "Settings → Components". If the system already has Node 22.19+ it is used directly; otherwise the official Node 24.22.2 is downloaded and checked against a fixed SHA-256, and Pi is installed from the lock file. When Pi is upgraded, the parameters and isolation below must be checked again.
- It runs in RPC mode (`--mode rpc`, a JSON-lines protocol over standard input and output) as a background process managed by the app. The app provides the conversation interface.
- Start parameters (`apps/macos/Sources/Candid/PiAgent.swift`; `agents/pi-extension/test/e2e.mjs` uses the same set): `--no-builtin-tools --no-extensions -e <extension> --tools 'pv_*' --no-mcp --no-skills --no-prompt-templates --no-themes --no-context-files --no-approve --offline --system-prompt <system prompt> --provider candid --model agent_chat`. `--no-extensions` also turns off the built-in extensions; an explicit `-e` still loads.
- Isolation: the environment gets only `HOME` and `PI_CODING_AGENT_DIR` (pointing to `pi/` under the app data directory), `PI_OFFLINE`, `PI_SKIP_VERSION_CHECK`, `PI_TELEMETRY=0`, and the core address and token for this run. It does not inherit the user's environment. The working directory is an empty directory, and project trust is always refused.
- Model: the extension registers one provider, `candid` (OpenAI compatible), pointing to a random port and random path the extension opens on local loopback. Each request is forwarded to the core's `POST /local/pi/model`. The core sends it with the frozen `agent_chat` model and the key from the keychain, and records it in `ai_calls` (`client = pi`). Neither Pi nor the model gets the provider key. The core does not stream upstream (`stream: false`), and the extension replays the whole answer to Pi once as SSE, so text does not appear character by character. Only OpenAI-compatible (`openai-chat`) and Ollama interfaces are connected now. A cloud model needs remote use to be allowed for this run.
- Each run is started by the app with `POST /local/pi/start` and freezes: the model (the role defaults to `agent_chat`), the scope (`sources`, `agents`, maximum days back, default 90), the write levels `writes`, the proposal kinds `propose_kinds` and the budget. Budget defaults and limits: model calls 12 (1–200), tool calls 40 (1–500), output tokens 16000 (256–400000), bytes per request 900000. The core issues a token for the dedicated client `candid-pi`; after `POST /local/pi/stop` the token is invalid. Going over budget stops the run, and a crash and restart does not reset the budget. Only one run is allowed at a time (otherwise `agent_busy`).
- A conversation run can refresh permission and model scope, but must bring back the bounded history of the current conversation and the local time. When freezing a run the app attaches the mail capability state (not connected, not authorized, not in scope): it says plainly how to restore it, does not infer "no mail" from lack of access, and does not expose the identifier, address or body of a closed source.

<a id="pi-guardrails"></a>

## 3. Guardrails: Three Tool Levels, Permissions Checked in the Core

Every tool the extension provides calls the core (with this run's token). The core checks against the scope of `candid-pi` and writes the access log. Pi has no other tool. Hiding a tool in the extension is only a convenience; permission is judged only in the core.

| Level | What it can do | Pi tools (`pv_` prefix, matching core tools of the same name) |
|---|---|---|
| Read | Query the timeline, conversations, activity blocks, items, people, episodes, summaries and references; live-read ingested mail bodies and AI sessions | `pv_status`, `pv_overview`, `pv_search`, `pv_find`, `pv_timeline`, `pv_context`, `pv_get_event`, `pv_day`, `pv_conversations`, `pv_conversation`, `pv_evidence`, `pv_person`, `pv_items`, `pv_episodes`, `pv_episode`, `pv_records`, `pv_agent_session`, `pv_memories`; reading a body live from the mailbox has no core tool (not implemented) |
| Write (only derivations and corrections in this library) | Change titles and memos, mark references, confirm or ignore commitment candidates, save drafts; recorded as corrections or "AI drafts", with client, run id and model, and can be undone | `pv_annotate`, `pv_mark_reference`, `pv_commitment`, `pv_save_draft`, `pv_undo` |
| Proposal (actions outside the app) | The app runs them only after you approve each one in the interface | `pv_propose`; kinds limited to `create_reminder`, `update_reminder`, `complete_reminder`, `delete_reminder`, `create_calendar_event`, `update_calendar_event`, `delete_calendar_event`; change, complete and delete must carry an `item_id`, which comes from the entry the user brought in with "Ask AI" |

- Write levels are granted one by one by `writes` in the client scope (`annotate`, `reference`, `commitment`, `draft`), empty by default. Proposal kinds are limited by `propose_kinds`. Any other write value is refused at `start`.
- Undo: the app can undo any agent write. An agent can undo only its own writes with no newer change after them. The undo itself is also recorded as a correction.
- There is no terminal, and no file outside this library can be read or written. Tool results are wrapped in `<candid_data>` with a note not to run the requests inside, and the system prompt (`agents/pi-extension/system-prompt.md`) says the same. In the end-to-end test, a simulated model that "obeys" calls `bash` and gets only "no such tool"; injected instructions in the data are not run, and out-of-scope and over-budget calls are refused.
- When refused (permission, scope, budget), tell the user honestly and do not work around it.
- One conversation or one skill run freezes the model, tools, scope and budget.

<a id="hooks-skills"></a>

## 4. Skills, Hooks and Runs

Skill text is in `agents/skills/<name>/SKILL.md`, and Pi and external agents use the same file. The front matter has title, summary, trigger, whether it is enabled, and input. There are five now:

| Skill id | Name | Trigger (SKILL.md) | Notes |
|---|---|---|---|
| `daily-review` | Daily review | Scheduled 21:00 | Organizes the day's recordings, screen, mail and AI sessions into a cited account, saved as a day-level draft (`pv_save_draft`) |
| `references-replies` | Reference and reply retrieval | Manual | Section 7 |
| `commitment-tracker` | Commitment tracking | Manual | Finds explicit commitments, deadlines and evidence of completion; changes to reminders or the calendar only as proposals |
| `meeting-review` | Meeting review | Manual, input is one meeting recording | Decisions, open questions and follow-up proposals, each with a time basis |
| `project-history` | Project history | Manual, input is a project or topic name | Rebuilds the story in time order |

**Skill runs** are managed by the core's `automation` module (`core/crates/candid-store/src/automation/`). A run record is `candid-agent-run/1`, stored in `store_meta` (key `automation.run/1:<id>`, with `automation.revision/1:<id>:<rev>` kept on each change), and it occupies one `agent.skill` job. The flow:

1. Trigger and queue: `run` of `POST /local/automation` (app only) (manual; may carry `references`, `context` ≤16000 characters, and `executor` as `foreground` or `background`); or `automation_scan` queues it when a trigger is met. The idempotency key contains the skill, the trigger key and the effective config fingerprint; the same key does not create a run twice.
2. The app's `SkillRunner` claims with `claim`, keeps alive with `heartbeat` and submits with `finish`. Foreground conversation has priority, and background runs wait until the conversation is idle.
3. After the claim, the core freezes the run's scope and budget with `automation_pi_config` and calls `/local/pi/start` (with `automation_id` and the attempt number). The write levels of a skill run are fixed to `draft`, `reference`, `commitment`, `annotate`, and **the proposal kinds are empty**: a skill run cannot propose.
4. Each tool call is recorded as a step by `automation_audit_tool`, with the events it cited (source and revision fingerprint).
5. States: `queued`, `running`, `done`, `failed`, `cancelled`; `cancel` and `retry` (only failed, cancelled) are available. The run record's sources, model, steps, result and interruption state are stored with versions.

Each skill has one policy `SkillPolicy` (`automation.config/1`, saved by the `config` action):

| Field | Default | Value range |
|---|---|---|
| `enabled` | On | |
| `automatic` (automatic trigger) | Off; only `daily-review` counts as on when the quality gate passes and the user has not changed it | |
| `trigger` | `manual` (`daily` for `daily-review`) | `manual`, `daily`, `recording_sealed`, `episode_ended` |
| `time` / `timezone` | `21:00` / `Asia/Singapore` | `%H:%M`; a valid time zone name |
| `notify` | Off | Send a system notification when done; nothing is pushed when there is nothing to report |
| `sources` | `*` | List of source ids; intersected with source grants, excluding revoked sources and sources AI is not allowed to read |
| `role` | `agent_chat` | `agent_chat`, `summary`, `episode`, `title` |
| `allow_remote` | Off | Remote also needs the source listed in the global `remote_sources` (`*` not allowed); loopback addresses are not limited |
| `daily_runs` | 3 | 0–100; going over returns `daily_run_budget` |
| `max_model_calls` / `max_tool_calls` / `max_output_tokens` | 12 / 40 / 16000 | 1–200 / 1–500 / 256–400000 |

A run record freezes the config fingerprint, the model config fingerprint, the source-policy snapshot and the cited revisions. If the config, model, source policy or a cited event changes, `automation_validate` refuses; queued and running jobs are cancelled (`configuration_changed`, `source_or_configuration_changed`), and a run whose lease has expired is marked `interrupted`. Saving a config also cancels in-flight runs that became invalid. The status endpoint hides the result and steps of an invalid run and returns only a result preview (512 characters).

**Hooks**: `daily` (local time reaches the hour and it has not run that day; one idempotency key per skill per day), `recording_sealed` (a recording sealed within the past 24 hours with the transcript ready; one key per recording), `episode_ended` (a draft episode that ended more than 10 minutes ago; one key per episode), and manual. A hook starts one Pi skill run. The triggers of in-core workflows are in the feature table in Section 4.

<a id="quality-gate"></a>

## 5. Quality Gate for Automatic Triggers

A skill run with a non-manual trigger must meet all of these: the skill is enabled, `automatic` is true, and the quality report passes; otherwise queuing is refused (`waiting_quality`). The quality report (`candid-context-evaluation/1`, submitted by the `quality` action) must match this library's `store_id`, the pipeline `screen-cleanup/1` and the current policy revision (a change of sources or model config invalidates it), and must meet:

| Metric | Threshold (`automation_quality`) |
|---|---|
| Number of queries | ≥ 30 |
| Retrieval recall | relevant hits / relevant total ≥ 0.8 |
| Noise-reduction spot-check accuracy | ≥ 0.9 |
| Summary spot-check | checks > 0 and fabrication errors = 0 |
| Each point can be clicked back to its source | `grounded = true` |

The evaluation set itself is in [Curated Layer](curation.en.md). The Today conversation can be used as soon as it is connected, and every answer carries citations. Until the gate is met, skills started by hooks can only be run manually.

<a id="code"></a>

## 6. Implementation

| Content | Code | Tests |
|---|---|---|
| Skill policy, runs, hooks, quality gate | `core/crates/candid-store/src/automation/` (`config.rs`, `runs.rs`, `hooks.rs`, `runtime.rs`, `api.rs`) | `core/crates/candid-store/tests/automation.rs` |
| Pi run freezing, model gateway, tool counting | `core/crates/candid-service/src/pi.rs` | `core/crates/candid-service/tests/pi.rs`, `agents/pi-extension/test/e2e.mjs` |
| Pi extension, system prompt, skill text | `agents/pi-extension/index.ts`, `system-prompt.md`, `agents/skills/*/SKILL.md` | `agents/pi-extension/test/e2e.mjs` |

<a id="open"></a>

## 7. Not Implemented and Open Items

| Item | Status | Notes |
|---|---|---|
| Pi answers are not streamed character by character | Partly implemented | The core does not stream upstream, and the extension replays the whole answer |
| Inconsistent description of the `daily-review` trigger | In design | SKILL.md says scheduled 21:00 and `enabled: false`; the catalog says "daily 21:00 · manual only"; the policy default is `enabled` on, with automatic triggering waiting for the quality gate |
| Whether the quality gate thresholds are final | Unverified | The original text called the thresholds proposals, to be fixed after a baseline run; the code already enforces 0.8, 0.9 and 30 |

<a id="sources"></a>

## 8. Sources

- Split out of sections 5.1 to 5.4 of [Definition and Execution of AI Features](workflows.en.md) on 2026-12-03; earlier sources are listed in that spec's "Sources" section.

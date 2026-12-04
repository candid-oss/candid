<a id="local-channel"></a>

# Local Channel Endpoints

[中文](local-channel.md) · **English**

**Status**: implemented.

This spec lists the endpoints on the core's local channel (Unix socket), used by the App and the local command line. The query tools themselves, clients and authentication are in [Query API](query.en.md).

The local channel (`/local/…`, plus `/health` and `/v1/…`) is served only on the Unix socket. The list is compiled from `core/crates/candid-service/src/local.rs`, `pi.rs` and `agenda.rs`, and **has no snapshot guard yet** (see [Section 11](query.en.md#open)). Unless stated otherwise, a request with a token returns 403 `internal_only` (external clients cannot use them).

| Path | Method | One-line purpose |
|---|---|---|
| `/v1/<35 tools>` | POST | Query tools; no token means the app, a token means that client |
| `/v1/app_*` (12: `app_person_correct`, `app_people_candidates`, `app_activities`, `app_activity`, `app_day_shots`, `app_media`, `app_recognition`, `app_pending_recognition`, `app_ocr`, `app_frame_changes`, `app_retention_count`, `app_day_counts`) | POST | Read and write tools for the app's own use; internal clients only |
| `/v1/<agent write tools>` (6, see Section 8) | POST | Agent write tools; the app uses no token, Pi uses its own run token |
| `/health` | GET | Process, library and endpoint identity |
| `/local/status` | GET | Sync phase, event count, recent changes, issues, last check |
| `/local/events` | GET | Change push: newline-delimited JSON (`hello`, `status`, `data`, `clients`); the connection stays until one side closes; at most 8 subscribers |
| `/local/clients` | GET | Registered clients and recent use |
| `/local/clients` | POST | Register a client with optional `context_writes`; returns a one-time token and setup snippets |
| `/local/clients/revoke` | POST | Revoke a client (the "local command line" cannot be revoked, 409) |
| `/local/sync` | POST | Trigger one sync now (202) |
| `/local/verify` | POST | Check the desktop ledger against the timeline |
| `/local/sources` | GET / POST | List sources / register by kind and name (reuse if it exists) |
| `/local/ingest` | POST | Submit one `IngestBatch` (see [Connectors](connectors.en.md)); a desktop batch requires the direct-write cutover to be done (otherwise 409 `cutover_pending`) |
| `/local/desktop/cutover` | POST | Import the rest of the desktop ledger and switch to direct writes |
| `/local/desktop/legacy-preferences` | GET | Read the capture settings kept in the ledger |
| `/local/desktop/delete` | POST | Delete by activity or record id (tombstone) |
| `/local/desktop/retention` | POST | Delete desktop records before `before_ms` |
| `/local/desktop/free-space` | POST | Drop the oldest screenshot blobs to a target byte count |
| `/local/ai-conversations` | POST | App-only conversation list, search, reads, revision-checked writes, legacy import and local citation resolution |
| `/local/agents` | GET | Grant settings and stored counts of AI session sources |
| `/local/agents/consent` | POST | Save an agent's grant (can delete stored content at the same time) |
| `/local/agents/query` | POST | Live-read AI sessions as the app (same as the `agent` tool) |
| `/local/connectors` | GET / POST | Connector management (list, grant, update, revoke, sync, secrets, levels) |
| `/local/power` | POST | Power reports, the Background Processing pace, status, and the gate and accounting for the platform layer's own background work (see [Models](models.en.md#power)) |
| `/local/media` | POST | Media management commands (app); library cards in [Library](library.en.md) |
| `/local/jobs` | POST | Job management commands (app) |
| `/local/records` | POST | Record management; with a token only `action=query` is allowed |
| `/local/models` | POST | Model setting commands |
| `/local/models/authorize` | POST | Authorize one model call |
| `/local/models/complete` | POST | Run one model call. Returns text, usage, call ID and the provider's `finish_reason` and `served_model` when available |
| `/local/workflows` | POST | Workflow commands |
| `/local/compose` | POST | Generate a reply draft from the user's history |
| `/local/automation` | POST | Skill and automation management commands |
| `/local/screen` | POST | Screen-related commands |
| `/local/speech` | POST | Built-in speech model status, download, cancel, delete and transcription-engine choice (see [Speech](speech.en.md#channel)) |
| `/local/speech/transcribe` | POST | Floating-ball voice input: WAV in, text out; `?preview=1` for previews; 4 MB body limit |
| `/local/voiceprints` | POST | Voiceprint management commands |
| `/local/context` | POST | Read context and submit feedback as the app. Send a flat request with an `action` field. The app shares responses and audit with the external tools. An authorization header returns 403 `internal_only`. |
| `/local/agenda` | POST | The "Today" column: decisions on pending proposals, commitment candidates, items and memos (see [Section 7](query.en.md#proposals)) |
| `/local/pi/start`, `/local/pi/stop`, `/local/pi/idle` | POST | Start, stop and idle a Pi run |
| `/local/pi/run` | GET | Current run state |
| `/local/pi/model` | POST | Pi's model gateway: one chat completion with the model frozen for the run; accepts only Pi's run token |

With `include_organized: true`, `app_recognition` adds an `organized` list of messages and excerpts directly linked to the selected screenshot event. Each entry requires current access to all of its sources. The list is ordered by time and limited to 64 entries, with up to 2,048 characters of text per entry. Recognition jobs keep the default and read only recognition results.

There are 35 `/local/…` paths (including `/local/events`), plus the groups `/health` and `/v1/…`. Command endpoints dispatch by `action`, with the full action lists in their handlers.

<a id="local-organization"></a>

## Organization setting

The app uses `POST /local/workflows` over the local socket to read and write the [organization setting](workflows.en.md#organization-setting). Both actions are app-only.

| Request body | Response |
|---|---|
| `{"action":"organization"}` | `{"enabled":true}` or `{"enabled":false}` |
| `{"action":"set_organization","enabled":false}` | `{"enabled":false,"changed":true}`. An identical setting returns `changed: false`. |

Writes require a Boolean `enabled`. An invalid type returns 400. A change publishes `data` and `power` events.

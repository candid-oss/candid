# AI Session Connectors

[中文](agent-transcripts.md) · **English**

**Status**: Implemented. Three adapters: Codex, Claude Code and pi.

This spec defines the reference connectors: how the local session files of AI agents such as Codex, Claude Code and pi are read, what is ingested and what is only read live, and the consent switches. It was split out of [Connectors and the ingest protocol](connectors.en.md); the ingest protocol itself, ingest connectors and mail are in that spec.

<a id="overview"></a>

## 1. Overview

**Principle**: **what you say is ingested; the AI's replies retain stable source references.** Replies and tool output are read from authorized source files. At 30 days, Candid returns a compact, redacted summary and the same citation. With Read and Include in activity both enabled, Codex and Claude Code summaries can still be read after the source file is gone. Candid leaves the agents' own files untouched. After "Include in activity" is turned on, the messages you send, session start and end, and work summaries are written to the timeline library. The timeline's "AI interaction" (「AI 交互」) row, search and curation use them.

**One connector per agent, three switches authorized separately, all off by default** (`AgentConsent`; turning on "Include in search" or "Include in activity" without "Read" is refused, with the error `read_required`):

| Switch | When on | When off |
|---|---|---|
| Read (「读取」) | When you or an authorized client opens a session, the connector reads that session live | The connector reads no file of that agent (it only checks whether the directory exists, for the "discovered" hint) |
| Include in search (「纳入搜索」) | `search` queries that agent's conversations live, and merges the results with results in the library (needs "Read" first) | Search does not touch that agent |
| Include in activity (「纳入活动」) | Incremental sync: the messages you send are written as `ai.prompt`, each AI round of work as `ai.work`, and the session as an `agent_session` thread (needs "Read" first) | No event is written. When turned off, it asks whether to delete what was already written |

`policy_json` of a `kind='agent.transcript'` source (fields and defaults follow `AgentConsent`):

```jsonc
{
  "version": 1,
  "agent": "codex",                       // codex | claude_code | pi (the AGENTS constant in code)
  "read": false,
  "search": false,
  "activity": false,                      // include in activity: write ai.prompt / ai.work
  "prompt_max_chars": null,               // configurable; the engineering default is no limit. 4000 chars is still a pending proposal
  "paths": ["~/.codex/sessions"],         // default paths, which the user can change
  "exclude": {"projects": [], "sessions": []},   // exclude by project directory or session
  "content": {"user": true, "assistant": true,
              "tool_calls": "name_only",  // none | name_only
              "tool_output": false, "reasoning": false}
}
```

**Connector interface** (all read-only; except for `sync`, results are not stored on disk):

| Ability | Description | Switch needed |
|---|---|---|
| `describe()` | agent ID, display name, default paths, supported format versions | — |
| `detect()` | Whether the default path exists and whether the format version is recognized. It looks only at directories and file headers, and does not read conversation content | — |
| `sessions(range, project?)` | Lists the sessions in the time range: reference, start and end time, project directory, title (if the source file has one), number of turns, usage total | Read |
| `read(ref, cursor?, limit)` | Reads the messages of one session in order: time, role, text (filtered and truncated by the `content` settings), tool names | Read |
| `search(q, range, project?, limit, deadline_ms)` | First narrows to the relevant session files by time and project, and then searches. When a limit is exceeded, it returns partial results marked `limited` | Read + Include in search |
| `usage(range)` | Computes that agent's token usage live | Read |
| `sync(cursor)` | Reads incrementally by session file and offset, and produces `IngestBatch`: `ai.prompt`, `ai.work` and `agent_session` threads | Read + Include in activity |

- **Reference format**: `agent:<agent>:<session key>`, and at message level `#<message identifier>` is added. When there is no message identifier, a stable reference is built from the source record and its order of appearance. The session key uses the source file's own stable identifier (Codex uses `session_meta.id`, which matches the UUID in the normal rollout file name; Claude Code uses `sessionId`; pi uses the session header `id`).
- **Not stored on disk**: outside `sync`, session body text is used only in the memory of that read. The access audit stores only query parameters and result counts.
- **What counts as "what you say"**: only messages you sent yourself. For Codex, activity ingest requires a native send event or an explicit human-origin mark, and old records without source evidence are for live reading only. Not counted: tool results (recorded with the user role in Claude Code), content injected by the system or tools (reminders, skill text, and the text after a slash command is expanded; only the command name is recorded), context compaction summaries, and messages forwarded from other sessions. Each adapter is covered with synthetic samples.
- **Order across files**: fragments of the same session are first merged and then used to generate prompts and work, sorted by source time. The checkpoint and the session result commit in the same transaction.
- **Ingest rules**: `source_key` is the message-level reference `agent:<agent>:<session key>#<message uuid>`, so repeated sync does not write twice. A follow-up that comes right after (what is added before the AI has started working) is merged into the same `ai.prompt`. `ai.work` starts at this message and ends at your next message or the last record of the session. When there is new work, it is marked `running`. Only an explicit end signal marks it `done`. It is marked `interrupted` when the next user message cuts in or when it is silent for more than 2 minutes, and later growth can still revise it. `files_touched` counts write targets that have a successful tool result, without duplicates, and an unknown result is marked with `files_touched_complete=false`. `file_targets` is the number of requested targets. Events store only counts. Paths are filtered by the project exclusion rules.
- **Handling of ingested text**: it is redacted by the same redaction as other sources. The part beyond `prompt_max_chars` is truncated, and the full text is still in the source file. Whether external clients can read it follows the scope setting of that source.
- **Safe handling**: new ingestion and live reads use `agents::redact` to mask secret patterns such as `sk-…`, `AKIA…`, and private key blocks. Credentials following `Bearer` are masked even when they are one character long. Mail ingestion uses the same rule. Existing search indexes have yet to be rebuilt with the new rule. Returned text is treated as untrusted data.
- **Discovery and adapters**: the connection page lists the agents found on this machine ("Discovered, not authorized" (「已发现，未授权」)). An agent with no adapter shows "Not supported yet" (「暂不支持」), and the format is not guessed.
- **Source files cleaned up**: reply text can then no longer be read, and Candid retains only consented summaries. What you said and the work summaries already ingested are not affected, and the app shows "The reply is no longer in the source file" (「回复已不在源文件里」).
- **Tests**: no files are read when the switch is off; only content within the authorized scope is read; results are not stored on disk; an unknown format is refused.

First agent adapters:

| agent | Default path | Format notes | Status |
|---|---|---|---|
| Codex | `~/.codex/sessions/**/rollout-*.jsonl` | Each line has `timestamp`, `type`, `payload`; messages, tool calls, `token_count`. The session title is the last `thread_name` for the session in the sibling `session_index.jsonl` | Implemented |
| Claude Code | `~/.claude/projects/*/*.jsonl` | Each line has `type`, `message.role`, `timestamp`, `sessionId`, `cwd`; `custom-title` is the title | Implemented |
| pi | `~/.pi/agent/sessions/--<path>--/*.jsonl` | First line `{"type":"session","version":3,…}`, entries have `id`, `parentId`, and messages carry `usage` | Implemented |
| WorkBuddy, dsh, etc. | To be confirmed | Samples are needed to confirm the format | Not implemented; to be added when samples exist |

The source file format is controlled by the other tool, with no version promise. Parsers recognize by version. When an unrecognized format is met, a clear error (`invalid_session`) is returned for that file, and it is neither guessed nor skipped. A failed file is not retried until its size or modification time changes.

<a id="code"></a>

## 2. Code

| What | Code | Tests |
|---|---|---|
| Session reading, consent, incremental sync, secret masking | `candid-store/src/agents/` | `candid-store/tests/agents.rs`, `agent_tools.rs` |

<a id="open"></a>

## 3. Not implemented and open

| Item | Status | Notes |
|---|---|---|
| The 「AI 交互」 (AI interaction) row on the timeline | Unverified | The UI is in `apps/macos/Sources/Candid/Views/Home/AIInteractionTimeline.swift`; what it shows is not checked |
| The `prompt_max_chars` limit; a "pin" session action | Design | No limit now; 4000 characters is still a proposal |
| Adapters for WorkBuddy, dsh and others | Not implemented | Added once samples exist |

<a id="sources"></a>

## 4. Sources

- Section 5 of [Connectors and the ingest protocol](connectors.en.md), split out on 2026-11-26.
- Earlier origin: section 6.2 of [Timeline library, query interface and connectors v1](../legacy/timeline-v1.en.md) (`agent-connectors`).

# ADR-026: Built-in speech, fetched only when the user clicks download

**English** · [中文](026-builtin-speech.md)

**Status**: Decided (2026-12-02). First version implemented: download, verification, process supervision, windowed recording transcription and floating-ball voice input. Voiceprints still live in the external Python service (see Consequences).

## Context

Recording transcription depended on a Python voice service the user deployed themselves (`services/voice/`, listening on `127.0.0.1:8767`). When it was not running, stopping a recording ended in "local model offline or timed out". Setting it up meant adding a `candid-local-voice` model source and assigning it to the `asr` and `diarization` roles, which ordinary users could not find. The 2026-11-12 decision in [ADR-024](024-rust-core.en.md) was "speech is only an external service; the app does not manage model environments".

On 2026-12-02 the owner decided: users no longer install an external voice service; the inference runtime and the models are fetched only when the user clicks Download, never bundled; use an upstream release if there is one; offer three models, SenseVoice, Qwen3-ASR and MOSS (with speakers), plus an external transcription API; floating-ball voice input uses the built-in model in real time.

## Considered options

| Option | Trade-off |
|---|---|
| Keep the external Python service | No core change; users need uv, a virtualenv and launchd, so most never get transcription |
| Bundle the inference runtime in the app | Works out of the box; tens of MB more in the installer, MLX in the release build, unused by many |
| The core downloads the upstream native runtime and models on demand | Installer unchanged, no Python; we maintain download, verification, process supervision and a pinned catalogue |

## Decision

The third option.

- **Runtime**: sglang-omni's native MLX servers (Apache-2.0), taken from the upstream GitHub release `voxt-v2.1.4`, extracting only the needed servers plus `libmlx.dylib` and `mlx.metallib` from `Voxt.app/Contents/Resources/omni/bin/` by exact name. We do not compile it.
- **Models**: SenseVoice, Qwen3-ASR (0.6B 4-bit, 1.7B 6-bit, 1.7B 8-bit) and MOSS, each pinned to a Hugging Face repository and revision, with every file's size and SHA-256. **The download source is selectable** (Hugging Face or ModelScope), verified against the same catalogue, because direct Hugging Face is often slow or unreachable from China. The catalogue is a JSON file inside the core, updated with the app, never auto-upgraded.
- **Network requests only when the user clicks Download**; resumable, verified per file, deleted and re-fetched on mismatch. Files live in a speech directory outside the library (default `<library parent>/speech`), re-downloadable and left out of backups.
- **The core supervises the inference processes**: started on first use on a random loopback port; at most two resident; stopped after 10 idle minutes; priority set when a process starts (low if background transcription started it, which later voice input then reuses); child CPU read and accounted on every call.
- **The core windows recordings**: models with speakers use 10-minute windows overlapping by 1 minute, halved when the model refuses; text-only models use their own chunk size. Results are stitched into one transcript. With no model downloaded the job waits as "waiting for speech model", without errors or retries.
- **One recording is one file**: the app no longer cuts recordings into fixed-length parts.
- **No new model roles**: the transcription choice is a separate speech setting (built-in model or external service), not an `ai_roles` entry; naming still uses `summary`.
- External transcription services (OpenAI-compatible `/audio/transcriptions`) remain an option; `services/voice/` becomes a development and evaluation tool.

This supersedes the transcription part of the 2026-11-12 line in ADR-024 ("transcription, voiceprints and other models are external services"); "the app has no Python dependency" stands.

## Consequences

- The core gains download, verification and supervision code, and a catalogue that must be upgraded together with upstream. If the upstream release moves or disappears, we update the catalogue or host it ourselves.
- Apple-silicon Macs only; other platforms can use an external transcription service.
- Voiceprints (recognizing people) are still in the Python service and were not moved this time; without it, speaker transcripts have anonymous speakers only.
- Window length, per-window time and peak memory are not yet measured on real models.
- Model weights carry their own licences; the settings page shows each model's source before download.

## Affected documents

- [Speech](../specs/speech.en.md)
- [Architecture](../architecture.md)
- [Data locations and migration](../data-migration.md)
- [Bundled voice v1](../archive/bundled-voice-v1.md)
- [Experience reset, section 4](../archive/experience-reset.md#voice)

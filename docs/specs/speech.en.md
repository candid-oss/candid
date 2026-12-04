# Speech

**English** · [中文](speech.md)

**Status**: Partly implemented. Downloading, verifying and supervising built-in models, windowed recording transcription, floating-ball voice input and external transcription services are implemented; voiceprints are still in the external Python service; window lengths are not measured on real models.

This spec says who transcribes recordings and floating-ball voice input, and how: getting and running built-in speech models, external transcription services, how a recording is windowed and stitched back into one transcript, and how voice input shows text live. It rests on [ADR-026](../decisions/026-builtin-speech.en.md). General model-call rules are in [Models](models.en.md); recognizing speakers and voiceprints are in [People and items](people-items.en.md#speaker-labeling).

<a id="engines"></a>

## 1. Two engines

| Engine | What it is | Speakers |
|---|---|---|
| Built-in model | A speech model the core downloads and runs locally, one of three | MOSS yes; SenseVoice and Qwen3-ASR (three quantizations) text only |
| External transcription service | The OpenAI-compatible `/audio/transcriptions` endpoint of a service connected in Settings → AI | Text only |

- The choice is stored in the library as `speech.settings/1`: `{"use":"builtin"|"external","model":<built-in model>,"external":{"provider_id","model_id"}|null}`. A new library defaults to built-in MOSS; nothing runs before it is downloaded.
- The transcription mode follows the engine: built-in MOSS is `conversation` with speakers, everything else is text-only `quick`. Users no longer pick a mode separately.
- The speech choice is not a model role and takes no `ai_roles` entry. Recording titles and summaries still use `summary` (see [Models](models.en.md#roles)).
- An external service must be enabled. An address outside loopback also needs approval for the recording's source, such as imported audio, microphone or system audio. The core rechecks approval and the spending cap before each window. A zero cap pauses remote calls. With a positive cap, the job waits when text-token prices cannot bound a duration-based charge. Completed windows remain in the existing checkpoint.

<a id="builtin"></a>

## 2. Built-in models

### 2.1 Catalogue

The catalogue is `core/crates/candid-service/src/speech/catalog.json`, updated with the app and never auto-upgraded. Every file has its path, size and SHA-256.

| Item | Source | Download |
|---|---|---|
| Runtime | sglang-omni native MLX servers from the upstream GitHub release `voxt-v2.1.4` (Apache-2.0); only the needed servers plus `libmlx.dylib` and `mlx.metallib` are extracted, by exact name | About 66 MB, fetched with the first model |
| SenseVoice | `mlx-community/SenseVoiceSmall`, pinned revision | About 0.94 GB |
| Qwen3-ASR 0.6B · 4-bit | `mlx-community/Qwen3-ASR-0.6B-4bit`, pinned revision; smallest and fastest, preferred for floating-ball voice input | About 0.71 GB |
| Qwen3-ASR 1.7B · 6-bit | `mlx-community/Qwen3-ASR-1.7B-6bit`, pinned revision | About 2.04 GB |
| Qwen3-ASR 1.7B · 8-bit | `mlx-community/Qwen3-ASR-1.7B-8bit`, pinned revision; more accurate with accents and names | About 2.47 GB |
| MOSS | `OpenMOSS-Team/MOSS-Transcribe-Diarize`, pinned revision | About 1.83 GB |

The quantizations are the ones Voxt uses (the three Qwen3-ASR sizes). MOSS is offered only as the official build: the community 4-bit and 8-bit conversions were tried and the runtime does not accept them (the adapter's tensor names have an extra `layers.`; after fixing that, transcription still fails, cause not found), so they are not offered. SenseVoice has no smaller MLX build.

Apple-silicon Macs only; elsewhere the download button is disabled and only external services are available.

<a id="download"></a>

### 2.2 Download, verify, delete

- **The download source is a choice**: Hugging Face or ModelScope, changed in the "Download source" row of settings; a choice the user made is never overwritten, and on a Chinese-language system the first visit picks ModelScope. Measured on one machine: ModelScope about 16 MB/s, hf-mirror about 1.7 MB/s, direct Hugging Face often unreachable; the 2.47 GB model downloaded in 275 seconds from ModelScope. Both sources serve identical files (every catalogue SHA-256 was checked), so a file is verified against the same catalogue whichever source it came from, and what was already downloaded can continue after switching. The catalogue gives each model's repository name on the mirror (MOSS is `openmoss/MOSS-Transcribe-Diarize` on ModelScope). Download requests carry a generic client name (`candid-core/<version>`); ModelScope's download CDN refuses requests without one.
- **Network requests happen only when the user clicks Download.** Downloads are registered as job kind `speech.download` (light), run on a background thread and account CPU.
- Downloads resume with HTTP Range. The core checks the returned start offset and total size before appending. It also checks the file size and SHA-256. A mismatch discards that file and asks the user to retry.
- Once every file passes, a `.verified` marker is written; afterwards only the marker and file sizes are checked, hashes are not recomputed.
- Progress reaches the app as the change-feed `speech` event. Cancellation and connection interruptions preserve partial files for the next download. Verified models are ready to use.
- Wait for downloading, loading or transcription to finish before deleting a model. Deletion stops its idle server and removes its partial downloads. The runtime can be removed once there are no models and no active downloads.
- Files live in a speech directory outside the library: `CANDID_SPEECH_DIR`, else `<library parent>/speech`. They can be downloaded again, and backups and library moves leave them out (see [Data locations and migration](../data-migration.md)).

<a id="supervision"></a>

### 2.3 Process supervision

- A model's server starts the first time it is needed, on a random loopback port; reading the ready line from stdout completes start-up, and no ready line within 5 minutes is a failure (`speech_start_failed`).
- At most two stay resident; when full, the least-recently-used idle one stops. A server idle for 10 minutes stops (one deadline wait per server, no polling).
- For background transcription the server runs at low priority (nice 10); priority is set when a process starts: one started by background transcription stays low until it idles out and later voice input reuses it (seen on a real run; voice input takes about 50–150 ms per request, so the effect is small, and per-request switching is not built).
- `DYLD_*` variables are removed when starting a server. When the core exits it asks servers to exit and kills them after 5 seconds.
- After each request the child's CPU time is read and recorded in the job's `cpu_ms`.

<a id="recording"></a>

## 3. Recording transcription

- **One recording, one file**: the app writes a single file while recording and imports it as one library item.
- Stopping a recording queues one `speech.recording` job (heavy; local models wait for the power gate, see [Models](models.en.md#power)).
- **When the chosen model is not downloaded** the job waits as `waiting_speech_model`; the UI shows "waiting for speech model" and a "Download speech model" button, with no error and no retries. When a download finishes or the choice changes, the job is judged again automatically.
- **Windows** (`speech/recording.rs`):
  - With speakers: 10-minute windows overlapping by 1 minute; when the model refuses (`speech_rejected`) the window halves, down to 2 minutes. The output-token limit is estimated from the duration.
  - Text only: back-to-back pieces of the model's chunk length (SenseVoice 30 s, Qwen3-ASR 60 s, external services 60 s); a tail of 5 seconds or less joins the previous piece.
  - A silent window (RMS below a threshold) makes no model call.
  - Each finished window is checkpointed (`speaker_windows`) and an interrupted job continues from the next one; the identity covers mode, content revision, config revision and model, and any change starts over.
- **Stitching**: each stretch of speech comes from the window where it sits furthest from an edge; two labels in an overlap that cover the same speech for at least 1 second and at least 60 % of it become one speaker; with speakers, acknowledgements under 1 second and at most 3 characters are dropped. Names given to earlier speakers carry over by time interval. **Echo removal**: MOSS occasionally gives one sentence to two speakers at the same moment (seen within a single window, so not caused by stitching; the old Python path did it too). A line that overlaps an earlier line of another speaker for at least 60 % of the shorter one and reads at least 0.9 alike (Dice coefficient over character pairs without spaces and punctuation) is an echo: the line with more characters stays, the first on a tie; one person repeating themselves, different people saying different things, and the same words said one after another are untouched. Only with speakers.
- Each window is one entry in the call ledger (`ai_calls`) and counts toward the daily limit. The result format is `recording-speakers/2` with producer `candid-speech/1`, validated against the source hash by the core before it is stored.
- After transcription, the [workflow](workflows.en.md) names the recording automatically (`summary` role); a title the user edited is not overwritten.

<a id="voice-input"></a>

## 4. Floating-ball voice input

- The app converts microphone audio to 16 kHz WAV and posts it to `POST /local/speech/transcribe`; about every 0.8 seconds it sends a preview (`?preview=1`), with at most one request in flight; on release it sends the final one and the result is inserted into the text field.
- The core uses the fastest downloaded model: Qwen3-ASR, then SenseVoice, then MOSS; normal priority.
- Only the final request accounts the voice input as `speech.dictate` (accounting only, never queued).
- With no model downloaded it returns 409 `waiting_speech_model` and the app points to Settings; the app can also use macOS speech recognition or a cloud source the user chose.
- For a cloud source, the app sends the WAV and the selected source and model IDs over the private channel. The core checks that the source is enabled and verifies its address and credentials. A non-loopback service requires permission to receive microphone audio under AI data permissions. Editing the source requires approval again.
- The core enforces the daily spending limit before uploading. It records each attempted call and any charge the provider reports. Text-token prices cannot reserve funds for audio billed by duration, so the cap pauses remote dictation whose cost cannot be estimated. Loopback services follow the [model budget](models.en.md#budget) destination rules.
- Request bodies are limited to 4 MB.

<a id="channel"></a>

## 5. Local channel

| Request | Does |
|---|---|
| `POST /local/speech {"action":"status"}` | Each model's size, download size, state (`not_downloaded`, `downloading`, `verifying`, `ready`, `failed`) and progress; the current choice; which model voice input uses; speech-directory usage |
| `{"action":"download","model"}` / `cancel` / `delete` | Download, cancel or delete one model |
| `{"action":"source","source"}` | Change the download source (`status` lists `sources` and the current `source`) |
| `{"action":"select","use","model","external"}` | Save the speech choice (the core checks the external service exists and is enabled) |
| `POST /local/speech/transcribe[?preview=1]` | Built-in voice input, accepts WAV and returns `{"text"}` |
| `POST /local/speech/transcribe?engine=external&provider_id=…&model_id=…` | Cloud voice input on release, accepts WAV and returns text and call ID |

Every response carries the full status. Change-feed event `speech`: download progress or a model becoming ready.

<a id="settings"></a>

## 6. Settings page

Settings → AI has one "Speech" group: a row per model (SenseVoice, three Qwen3-ASR quantizations, MOSS) saying what it is good at, its download size, progress, disk usage and delete; a "Download source" row; a "used for recordings" tag; a row for an external transcription service (pick a service, type a model name); and a line saying which model floating-ball voice input uses now. The old "local voice service" check and the "transcription" and "speakers" task rows are gone, and the app no longer adds a `candid-local-voice` source. An old `asr` role pointing at it is removed once at launch; that source and its `diarization` role stay for now, for voiceprints only (see [Open items](#open)), and are not offered as an external transcription service.

<a id="code"></a>

## 7. Where it lives

| Part | Code | Tests |
|---|---|---|
| Speech choice and waiting | `core/crates/candid-store/src/speech_settings.rs` | `candid-store/tests/workflows.rs` |
| Catalogue, download, status, voice input | `core/crates/candid-service/src/speech.rs`, `speech/fetch.rs` | `candid-service/tests/recording_windows.rs` |
| Supervision and CPU | `speech/server.rs`, `speech/cpu.rs` | Same (the test binary acts as a fake server, loopback only) |
| Windows and stitching | `speech/recording.rs` | Same, plus unit tests in the module |
| Job registration | `candid-store/src/job_priority.rs` (`speech.recording`, `speech.download`, `speech.dictate`) | `every_job_kind_is_registered` |
| App | `Views/Home/SpeechSettingsView.swift`, `VoiceInput.swift` (`CoreVoiceEngine`), `Recording/` | `apps/macos/script/test.sh` |

<a id="open"></a>

## 8. Open items

| Item | Status | Notes |
|---|---|---|
| Voiceprints in the core | Not implemented | Recognizing people still calls the external Python service through the `diarization` role; without it speaker transcripts are anonymous |
| Window length, per-window time, peak memory | Unverified | Not measured on real models; 10-minute windows come from the Python service |
| Source for the runtime | Not implemented | The runtime (66 MB) comes only from GitHub; model sources are selectable |
| Switching source automatically mid-download | Not implemented | The user switches; a failed connection suggests it |
| Quantized MOSS | Unverified | Community builds are not accepted by the runtime, cause not found |
| Per-launch request token | Not implemented | Servers listen on loopback only, with no random per-launch token |
| Speakers from external services | Not implemented | External services are used as text-only engines |

# Library

**English** · [中文](library.md)

**Status**: Implemented. The core provides card fields, transcript states and meeting conclusions; the Mac app's library page shows them as in [mockup C](../design/mockups/library.html). "Add to Reminders" and audio export are not implemented.

This spec says what each card of the library page (recordings and files under Review) and the detail of a recording show the user, and who words it. How recordings are transcribed is in [Speech](speech.en.md); how items are extracted is in [People and items](people-items.en.md#item-extract).

<a id="rules"></a>

## 1. Principles

- **One recording, one card**; each file (screenshot, imported image) is a card too.
- An empty library shows one description and an Import File button. The list and detail panes appear with the first card or a screenshot pending save.
- **The core words every line of a card**: the app only lays it out; it does not read transcripts, jobs or item rows to build a card.
- **A card holds only what the user can do**: turn on transcription, transcribe now, try again; rename and delete live in the detail's title row and its "⋯" menu, and in the context menu.
- Not on screen: technical fields such as source and processing state, a pending-import group, a refresh button, counts, file details such as sample rate, internal ids, file extensions.

<a id="cards"></a>

## 2. Library cards

The app asks the local channel `POST /local/media {"action":"library","q"?,"limit"?}` and gets `{"items":[card…]}`, newest first (`limit` defaults to 200, at most 1000). `q` searches names, summaries, conclusions and transcripts (NFKC, lower case). The answer to `{"action":"item","id"}` carries the same card (field `card`) for the detail.

| Field | Content |
|---|---|
| `id`, `kind` | Library id; `recording` or `image` |
| `title` | The name you gave; else the automatic name (the `title` step of [workflows](workflows.en.md)); else 「录音 · 13:08」, 「截图 · 10:58」 or the file name without its extension |
| `at`, `duration_seconds` | When it happened (import time if unknown); recording length |
| `meta` | One word for a file card: 「截图」 or 「图片」 |
| `speakers` | Speakers, longest talker first: `name` (the model's label when not recognized), `named`, `share` (0–1) |
| `people` | One line: 「我、林舟、周夏」, 「只有你」, 「一个人」, 「5 个人」; empty without speakers |
| `transcript` | Transcript state, see [section 3](#transcript) |
| `facts` | What the meeting concluded, see [section 4](#facts) |
| `facts_line` | The card's conclusion line: 「定了 2 件 · 1 件交给你」, 「1 件交给别人」, 「2 件还没定」; empty when nothing was found |
| `gist` | One sentence: the first line of the recording summary if there is one, else the first conclusion; for a screenshot, the first line of the text read from it. At most 60 characters |

Sources whose text the user turned off get no conclusions or gist.

<a id="transcript"></a>

## 3. Transcript states

`transcript` is `{"state","text","action"?,"progress"?,"remaining_seconds"?}`. States are decided in this order:

| `state` | `text` | `action` | When |
|---|---|---|---|
| `done` | 已转写 / 没听到说话 | — | Transcribed |
| `running` | 转写中 | — | The job runs; `progress` (0–1) when known, and past 5 % an estimate `remaining_seconds` from the time spent |
| `needs_model` | 还没有语音模型 | `get_model` | The job waits for a speech model, or the chosen built-in model is not downloaded |
| `waiting` | 插电后转写 / 等 Mac 凉下来再转写 / 后台处理设成了手动 | `run_now` | The job waits at the power gate |
| `waiting` | 今天的模型用量到上限了，明天再转; 语音模型暂时没有响应，稍后自动再试 | — | Waiting for budget or the model; nothing the user does helps |
| `queued` | 排队转写 | — | Other queued |
| `failed` | 语音模型没能启动 / 语音模型处理不了这段录音 / 录音文件找不到了 / 上次没转成 | `transcribe` | The job failed |
| `idle` | 还没转写 | `transcribe` | No job |
| `none` | — | — | File cards; a screenshot with text read from it is `done` 「已读出文字」 |

`get_model` opens "Choose a speech model" in the app: the three built-in models (name, what it is good at, download size); "Download and transcribe" saves the choice, starts the download ([Speech](speech.en.md#download)) and queues a transcription job for this recording, which starts by itself once the model is downloaded and verified. While downloading, the card shows the download progress. `run_now` uses `run_now` of `/local/jobs`; `transcribe` uses `recognize`.

<a id="facts"></a>

## 4. Meeting conclusions

`facts` is `{"decided":[…],"todos":[…],"open":[…],"counts":{…}}`, from [item extraction](people-items.en.md#meeting-points) over the recording's meeting conversation (`rec:<recording event>`):

- `decided`: what the meeting settled; `open`: raised but not settled. Each `{"text","at_seconds"}`.
- `todos`: extracted items that were not ignored or cancelled, `{"item_id","text","yours","done","at_seconds"}`; `yours` means it is yours to do.
- `at_seconds` is the second of the recording the evidence line starts at (the transcript segment behind the evidence message). When the evidence is gone (transcribed again, deleted), the conclusion is not shown.
- At most 8 of each kind; `counts` has all of them and the conclusion line uses it.

<a id="detail"></a>

## 5. Recording detail

Top to bottom: the name (the pencil renames in place), "Show in timeline", "⋯" (rename, show in Finder, copy full transcript, transcribe again, delete); a line with time and length; **three conclusion columns** (decided, who does what, still open; only columns with content; the moment before each line plays from there); one state line with its button while the transcript is not ready; the player (play, position/length, waveform shaded by speaker, playback speed, one lane per speaker with their share, marks at the conclusions; clicking a speaker's name asks "Who is this?"); the transcript by speaker, with the line being played highlighted. A file's detail is its name and the image.

Deleting a recording also deletes its meeting conclusions (the `items.meeting/1:` record).

<a id="code"></a>

## 6. Implementation

| Part | Code | Tests |
|---|---|---|
| Cards, transcript states, conclusions | `core/crates/candid-store/src/media_library.rs` | `candid-store/tests/media_library.rs` |
| Writing meeting conclusions | `core/crates/candid-store/src/items.rs` (`op_meeting_point`) | same; `candid-service/tests/lifecycle.rs` |
| App library page | `apps/macos/Sources/Candid/Views/MediaWorkspaceView.swift`, `Views/Library/` | `Tests/DesktopSessionTests/LibraryCardTests.swift` |

<a id="open"></a>

## 7. Not implemented and open

| Item | Status | Note |
|---|---|---|
| "Add to Reminders" | Not implemented | The mockup has it beside a to-do of yours; confirming an item into Reminders is not wired to the library page |
| Export audio | Not implemented | Not in "⋯" yet; "Show in Finder" works |
| Meeting app in the detail | Not implemented | The mockup's time line names 「腾讯会议」; the core does not link a recording to the meeting app yet |
| Search results | Not implemented | Searching under Review only searches library cards for now |

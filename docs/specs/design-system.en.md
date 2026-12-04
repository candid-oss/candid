# UI Guidelines (Mac)

[中文](design-system.md) · **English**

**Status**: Partly implemented. The design system, the style check and the specimen page are implemented. "Reduce motion" is handled only on a few pages.

This document defines the interface design logic and usage rules of the Candid Mac client: how to choose when a kind of UI problem comes up, which component to use, which practices are not allowed; and the interaction of the home timeline, list-plus-detail pages and the menu bar panel. It does not define the data and interfaces behind the UI (see the [Query spec](query.en.md) and the [Architecture overview](../architecture.md)). It does not copy concrete values. Values live only in code.

<a id="overview"></a>

## 1. Overview

- **Values**: font sizes, spacing, corner radii, background shades, colors and motion parameters are defined only in code under `apps/macos/Sources/Candid/DesignSystem/` (the split of files is in section 14). This document gives only names and uses, not values.
- **Specimen**: start with `--design-specimen` and the top bar gets a palette button that opens a specimen page rendered by the real components. The top right switches between the three styles.
- The visual treatment of new features reuses the existing components, styles and themes and does not add a separate visual design. The two-row timeline, the connections page and common actions are built to the interface.
- Today shows recent activity, the calendar, to-dos and earlier AI conversations. An activity opens the horizontal timeline. An earlier conversation can continue in the main window. See the [Today design](../design/today.md#today).
- Layout of model settings: sub-pages under the same title row, four statistics, source cards with a call chart, aligned model-role rows, and a selection panel that is searchable and filterable by capability. Model selection follows "expand in place" from section 2. (Unverified.)

<a id="design-logic"></a>

## 2. Design logic

1. **One window.** In the solid style, the toolbar, Settings sidebar, and detail share the window background, including any saved tint. A fine vertical rule separates the sidebar and detail below the toolbar.
2. **Hierarchy comes from background shade and spacing.** Leave space between groups and use fine lines between related rows. Selection uses neutral fill and weight. Fields and floating panels have a fine edge. Keyboard focus has its own outline.
3. **Expand in place.** Adding, editing, confirming and prompt editing all expand under the row that triggers them. A dialog appears only when the system must take over: permission requests, file picking, the color panel.
4. **One title per page.** A page has only one title-level heading. Under a section heading there is no description by default. A description appears only once, where it affects a decision.
5. **One primary action per region.** A region has at most one solid button. The other actions are quiet buttons.
6. **States have fixed wording.** The same state uses the same label and the same color on every page.
7. **Components first.** Pages only combine components and design parameters. They do not pick font sizes, corner radii or background shades themselves. When a new look is needed, first add a component or variant in `DesignSystem/` and put it on the specimen page.

<a id="conversation-and-organization"></a>

### Conversation and organization

The floating panel and main window share a conversation. A question from the ball uses the time it was asked. A question from the main window uses the selected date. Opening a citation rechecks current access through the core and locates the evidence. Returning restores the conversation. A removed or revoked source is shown as unavailable.

Settings → AI → Let Candid Organize shows the value confirmed by the core. If you choose Record Only for Now in the guide, Start Recording first pauses automatic organization. Continuing through the guide with a configured model keeps the library’s current setting. The app rereads the setting from the core after a failed save.

Today, the timeline and About Me share a notice when the core cannot connect. The first failure shows the next automatic retry. Later failures offer a link to the expanded diagnostic. Four identical failures stop retries and offer a manual restart. Audio can still be saved locally.

The core provides activity blocks for the selected day and published threads and insights. When Today cannot read organized results it still shows the raw records (screenshots, windows, AI prompts, recordings), and the floating panel says its prompts are unavailable. Failed reads offer a retry. The app rereads evidence from the core using the reference’s revision, fingerprint and span. It shows the source as unavailable if access has changed or the exact revision can no longer be read.

<a id="styles"></a>

## 3. Styles

New settings use a neutral solid style that follows system appearance. Saved styles, tints, and light or dark choices carry forward. The earlier plain background maps to solid. The earlier app, aurora, custom color, and adjusted ambient settings still use Ambient. The three styles share controls and typography.

| Style | Background | How a panel is set apart from the background | Floating panel |
|---|---|---|---|
| Ambient (氛围) | Soft light that changes color with content, with an adjustable frosted-glass layer on top | Light background shade | System material |
| Frosted glass (毛玻璃) | The desktop behind the window is blurred, with an even tint on top (neutral or chosen) | Light background shade | System material |
| Solid (纯色) | White in light mode and dark gray in dark mode, with an optional tint | Spacing and neutral fill. The Settings sidebar and detail share the background and are separated by a fine vertical rule. | Solid panel with a fine edge |

- The style is saved in user settings and passed to all components through an environment value. Components choose how to draw themselves from the style. Pages do not check the style.
- Use `panelSurface` for inline panels, `floatingSurface` for floating panels, and `sidebarDivider` for the rule beside the Settings sidebar.

<a id="type"></a>

## 4. Type

Seven levels, from large to small: display, title, section, headline, body, secondary, caption.

| Level | Used for |
|---|---|
| display | Clocks and large numbers |
| title | The one title of a page |
| section | Sections within a page |
| headline | Row titles, navigation items, card titles |
| body | Body text, fields, buttons |
| secondary | In-row descriptions, hints at decision points, meta information |
| caption | Labels, counts, chart axes |

- Set text with `typography(_:)` and change only the weight when needed. Do not write concrete font sizes.
- Numbers that change in place (durations, counts, clocks) use monospaced digits.
- Addresses, code and model IDs use a monospaced font.
- Color levels use only three steps: primary, secondary, tertiary.

<a id="color"></a>

## 5. Color

Ordinary controls use neutral colors that adapt to light and dark mode. Sources, content and attention states keep their semantic colors.

| Meaning | Use |
|---|---|
| Interaction | Primary buttons use high-contrast neutral colors. Selection uses neutral fill and weight. Custom fields and keyboard navigation in the date picker use a visible focus outline. |
| Done, warning, error | Used only on status dots and in-place hints. |
| Recording | Only for capture in progress. Not used for emphasis, except for dangerous actions such as delete. |
| Destination | Three kinds: on this device, self-hosted, cloud. Each has a fixed color, shown only on destination labels and the matching icons. |
| AI gradient | Marks the origin of AI-generated content. |
| App color | Extracted from the app icon and used in the timeline and for episodes. The same app always gets the same color. (Unverified: the extraction logic is not inside `DesignSystem/`.) |

<a id="surfaces"></a>

## 6. Surfaces, corner radii and spacing

- **Four background shades**: wash (panels expanded in place), fill (idle options), hover (hovering), selected (selected, pressed). All are low-opacity versions of the main text color, so they work in both light and dark mode.
- **Fine edges** separate the sidebar and content, related rows, and fields and their surroundings. Use space between groups.
- **Four corner radius levels**: small (fields, in-row thumbnails), medium (option cards, edit boxes), large (expanded panels, floating cards), card (media cards, large previews). Anything fully rounded at both ends uses a capsule shape. All corners are continuous curves.
- **Three control heights**: chip (labels, small capsules), button (options, quiet buttons, primary buttons), field (fields, round buttons in the top bar). This keeps controls in one row aligned.
- **Spacing** uses shared values. Use xs within rows, row between rows, l between groups, and page for margins. Settings labels align on the left and the controls in a group share a trailing edge.
- Scrolling content fades out before the top bar (`fadesUnderChrome`) and must not pass under the navigation text.

<a id="components"></a>

## 7. Components and usage

| Need | Use | Do not use |
|---|---|---|
| The primary action of a region | `PrimaryButton`, can be set as the Return default | Two solid buttons in one region |
| Other actions | `QuietButton`, shows a background only on hover | System bordered buttons |
| A set of parallel actions (title, summary, tags…) | `SecondaryButton`: light-background capsule | System white-background buttons |
| Irreversible actions such as delete (in their own row) | `ConfirmButton`, confirmed a second time in place | System confirmation dialogs |
| Irreversible actions such as delete (started from a menu or card) | `confirmCapsule`: a confirmation bar floating under the top bar that states the consequence | System confirmation dialogs |
| Small actions in the middle of text (Ask AI, expand, undo) | `ChipButton`: light-background capsule, clearly clickable even at rest | Text buttons that look like body text at rest |
| AI actions that may take a while (review, pre-meeting points, run a skill) | `RunButton`: after a click it becomes a spinner plus a description plus "Cancel" (「取消」), and cancel really stops the run | No feedback after the click, cannot be stopped midway |
| Top-bar icon actions | `ChromeButton` | Hand-drawn square icon buttons |
| A "more" menu in the top bar or next to a title | `ChromeMenu` | System borderless menu (`menuStyle(.borderlessButton)`, blocked by the style check) |
| Minor text menus (such as speed) | `QuietMenu` | Same as above |
| Switch between different views of the same content | `PillSwitcher` | System segmented control |
| Setting a value (up to about five options) | `CapsuleChoice` | System segmented control, radio buttons |
| Setting a value (more options) | `MenuChoice`: a light-background capsule showing the current value and a small arrow, with a system menu for the list | System pop-up button, `Picker` |
| Open a small group of actions (generate draft → title/summary…) | `MenuButton`, looks like `MenuChoice` | A bordered `Menu` |
| On and off | `SwitchRow` (system switch) | Checkbox |
| Several independent switches on the same object | `ToggleChip` (such as an app's screenshot, text, exclude) | A row of checkboxes or switches |
| Integer stepping | `StepperControl`: value text plus a small stepper | A stepper alone with no visible value |
| One setting | `SettingRow`: title on the left (add one sentence if there are consequences), control on the right | System grouped `Form`, `LabeledContent` |
| Settings pages and groups | `SettingsPage` (page title and one line on what the page is for), `SettingsGroup` (heading above, rows inside a card with a fine outline, optional action on the right; inside another card only the heading and rows remain) | System `Section` |
| A page's advanced items | `AdvancedSection`: one "› Advanced" line at the bottom of the page that names what is inside while folded and opens the page's own groups | A separate Advanced page |
| A rarely used item inside a card | `FoldRow`, expands in place | `DisclosureGroup` |
| Text input | `QuietField` with a title above and a fine edge | A field styled by the page |
| In-page search | `SearchField` with the shared field focus outline | A search field styled by the page |
| Long text, prompts | `PromptEditor`, inside an `InlinePanel` | Editing in a dialog |
| Content expanded under a row | `InlinePanel` | sheet, popover |
| Dropdown content of a top-bar button | popover, using only components from this table inside | Hand-drawn floating layers |
| Choosing a date (Today and Review titles) | `DayTitle` with `DateJumperView`: the date title opens a popover month calendar. The amount of records is shown by shade of the accent color, empty days are faded, today is outlined, the current day is filled, future days cannot be picked; previous and next day sit beside it | System date picker |
| A set of selectable starting points | `PresetTile` grid | Long descriptions in a dropdown menu |
| Default or modified | `StateTag` | Custom text |
| General label | `Tag`: gray states a fact, color expresses meaning | Custom capsule |
| Where content goes | `DestinationTag` | Custom colors |
| Source identity, seven-day calls and proportion | `SourceBadge`, `ActivityBars`, `ProportionMeter`, using only real data | Made-up online status, cost or call curves |
| Icon actions in a settings row | `IconChipButton`, with a readable name | A page assembling its own set of buttons |
| Connection or capture status | `StatusDot` | Color only, with no text |
| An in-place problem or hint | `InlineMessage` | Banner |
| Something that happened elsewhere | `NoticeCapsule` (floating under the top bar) | System notification, dialog |
| Hover card, preview | `floatingSurface` | Hand-drawn shadow and border |
| Section | `SectionHeader` | Bold body text |

<a id="feedback"></a>

## 8. Feedback and empty states

- Errors are written where the problem is: under the field, in the row. The floating hint at the top is only for things that happen elsewhere.
- Error text says what happened and what to do next, for example "The service returned 401, an access token is required" (「服务返回 401，需要访问令牌」).
- An empty state says what is missing and gives the next-step button directly. No illustrations and no slogans.
- When authorization is needed, the "Authorize" button sits next to the matching capability and states what it is for.
- While recording there must be continuous visible motion feedback (a waveform or a light orb). Red is kept for active recording only.

<a id="motion"></a>

## 9. Motion

- Use only the named animations in `Motion`: spring for pages and layout, snappy for hover, selection and label changes, bouncy for user-initiated switches and landing, magnify for following the pointer, ambient for background color changes.
- All are interruptible springs, and a new gesture can always interrupt a running animation. Only values that follow a live signal (levels, playback progress) use constant speed.
- Content enters with `Motion.enter` (fade in and move up a little). Expanding under a row uses `Motion.unfold`.
- When the system has "Reduce motion" on, springs and displacements become fades. (Partly implemented: at present only `SettingsHomeView` reads this system setting and turns animations off. It has not been changed to fades, and there is no global handling.)

<a id="accessibility"></a>

## 10. Accessibility

- Icon buttons all have an accessibility label. Purely decorative elements are hidden.
- Selected state adds `isSelected`. A combined row is merged into one accessibility element.
- Text, primary actions, selection and keyboard focus stay readable across all three styles. Review the specimen and mock windows in light and dark mode, in Chinese and English, and at the minimum window size. Recording, warnings and errors also use an icon or text.

<a id="checks"></a>

## 11. Checks and acceptance

- **Automatic check**: `apps/macos/script/test.sh` first runs the style check (`script/check_style.sh`). The test fails if, outside `DesignSystem/`, there are hard-coded font sizes, hard-coded corner radius values, custom background opacities, or system controls that section 7 replaces (grouped `Form`, `GroupBox`, confirmation dialogs, checkboxes, segmented controls, `DisclosureGroup`, system dividers and so on). Geometry that truly belongs to the picture content (such as timeline ticks, or the schematic window in a screenshot) is marked on the same line with `// style-exempt: reason`, and only for drawing content, not for controls.
- **Specimen**: update the specimen page whenever a component is added or changed.
- **Screenshot acceptance**: after a UI change, take screenshots of the relevant pages in a test copy. Look at both the Ambient and Solid styles, in light and dark mode. The blur behind the window in Frosted glass is composited by the window server, so the test copy's screenshot cannot capture it. It must be confirmed in a real window.

<a id="timeline-lanes"></a>

## 12. Today and the horizontal timeline

The main window opens on the vertical Today page. Its navigation is Today, Library, About Me and Settings. An activity or the Timeline button opens the [horizontal timeline](../design/mockups/timeline-home.html), where you can change dates or return to Today. Search opens in the timeline and clears the previous results and counts while fetching the new search. In record-only use without a model, Today shows the records. About Me offers model setup when you want to organize them. Library holds recordings, files and images that can jump to their time on the timeline. About Me reads published insights and their currently authorized sources from the core. With no insights, it shows an empty state or processing progress.

The timeline is several lanes on one time axis. Information order from top to bottom: the day row (date, previous/next day, calendar, one line of facts, Episodes/Rhythm, Library); the glance strip (organizing not running with the action that fixes it, what waits on you, the next meeting; only when present, at most 3); the detail of the segment under the playhead; the lanes. Detail and lanes share one playhead. Size and text rules are in [release-recovery section 3.7](../design/timeline.md#timeline-sizes).

- **Detail**: always shows the segment under the playhead: the organized block there (titled with its name), or, for the last minutes not yet cut into a block and for days without blocks, that app window (titled "App · window"). The title row shows up to three app icons, the name, and apps · start–end · length (where it went in between is in the right column's "Overview"; the title row gives no count). Below are three columns: the screenshot list (250pt), the current screenshot, and the right column (300pt). For an organized block the right column shows "What this stretch is about" (the main line, at most three lines), "What it left" (outputs and open items, or without either the first two steps; screenshot and conversation counts are not outputs and are not listed; the section is hidden when there is nothing), "Overview" (length, where it went in between, side topics) and the first three "Asked AI meanwhile"; an unorganized block shows "Windows in this segment" (window names and their time) instead of the main line. Screen text and recognition details are not shown; right-clicking a screenshot copies its text.
- **Lanes**: from top to bottom, organizing, screen, screenshots, AI, recordings. The organizing lane appears once the day has a read block: one card per block, with its name from 56pt wide and the first sentence of its main line from 110pt, the block under the playhead darker, a click goes to that block. Lanes such as calendar are added when new sources are connected. Lane names are only labels (hover shows a description), and a click does nothing. Which lanes are shown is ticked in the right-click menu "Shown lanes" (「显示的轨道」), and the screen lane is always shown. Height is adjusted by one value only (drag the top bar, snapping to compact, standard and expanded), and all lanes change proportionally. The user does not adjust them one by one.
- **Level of detail follows zoom**: in the screen lane, icons float above thin color bars and fold into "+N" when close together. Switches to another app within 3 minutes in the middle of a same-app episode fold into that episode and draw a gap. Consecutive episodes narrower than 16pt merge into one color bar, and a click zooms to that stretch. In the screenshot lane, when short it is color dots and when tall it is a film strip. Film cells are grouped by fixed clock spans (5, 10, 30 minutes… the shortest span that fits is chosen by zoom). When scrolling, the whole strip pans, does not regroup and does not change images. It rearranges only when zoom crosses a step. Each cell shows the first screenshot of that span by default, with the count. Hovering and moving left and right previews the screenshots one by one, and when the image changes the old one stays until the new one is ready. In the AI lane, when short there are only instruction dots and work bars, and when tall the instruction text is shown.
- **Screen-lane titles**: only visible icons get a title. The text stops at the current episode, the next visible icon or the edge of the view. If there is not enough room it is shortened or not shown. Neighbors folded into "+N" no longer show their own titles. The full name is provided by the icon's accessibility name and the episode details.
- **Per-screenshot reading**: the right column shows currently authorized messages and excerpts linked to the selected screenshot. If there are none, it shows the saved OCR. Activities with text only keep their capture time and text.
- **Screenshot list and keys**: ←→ previous/next screenshot in the segment, ↑↓ previous/next segment, ⌘[ ⌘] previous/next day, Space plays; recordings and AI instructions open from their lanes over the detail, Esc closes. In episode details, the left column is a vertically scrollable screenshot list: consecutive screenshots of the same app and window form one group, whose header shows a thumbnail, the window name (written once), the start and end times and the count. A closed group shows its latest change beneath it; the group being looked at is open, one row per screenshot with "time + what this one added over the previous one". "What it added" is worked out by the core from the OCR text of neighbouring screenshots, or for a screenshot without OCR the screen text read when it was taken; each is compared with all earlier ones in the list, so a line seen before is not new again (`app_frame_changes`, no model; the first new line that means something, with ever-changing numbers such as clocks, timers and dates left out, about 12 characters); when nothing is found, nothing is written. While the episode has screenshots, text records without one get no row of their own. Switching to another app in the middle takes no list row; it shows as an orange stretch on the tick strip under the big image and as "Switched away: app duration" (「中途切走」) in the right column. Under the big image, one line gives the window name and "time · image n of N", then the episode's screenshot ticks (click to jump to the nearest one). The big image in the middle fills the whole window when clicked (covering the navigation; pinch or double-click to zoom, drag to pan, ←→ for previous/next image, Esc or Space to close).
- **Screenshot loading**: each screenshot file is decoded once, giving one full-size copy; the thumbnail is scaled down from it in memory, and every display uses one of the two. File locations are asked of the core in batches (requests in the same turn share one call, and an episode's list is resolved when it arrives). The film cells of the screenshot lane read every segment's screenshot list from the core once per day (`app_day_shots`, without screen text); a segment still being recorded reads its own. A finished decode redraws only the views showing that screenshot. When an episode opens, the screenshot the timeline already shows for that moment (usually cached) is displayed until the episode's records arrive, then it hands over to the selected one without a blink. Filling a list with thumbnails never pushes the image being looked at out of the cache; selecting a screenshot prefetches the ones before and after it.
- **AI lane**: draws only moment dots. The work duration after a dot fades in only on hover or when one is opened. The hover card shows the source (Codex / Claude Code) · project folder · session name (session title, or the beginning of the first instruction of that session that day if missing), the first two lines of the original words, the time, the work duration, and which instruction of the session that day it is. AI instruction details prefer the saved original words, and on open they read the reply after it live from the session file (not stored in the timeline), up to the next instruction. If it cannot be read, only one line of hint is added. The title bar has ‹ › (or ←→) to move to the previous/next instruction of the day by time, and several instructions stacked in one place are also viewed one by one this way. The "Open source" menu lists the jumps that can be done: continue the session in a terminal (`claude --resume` / `codex resume`), copy that command, show the session file in Finder, open the project folder.
- **Right click**: episodes, merged segments, screenshots, AI instructions, recordings, blank space and lane names each have a menu. It only pops up a menu and does not change the selection, the playhead or the view. Destructive actions still go through `confirmCapsule`.
- **Geometry rules** (merging, folding, bucketing, height) are implemented in `TimelineLaneLayout` and have unit tests. Values are defined only there and in `DesignSystem/`.

<a id="timeline-interaction"></a>

### 12.1 Interaction rules

Principle: looking and locating are separate; one action gives one result and takes effect at once; a view that was moved by hand is not pulled back automatically; new data does not interrupt an operation.

| Action | Result | Does not happen |
|---|---|---|
| Two-finger scroll, mouse wheel | The view pans, following the hand | The playhead and stage do not move, no bounce-back |
| Pinch, ⌘+wheel | Zoom centered on the pointer | The playhead does not move |
| Click blank lane or ruler | The playhead moves to that moment | Does not open details |
| Press and drag | Drag the playhead, auto-pan at the edge | No rearranging or flicker during the drag |
| Click an episode, recording or screenshot | Locate: the playhead goes to the item and the stage shows it; a merged block zooms in | Does not open details directly |
| Click an already located item again, double-click, click the stage card, Return | Open details; when details are already open, clicking a lane item switches the content directly | Does not show something else first and then jump |
| Click an AI instruction dot | Expands in place | — |
| The playhead leaves the view | A "◀ time" label appears at the edge, click it to bring it back | No automatic pull-back |
| "Back to now" (「回到现在」), jump, arrow keys, play | The view follows the playhead | — |

- **Follow now**: on today, when not manually located, the playhead moves with time, and the view pans only when the playhead nears the right edge. Locating or dragging leaves this mode and "Back to now" appears.
- **New data**: new records that arrive during drag, scroll or pinch are merged about 0.3 seconds after you stop. The timeline is built in the background, about once every 0.5 seconds at most, and merging does not move the view.

<a id="menu-bar-panel"></a>

### 12.2 Menu bar panel

The menu bar icon has four states, told apart by shape and one color: a grey dot while recording the screen, a red dot plus the time while recording audio, two bars while paused, an amber ring for a problem. Audio recording wins over a problem, and a problem over recording or paused. The mark is `CandidMark`, shared with the floating ball.

Clicking the icon toggles the panel (the owner's pick A, [mockup](../design/mockups/menu-bar.html)). From top to bottom:

- **One status line**: "Recording · Organized up to 15:20", "Recording 47:12 · Screen is recording too", "Paused · resumes at 16:30". With a problem it becomes an amber "Screenshots stopped · needs Screen Recording access" with one fix button. "Organized up to" comes from the core's `status_glance` (see [organizing](memory-runtime.en.md#status-glance)); the panel does not assemble it.
- **Four actions**: record (stop while recording), screenshot a region, note, pause (resume while paused). Right-click pause for 30 minutes, 1 hour or until tomorrow morning. Note opens the floating panel's note field.
- **The next thing**: a meeting starting within 30 minutes (or begun within 10) first, else the latest person waiting for your reply. The row is absent when there is neither.
- **The latest block**: its time, the top three apps' icons, its name and main line (two lines). An unorganized block is named "App · window" and has no main line.
- **Open Candid** (⌘O).

Collapsing activity details keeps the status, resume time and shortcuts visible. Candid remembers the preference across launches. Clicking outside, switching apps or pressing Esc closes the panel; so do any action and Open Candid. The panel reads the core once when it opens and again when the core's data changes while it is open; nothing polls. It uses an `NSStatusItem` with a transient `NSPopover` (`StatusItemController`, `MenuBarPanel`); its state comes from `SurfaceStatus`.

Only Open Floating Ball (⌥Space) and Help Me Write (⇧⌘J) have global shortcuts by default. When the persistent ball is off, the shortcut shows the ball and its panel temporarily; both disappear when the panel closes. Run Mark This Moment and Capture Allowed Window from the shortcut controls in Settings.

<a id="floating-ball"></a>

### 12.3 Floating ball

The owner's pick B, "the capsule that stretches" ([mockup](../design/mockups/floating-ball.html)). Shown by default for new users; it can be turned off in Settings.

- **At rest** it is a quiet 48 pt ball with the Candid mark, in the same state as the menu bar; it does not move.
- **When something is happening it stretches inward into a capsule**, the ball staying at the screen edge, saying one thing at a time, most urgent first: voice input (bars on a dark ball, the latest words scrolling in the capsule, at most 320 pt wide; a failure is written in place and dismissed with a click); a meeting starting (below); something to fix (one reason such as "Screenshots stopped: allow access", which opens the panel); recording audio (red dot and time, a stop key on hover); a short notice such as "Saved" (2.5 seconds).
- **Meetings**: about 2 seconds after a call app starts using the microphone the capsule asks "Record this meeting?" ("Record Design review?" when the core's next thing is a meeting going on now), with Record and a close button. It withdraws after 20 seconds without an answer, or when the call app lets go of the microphone. With the persistent ball off, the ball appears just for this question. Detection is unchanged (`CallRecordingReminder`); there is no separate top-right window any more.
- **Click** opens the panel, **hold** to talk (on release the words go into the panel's field; Return asks), **drag** to move, and letting go at an edge docks it. Buttons on the capsule act on their own; click, hold and drag only work on the ball itself.
- **The panel** grows out of the capsule with the ball in its top corner (while recording audio, an hourly ring around the minutes); clicking the ball closes it. The panel has only a field (type, or hold the microphone to talk), three actions (record, screenshot, note) and at most one next thing. An answer appears under a question asked here; a problem adds one line with its fix. There is no capture switch (it is in the menu bar), no spinner, no explanatory text, no More menu and no ball settings. Note saves the field as a note when it has text; with an empty field it switches the field to taking a note, and Return saves it.
- The speech model is chosen only in Settings → AI.
- With Reduce Motion on, the capsule changes without animation.

<a id="list-detail"></a>

## 13. List-plus-detail pages

The Settings sidebar lists General, Recording, Connections, AI, Privacy & Access, and Data, followed by Diagnostics and About; there is no separate Advanced page. The selected page appears on the right: a line under the title says what the page controls, each group of settings is an outlined card, and an Advanced fold at the bottom holds that page's detailed controls (General: system integration; Recording: capture details, windows and sessions; Connections: mail rules; AI: network, prompts, organizing details, voice library, skills). Sources show their status and action in a single row; Manage expands the controls below that row. The AI page is the only place for model settings: service cards grouped as on this Mac and online, and task rows that pick a model from a menu in place. Diagnostics holds health, usage, and processing records. Old routes (such as `models`, `appearance`, `mail-rules`) land on the page that now holds them, unfolded. The guide shows app scope and system permissions together. Users can start recording immediately or open optional model setup. It then shows the first saved record and offers a separate step for importing existing material. [First launch](fresh-start.en.md#overview)

Data settings preview and confirm deletion of desktop records and their descendants before the selected date. Startup no longer sends an automatic desktop retention command.

Recording uses the same timeline-sync switch for Calendar and Reminders as the guide. The project-folder source shares its preview and confirmation with the guide. Diagnostics reads the pipeline ledger by local date and shows source counts, job states, waiting reasons, and gaps.

<a id="code"></a>

## 14. Where it is implemented

`apps/macos/Sources/Candid/DesignSystem/`:

| File | Responsible for |
|---|---|
| `Tokens.swift` | `TypeScale`, `Space`, `Radius`, `ControlHeight`, `Surface`, `Palette` — sections 4, 5, 6 |
| `VisualStyle.swift` | The three styles, saved appearance choices, the environment value, `WindowBackdrop`, `BehindWindowBlur` — section 3 |
| `Surfaces.swift` | Panel and floating surfaces, `fadesUnderChrome`, `InlinePanel` and the settings page components (`SettingsPage`, `SettingsGroup`, `settingsCard`, `AdvancedSection`, `SettingRow`, `FoldRow`, `SectionHeader`) — sections 3, 6, 7 |
| `Controls.swift` | The button, menu, choice, field and stepper components in the table of section 7 (`PrimaryButton` through `IconChipButton`, except `SwitchRow`) |
| `Indicators.swift` | Labels, status dots, hints and confirmation bars, source and usage indicators — sections 7, 8 |
| `FieldSurface.swift` | Fine edges and focus outlines for fields and editors. See [Surfaces](#surfaces). |
| `Motion.swift` | The named animations spring, snappy, bouncy, magnify, ambient, and the `enter` and `unfold` transitions — section 9 |

Listed as components in this document but not inside `DesignSystem/`: `SwitchRow` (`Views/Desktop/DesktopSettingsView.swift`), `PromptEditor` (`Views/Home/PromptEditor.swift`), `PresetTile` (`Views/Home/ModelSourcesView.swift`), `DateJumperView` (`Views/Home/DateJumper.swift`). These four do not match "Components first" (point 7 of section 2) and have not yet been moved into `DesignSystem/`.

| Content | Code | Test or check |
|---|---|---|
| Specimen page (section 1) | `Views/DesignSpecimen/DesignSpecimenView.swift`, added by `HomeRootView` under the `--design-specimen` launch argument | Manual acceptance |
| Style check (section 11) | `script/check_style.sh`, called first by `script/test.sh` | The script itself |
| UI text localization | `script/localize_sources.py`: `--check` checks that every literal containing Chinese is wrapped in `L(...)` and has an English entry; English is in `Resources/Localizable.en.json` | `test.sh` calls `--check`; `Tests/CandidLocalizationTests` |
| Timeline geometry (section 12) | `Views/Home/TimelineLaneLayout.swift` | `Tests/DesktopSessionTests/TimelineLaneLayoutTests.swift` |
| Floating panel layout and docking | `FloatingBall.swift`, `FloatingControl.swift`, `FloatingPanelPlacement.swift` | `Tests/DesktopSessionTests/FloatingPanelPlacementTests.swift` and mock window review |
| Menu bar panel (section 12.2) | `StatusItemController` in `CandidApp.swift`, `Views/Home/MenuBarPanel.swift`, `SurfaceStatus.swift` | `menushot`, `iconshot` and `menu state …` renders, real-copy smoke |
| Floating capsule and meeting question (section 12.3) | `FloatingBall.swift`, `FloatingAssistant.swift`, `Recording/CallRecordingReminder.swift` | `ballshot`, `callshot` and `ball state …` renders, real-copy smoke |

How the rules of `check_style.sh` map to this document (it scans only `Sources/Candid/`, excluding `DesignSystem/` and lines with `// style-exempt:`):

| Pattern checked | Matching rule |
|---|---|
| `.font(.system(size:…))`, `.font(.largeTitle/.title/…/.caption2)` | Section 4: use `typography(_:)`, do not write font sizes |
| `cornerRadius: <number>` | Section 6: corner radii use the four `Radius` levels |
| `Color.primary.opacity(` | Section 6: backgrounds use the four `Surface` shades |
| `Form {`, `GroupBox`, `DisclosureGroup`, `Divider()` | Section 7: `SettingRow`/`SettingsGroup`, `FoldRow`, thin dividers |
| `confirmationDialog`, `.alert(`, `.sheet(` | Section 2 point 3 and section 7: expand in place, `ConfirmButton`, `confirmCapsule` |
| `buttonStyle(.bordered`, `toggleStyle(.checkbox`, `pickerStyle(.segmented`, `menuStyle(.borderlessButton)` | Section 7: button, switch, choice and menu components |
| `ContentUnavailableView` | Section 8: an empty state says what is missing and gives a next step |

Without an automatic check: sections 5, 8, 9, 10, 12 and 13.

<a id="open"></a>

## 15. Not implemented and open items

| Item | Status | Note |
|---|---|---|
| Vertical Today home | Implemented | Design B. An activity opens the horizontal detail. An earlier AI conversation continues in the main window. [Design](../design/today.md#today) · [Feedback](../feedback.md#d6) |
| Organized results on each screenshot | Not implemented | Detail currently shows differences in recognized text. Messages and excerpts linked to the screenshot are still missing. [Feedback](../feedback.md#d5) |
| Reduce motion | Partly implemented | See section 9 |
| Move `SwitchRow`, `PromptEditor`, `PresetTile`, `DateJumperView` into `DesignSystem/` | Not implemented | See section 14 |
| Extraction and stability of app colors | Unverified | Section 5; not found inside `DesignSystem/` |
| Layout of model settings | Unverified | Last item of section 1, not checked one by one |
| Menu bar panel click and dismissal behavior | Unverified | `menushot` covers rendering. Native interactions need app verification. |
| Interactions in sections 12, 12.1 and 13 | Unverified | Only confirmed that the geometry layer has unit tests |

<a id="sources"></a>

## 16. Sources

All content was moved from the old `docs/legacy/design-system-v1.md`. For how the old sections map to this document, see the move-mapping page in that file.

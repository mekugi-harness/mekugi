# Conversation

## Requirements

- Provide unified composer editing across Main, live delegates, One-off, questions, and approval
  denials with atomic file, skill, selection, and image attachments (including image previews for
  host paths, uploads, and paste) and undo/redo/external-editor support.
- Queued composer input must not cancel an active logical agent wait.
- Support optional `mcat` recall of prior selections, skills, files, and submitted-image
  references via retained read-only files after context resets/compactions without replaying image
  pixels or re-reading unselected file bodies; deduplicate identical supplied source content.
- Support isolated `/oneoff` work-capable forks and read-only `/btw` side questions without
  polluting Main's transcript.

## Current approach (replaceable)

- **Transcript & drafts**: correlates live, restored, and replayed messages and public reasoning
  summaries into neutral values for Activity; owns grapheme-aware draft editing, undo/history (100
  entries + shared Codex `history.jsonl` recall), transient next-message predictions, and queued
  input promotion/restoration.
- **Follow-ups**: a final assistant reply may end with a standalone
  `<follow_up_actions>` trailer containing one to three `<action>`
  elements. Each contains literal, XML-escaped, single-line user text
  (up to 80 characters). Only the last completed reply on the editable
  thread offers active choices, not async updates or code examples.
  Selecting one starts a user turn without parsing a composer command,
  attaching the draft or replacing it. An offer suppresses predictions.
- **Attachments, presets, and skills**:
  - Forwards `@` / `@!` file/directory references (name-only 2-level gitignore-aware directory
    trees, ≤256 entries / 16 KiB) and `$skill` references for native acquisition; appends supplied
    selections/text uploads (≤96 KiB selection, ≤1 MiB combined text budget) as fenced Markdown.
  - `/presets` manages 10 text-only slots backed by Codex's native `tui.presets` (also surfaced
    in `$name` completions); `/skills` manages native Codex skill toggles while `skills-mgr`
    resolves managed skills.
- **Questions, approvals, and side threads**: shares one family question channel (sync before async;
  optional answer images/selections, option notes and recommended defaults) and per-thread approval records while keeping secret editors
  private to the terminal adapter. `/oneoff` opens one ephemeral work-capable fork.
  `/btw` opens a separate read-only answer dock on Main with tools disabled.
  Closing either deletes its thread. Replacing One-off deletes the old fork.

  Async answers commit independently by runtime question ID; unanswered siblings remain pending.
  Blocking responses include every question. Host replies use compact choices, written answers, or
  explicit skips; transcript and replay resolve choices against retained question options.
  Terminal previews follow option focus (side-by-side at ≥80 columns, stacked below otherwise);
  focused options can display either Markdown text or a structured leaf figure, Alt+Shift+Up/Down
  scrolls either preview, and Tab adds a note in either mode. Recommendations are separate
  indicators and never submit an answer.

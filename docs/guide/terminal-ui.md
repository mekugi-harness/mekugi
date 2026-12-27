# Terminal UI

Panes, composer controls and dialogs of the native terminal UI.

In a standalone terminal, Main starts at full width above two stat lines. Toggle Diff to split the view;
close it to restore full width. Main and One-off keep separate editable composers, settings and drafts;
subagent and historical views remain read-only. Narrow terminals show one pane.

The first stat line shows the displayed thread's model, context-window bar,
estimated cost (plus the session total on Main), input (↑) and output (↓) tokens,
Main's throughput, and how much of the account's `5h` and `Weekly` rate limits
is left once Codex reports it, as in `/status`. A limit turns amber with a quarter
left and red with a tenth left, and stays on a narrow line after the cost leaves.
The second names the displayed thread, its finished (✓) and
failed (!) subagent counts, the session title, the working directory, the
lines below the view after you scroll back (▼ N below), and the
arrow keys that act on an empty composer: ↓ roster and → diff (or ← main from
Diff), plus `ctrl+e` view. Narrow lines shorten the directory and title, then
drop the least important parts; failed counts outlast the title.

After a [project switch](agent-tools.md), the second line follows the
thread on screen. Main and One-off can have different directories.
`/status` and `/session` Overview show Main's current directory even if
already open. `/status` also lists Main's loaded instruction files.

A read-only composer shows muted `Read only`. The line above it still
shows the displayed thread's activity and elapsed time while it works.
It also shows running processes, then running agents, when present.
In a child thread, ↑ back to the named parent appears on that line.
Click a hint to use it.
A notice above the composer offers `[details]` when it hides text and `[×]` to dismiss it.

| Action | Shortcut |
| --- | --- |
| Open the Agents sheet (with subagents) | Down on an empty composer |
| Move between agents | Up / Down in the Agents sheet |
| Confirm the selected thread and close the Agents sheet | Enter in the sheet |
| Back one level / close a sheet | Left / Esc in the sheet |
| Return from a child to its parent | Up on an empty composer |
| Open Diff / return to Main | Right / Left on an empty composer |
| Show Main / toggle Diff / focus Agents | `Ctrl-B`, then `1` / `2` / `3` |
| Resize Main/Diff split | Drag its divider, or `Ctrl-B`, then Left/Right; repeat arrows within 500 ms without another prefix |
| Resize Diff navigator | `Ctrl-B`, then `[` / `]` |
| Browse displayed transcript | `Ctrl-B`, then PageUp / PageDown |
| Reload and keep drafts | `Ctrl-B`, then `Shift-R` |

Consecutive transcript events in the same non-default working directory share
an `In <directory>` heading. It stays at the top while its events are still
visible below it. Edit paths under the heading are shown relative to it.

The wheel scrolls under the pointer. Markdown supports colored code,
responsive tables, and terminal Mermaid flowcharts. Unsupported diagrams
remain source.

After sending a message, run `/title` to get a suggested name for Main.
Edit the suggested `/title TITLE` in the composer and press Enter to save,
or press Ctrl-C to discard it. You can also type `/title TITLE` directly,
even before your first message. For example, `/title suggest` sets the
name to “suggest”. A manual title skips automatic naming.

Otherwise a new session may make a separate GPT-6 Luna medium-reasoning
title request. If Luna or its credentials are unavailable, Mekugi
silently skips the request.
Notifications follow Codex's `tui.notifications`. See
[terminal controls](../../mekugi-tui/apps/mekugi/internal/terminalsession/SPEC.md),
native session naming, and
[notifications](../../mekugi-tui/modules/notifications/SPEC.md).

## Composer

With an OpenAI profile signed in to ChatGPT and `in_app_dictation`
enabled, press **F5** to dictate for up to 3 minutes and 20 seconds.
Press **F5** again or Enter to stop and insert editable text, or Esc to
discard it. The status line previews your words. Typing another edit
cancels recording. Audio streams to ChatGPT as you speak, not on Send.

The terminal uses `ffmpeg` on the machine running the TUI. It needs
microphone permission and the default PulseAudio input on Linux
(including PipeWire's PulseAudio service) or AVFoundation on macOS.
Over SSH, use the [browser microphone](remote.md) or forward PulseAudio
and set `PULSE_SERVER` on Linux.

- Enter steers; Tab queues. A shell-mode command queued while work is busy runs
  after that work settles rather than injecting its result into the active turn.
  Type `?` in an empty draft for shortcuts.
- Typing `/` lists slash commands. Until the session has a thread (while
  connecting or in the startup resume picker), the list offers only `/status`,
  `/session`, `/skills`, `/resume` and `/quit`.
- When a final reply offers next steps, click a choice or press its
  displayed key (`F1`, `F2` or `F3`). This sends the exact label as a new
  message and leaves your draft intact. Scroll to the bottom to see
  choices. They replace predictions for that reply.
- `/predictions` toggles next-message suggestions in the empty Main composer.
  Tab accepts a suggestion for editing; typing dismisses it. Suggestions are
  on by default for sessions using ChatGPT sign-in with the OpenAI provider.
- `/presets` (or `Ctrl-B`, then `p`) opens slots 1–9 and 0. Recall fills the composer without sending;
  the terminal keeps the previous draft in input history. New and Edit use `$EDITOR`
  in the terminal, like Ctrl+G, then ask for an optional label; Rename changes only
  the label. Without a label, the menu shows the input's first line. New, Edit,
  Rename and Delete manage slots, with confirmation before replacement or deletion;
  press `y` to confirm.
  Slots use Codex's native `tui.presets` on the execution machine, including its
  active user/profile configuration and labels.
  Existing Mekugi preset files remain untouched and unused. Presets contain text,
  not attachments.
- Type `/ps` or click the running-process count to inspect commands from
  Main and its children without stopping them. One running shell opens directly;
  otherwise use Up/Down and Enter to select a shell. The composer is hidden,
  but your draft stays intact. Only the output frame scrolls; End resumes
  following live output. Press `v` to open the exact invocation and `y` to
  copy it. Left backs out one level and Esc closes the inspector. Press `x`
  (or `s`) twice to stop the selected shell when available; any other key keeps
  it running. Stopping dismisses the inspector so failures stay visible.
- `@` attaches files; `@!` includes ignored files. VCS metadata is excluded;
  unreadable/oversized content has omission notices. Directories attach two-level
  trees honoring `.gitignore`, bounded to 256 entries/16 KiB with truncation notices.
- Type `$` and select an enabled skill to attach its instructions. Use
  `/skills` for Codex toggles and `skills-mgr` for managed skills.
- Select transcript or saved Diff text and press `r` to mention it.
- Attached file, upload, selection and skill text can include `@path` or
  `@"path with spaces"` to attach referenced files. Relative references resolve
  beside a native file, or from the workspace for uploads, selections and managed
  skills. The selected source counts as depth 1; depth 3 is the last acquired level.
  Deeper or failed reads show omission notices. Directory trees are not expanded.
- `/oneoff TASK` opens an isolated work-capable snapshot with a One-off tab beside
  Main. It inherits Main's tools, permissions, current model and reasoning
  effort. Main's transcript is hidden and used only as reference. It selects
  One-off immediately, keeps completed results available, and reports its own
  usage and cost in the footer. Main stays usable and receives no one-off
  transcript; file edits and other external effects still affect the shared
  workspace. Only one One-off is open; creating another offers Replace or Cancel.
  Up on its empty composer returns to Main without closing One-off.
  Esc interrupts active work without closing the conversation or clearing its draft.
  While idle, Esc closes it. One-off and BTW retain native history in
  internal threads hidden from normal session selection, archived when their
  operations close. Closed slots are not restored on resume.
- `/btw QUESTION` opens an independent temporary answer dock on Main. It stays
  alive but hidden while viewing One-off. Return to Main for `/oneoff`, `/fork`
  and `/btw`; repeat `/btw` for a follow-up. Esc on Main closes only that dock.
  The dock answers your questions without picking up Main's work.
  If its answer requires compaction, close the dock, compact Main and ask again.
- `/model` opens the model picker, without arguments. `/effort` (or
  `/reasoning`), `/persistent` (or `/persistence`), and `/tier` open pickers or accept values.
  `/persistent` toggles persistent reasoning on eligible models, opening an eligible-model picker
  when the current model does not support it and restoring the previous reasoning effort when
  disabled.
  `/tier default` clears the tier. Changes apply to the next turn.
  Model and reasoning controls, including Shift+Up/Down, target the selected Main
  or One-off conversation independently. Service-tier controls target Main.
- `/permission` (also `/permissions`) shows Main's permission profile and
  [remote write guard](approvals.md#approvals). Select a profile or turn
  the guard on or off. Esc cancels. Opening the picker does not pause
  the queue. The guard applies to new requests in this live thread.
  Profile and policy changes apply from the next turn. To set them
  together, use
  `/permissions PROFILE --approval-policy=on-request --reviewer=user`.
- `/compact` resets context: Enter requests it now, Tab queues until idle. `/clear` starts
  fresh while idle, preserving sessions/files. See [compaction](sessions.md#compaction-and-recovery).
  `/btw` requests use low reasoning when the model advertises it,
  preserving already-lower efforts and conversation settings.
- `/lock` prevents Esc/Ctrl-C interruption and Ctrl-C exit; `/unlock` restores them.
  The lock survives resume; explicit commands and steering still work.
- `/quit` releases an idle session without deleting its history. When work,
  including a shell still running after its turn, can either continue or be
  stopped, the inline prompt offers **Continue in background** or **Stop**.
  Stop targets the work that was running when the prompt opened, including
  work in delegates. Click it twice, or select it and press Enter.
  If `/quit` or Ctrl-C can’t check what’s running, choose **Stay attached**
  or **Detach**. Detaching leaves any work running. Esc keeps the terminal
  attached. `/detach` always leaves without prompting or stopping work.
- `/reload` restarts `mekugi` with the same options to pick up an updated
  install and resume Main. Press `Ctrl-B`, then `Shift-R` to reload while
  editing a draft or reading a delegate. Reload restores your Main and open
  One-off drafts, including attachments and caret positions, without sending
  them. It returns to the delegate you were reading if still available.
  If a draft can’t be restored, Mekugi prints any recoverable text or shows
  a warning. A managed app-server that supports idle restarts also restarts
  if it becomes idle within 500 ms after the terminal leaves. Otherwise work
  continues and the terminal explains why only the UI reloaded.
  If the native connection drops, the terminal shows **Reconnecting…**
  while it tries to resume your open threads. It does not resend input whose
  outcome is unknown. If recovery fails, use `--resume` to reattach to live
  work or reopen saved history.

Press Up in an empty Main composer to recall text for editing. With history
persistence enabled, new sessions using the same Codex home can recall
sent prompts, drafts cleared with Ctrl-C, and drafts left at normal exit.

Alt+Up or Shift+Left restores locally waiting input. Esc interrupts then resends only
uncommitted steers; committed input is never resent and Tab-queued input stays queued.
Without steers, Esc interrupts without resending. Ctrl-C clears the draft first, then
interrupts/restores input. Picker/help/selection dismissal takes precedence. Copying
needs OSC 52; Linux image paste needs `wl-paste` or `xclip`. See [input
details](../../mekugi-tui/apps/mekugi/internal/terminalsession/SPEC.md#layout-composer-and-dialogs).

## Answering questions

Use `/away` to let the current session family work until it needs your input.
The composer shows **Away** while approvals and questions wait without a
deadline or another model turn. Run `/away` again, send a message, or
answer a prompt to leave Away. The terminal and browser share this status.

When the agent asks several questions while it works, you can answer one
and leave the others open. Skipping a question closes it without an answer.
Your choice and any note appear with the original question, including when
you reopen the thread. A recommended option is not submitted for you.

## Live diff pane

Use `/live` to show or hide previews as the agent writes an `fs` edit.
For example, you might see `mode=ma` grow to `mode=manual` before the
file changes. A draft can change or disappear. Interrupting before the
cell runs leaves the file and Saved Diff untouched. An edit that depends
on shell output may have no preview.

Shell commands have no live preview. For [eligible agent commands](agent-tools.md#captured-changes),
look in Activity after exit to see what changed during that run. Default and
Events show the first ten files per Git capture with line counts and a count of
the remaining files. Press `Ctrl+E` to cycle to All and see every file.
Edits made with `fs` are not folded.

Saved Diff lists captured files, including edits outside the workspace and
in temporary directories. Select one to see its net patch.
For example, if one command adds a line and another removes it, Saved Diff
shows no net line change. Open either command in Activity to inspect its
own edit. A file that is too large to display does not hide other files.
Press `s` for the
navigator, `/` to filter, `n`/`p` to change files, or `[`/`]` to jump hunks.
Tab opens Changes by caller.
See [saved-review controls](../../mekugi-tui/modules/changehistory/SPEC.md#saved-review-presentation).

## Agents

Down on an empty composer opens the Agents sheet at the bottom of Main when the
session has subagents. Its heading shows the subagent counts and a color legend
for their roles. Up/Down switch the displayed thread without closing the sheet.
Up from the first subagent displays Main. `a` toggles between Main and the last
child; Esc closes the sheet without switching threads. Click a child in the
sheet to read its full transcript.
With the sheet closed, Up returns from a child view to its parent.
Child views are read-only and stream live updates while the subagent is loaded; the child stat line
shows its model, reasoning effort, service tier and working directory.
While One-off is open, the second stat line shows `Main • One-off`
tabs; click either to switch between Main and the separate editable conversation. In the transcript, Esc resumes following. Sheet rows show active time,
round trips, throughput, usage, estimated API cost, and composed captured edits; Main's
row is omitted because the stat lines carry its facts. Usage/rates survive resume while
retained; `≥` marks lower bounds, `?` uncertain edits, unavailable metrics stay blank.
Redirected sessions keep Codex input/output. See
[activity](../../mekugi-tui/modules/activity/SPEC.md).

## Output dialog

Click an attachment row to inspect the saved text or image. Tab and Shift+Tab
switch between sources. The dialog shows up to 1 MiB of text per attachment.
Agent messages and context resets keep shorter previews. If a preview is
missing, the dialog reports it without reading the current file.

In a grouped `Read`, hover a file to underline its line count. Click the
file to open its output in Details. The other reads stay available as tabs.
Code Mode `fs.readFile` events open the current file contents directly;
shell reads with recorded output show the original output instead.

Click output/errors/excerpts for retained content; `Ctrl-B !` opens the newest error.
Command output links in replies open the output sheet. Links to retained lines
jump to those lines. Local file and command output links use `#L12` for one
line or `#L12-L18` for an inclusive range. Older colon-suffixed links still work.
Supported command lists show each
command's streamed output, exit status and timing; missing boundaries are labeled
combined. Supported single commands and pipelines, including Bash timed commands,
show measured command time excluding startup and matching. Host-omitted text
cannot be recovered. Tab and Shift+Tab switch views; `/` searches, `n`/`N`
moves matches, and `y` copies. Left returns from Model-visible output to the
original view. Esc or `q` closes the sheet.
Select text to copy portions.
Local links read current UTF-8 files up to 8 MiB; relative paths use the workspace,
`:line` scrolls, reopening rereads. See [activity](../../mekugi-tui/modules/activity/SPEC.md).

## Image previews

Viewed and generated images appear in the transcript on Kitty- or Sixel-capable
terminals. On startup, Mekugi probes cell pixel dimensions (CSI `16t`) and
Kitty graphics support for native HiDPI inline rendering, wrapping sequences in
tmux DCS passthrough when running inside `tmux`. Expand activity with Ctrl-E
to show viewed images; generated images accompany their saved paths. Unsupported
terminals and unavailable files retain readable text entries. The
[browser UI](remote.md#browser-ui) also previews attached, viewed and generated
images.

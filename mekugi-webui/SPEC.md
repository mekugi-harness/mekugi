# Web UI

## Requirements

- Create, follow, and control threads across multiple explicitly selected execution machines with
  no default/implicit connection; the UI host may run separately from execution machines.
- Consume the reusable [Session API](../mekugi-tui/apps/mekugi/internal/sessionapi/CONTRACT.md) with terminal semantic-control and
  dialog parity.
- Support browser file uploads and execution-machine path attachments within the 32 MiB
  decoded-upload budget per message, with image previews.
- Play Markdown MP4 and WebM embeds inline and local video links in a
  dialog. Show generated Gemini videos in live and reopened replies.
  Fetch media through the execution machine, not transcript URLs.
- Show Antigravity slash commands as transcript activities, not chat
  bubbles. Show “Compacting context” during `/compact`. Keep accompanying
  messages and attachments separate from the command.
- Preview dictation in new and existing Codex, Antigravity and Gemini
  composers. Show interim text as the provider supplies it. Use Gemini
  Web speech with the draft's selected account or the chat's owner.
  On Codex draft focus, briefly preconnect to ChatGPT without
  starting transcription or capturing audio. Only an explicit dictation
  action starts recording. Show elapsed audio and a waveform inside the
  composer. Show “Starting AGY server…” only during an on-demand start,
  even if local recording has already begun.
  Stop allows immediate preview edits and inserts the reconciled final
  text without submission. Only the dedicated
  send action submits the finalized message. Cancel preserves the draft.
- Show cited command output automatically in assistant replies as a
  copyable code block. Apply the command row's inline limits to the
  script plus the cited lines (or all output for an unranged link).
  Only quote results the server confirms passed completion review.
  Leave long, unverified or unavailable results as links. Opening the
  block or link shows the full command in Details with the cited lines
  highlighted.
- Render compiled assistant views inline. Keep controls local to the
  displayed block as text streams. Render option previews without actions.
- Show “Hook running” above the composer while a hook is running in the
  active turn, including after the final reply. Requests for input or
  approval take priority.
- Offer follow-up actions on the latest completed or interrupted reply while idle.
  Mekugi, Antigravity and Gemini accept a trailing `follow_up_actions`
  frame with one to three plain `action` labels. Gemini also accepts
  `ElicitationsGroup` with separate labels and queries.
  Send a matching label as literal user input. If the query differs,
  show it first and require Send. Shift-click any action or choose Edit
  beside Send to append the query to the draft and focus the composer
  without sending. Leave attachments and approval
  checks intact. Hide choices after the turn. Skip automatic
  composer predictions for turns with actions.
- Edit composer attachment placeholders as indivisible units. Paste files
  at the selection. Undo and redo the placeholders and files together.
- Keep a submitted first message in the transcript, not the composer,
  while starting a thread. Restore the draft if preparation fails.
- Keep the next draft editable while a native reply awaits confirmation.
  Keep failed replies available for recovery without overwriting new
  text. Reconnect on a silent thread sync timeout without replaying input.
- Show permission profile labels in model settings and the composer.
  Keep the live thread's remote write guard switch beside the profile
  picker when available. Each setting changes independently.
- Preserve queued edits across browser and native clients, including retraction for editing and
  steering queued input without losing text or attachments.
- Keep pickers, commands, live diffs, saved changes, images, and shell highlighting responsive on
  desktop and phone layouts (light and dark), showing worktree directory names and omitting
  expansion controls on empty items.
- Show incoming questions and approvals across connected machines without
  opening a dialog. Link each request to its thread and show the reason
  when available. Keep in-app notifications independent of opt-in browser
  notifications. Remove resolved requests without marking threads read.
- Show masked sudo password and GPG passphrase prompts separately from
  approvals. Require a secure browser context and WSS or loopback connector
  to enter a secret. Otherwise direct the user to the terminal and allow
  cancellation. Never save, retry, or submit secrets as conversation input.
- Offer a browser display setting for disabling Live Diff without disabling Saved Diff.
- Show Main/delegate public reasoning summaries, spawn assignments, and per-agent usage/cost
  without raw reasoning or duplicate completion entries.
- Keep work server-owned: closing the browser or connector leaves threads running; ending a thread
  is explicit.

## Current availability gap

Native-local filesystem/editor actions remain native-terminal-only.

## Current approach (replaceable)

- `mekugi web` serves embedded Svelte assets built with `just webui` (503 if
  unbuilt) and stores configured machines server-side via `/api/machines`. It
  holds no runtimes or proxy routes.
  Browser connections go directly to each machine's
  [Connector](../internal/connector/SPEC.md)
  over the [Web UI contract](CONTRACT.md).
- **Machines & PWA**: machine names, connector URLs, and bearer tokens store on the `mekugi web`
  server in a private JSON file (`--machines-file`, defaulting to
  `$XDG_STATE_HOME/mekugi/web/machines.json`, never URLs/cookies); installable as an online
  standalone PWA over HTTPS or localhost.
- **Machine workbench**: the sidebar shows connection state and activity across configured
  machines. Selecting one scopes the thread list, workspace and activity filters, and new
  threads. Chat and composition keep the machine visible. Missing targets require selection.
- **Chat layout & controls**: with multiple machines the sidebar defaults
  to all standalone threads. On narrow screens, show the sidebar thread
  cards at home and open the workbench only on selecting Threads.
  Running rows use the sidebar spinner. Scrolling away from the latest
  message stops following output, including during a slow swipe.
  Fresh threads appear only after the first
  turn starts, even when another client creates them. Both scopes and
  the workbench sort by total score, then latest update (falling back
  to start time), descending.
  Count one activity: approval 200, question 120, command wait 40,
  retry or usage-reset wait 35, other active work 50, otherwise 0.
  Approvals take precedence over questions and both override work.
  Add unread 30, pending wake-up 20 (including due), and pinned 15
  independently, once each.
  A sidebar dot marks unread messages
  (assistant messages, final replies, and async user messages).
  Keep background results unread after the transcript detaches.
  An online idle or reminder-waiting thread with scheduled wake-ups shows a moon and the
  countdown to the earliest alarm, or Due until admitted. Active work
  and requests for attention take precedence. Keep the bell visible until
  the last approval or question is resolved, including async questions in
  other loaded threads. Show the local wake time
  above the composer while sleeping. The transcript distinguishes
  scheduling from actual wake-up, including the optional reason.
  Existing threads without read history start clear. Opening a thread
  from the list or switcher, focusing its transcript or composer, or sending
  a message marks it read. Opening an unread thread from a list or
  switcher jumps to its first unread message without following new
  output. Latest resumes following.
  Opening a thread preserves the selected scope. In All machines, New thread
  uses the current or last selected machine, even when offline. Without a
  saved selection, it uses the first connected machine or the first configured
  one. The draft page lets you switch machines before sending.
  New thread lists applicable profiles before the model picker for
  Responses providers. The selected profile scopes both the model list
  and thread startup. For Gemini Web, offer the account's live catalog,
  account selector and workspace-context switch instead. Track the
  selected account on resume without prompting for a ChatGPT login.
  Workspace filters include nested worktrees, which are hidden from new
  thread suggestions.
  The composer shares `/`, `@`, `$`, `!`, presets, model/effort/Fast pickers,
  active-process bar with Stop, and Retry/Edit/Discard recovery for
  rejected submissions. Transcript and details selections offer Reference
  for the active answer, note or composer. Native threads also offer
  Ask in /btw when the provider supports side threads.
  The title, sidebar and workbench share a thread menu with Pin or Unpin,
  Rename, Fork (except Gemini and agents without fork support), Archive
  and Delete or Close when supported. List actions target their own row.
  Session details stay on the title.
  The inspector hosts Agents, Changes and Details. Changes groups files
  by user turn, latest expanded first, with a cumulative view and caller
  filter. Hide change IDs until the reader asks for the original patches.
  Show each ID with its own hunks, never as a claim about merged lines.
  It opens at the bottom in portrait or on phones, and on the right otherwise.
  Narrow panes use an overlay instead of a dock. Live edits stream
  beside the transcript, or below it in a narrow pane, with independent per-card scrolling.
- See [Server, connector and browser guide](../docs/guide/remote.md) for deployment and
  Docker Compose setup.

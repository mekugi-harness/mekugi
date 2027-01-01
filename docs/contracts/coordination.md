# Native agent coordination

## Requirements

Inherited from [product requirements](../product.md#user-requirements):
- Keep stock Codex V2 as the owner of execution, agent membership, scheduling, messages,
  interruption, completion, restoration, and delivery. Do not maintain a second assignment ledger,
  wait state machine, or conversation store.
- Preserve one interactive UI, the stock JavaScript execution interface and
  product-local resume. Keep stock non-wait tool names and schemas except
  for the completion-driven shell contract below.
- Fresh delegates can start preloaded with selected sources under their own permissions; assignments
  and messages can snapshot explicit source references at send time.
- Parents can wait for any or all current descendant outcomes without polling; addressed messages
  wake waits. A timed progress summary requires new retained edit evidence
  and includes those edits.
- Side questions (`btw`) answer from cloned context without mutating or steering primary work.

## Boundary contract

- **Authority & identity**: native identity resolution governs access; arguments and labels never
  grant authority. Address agents by relative/canonical task path or exact thread ID where
  supported. Foreign cross-session access grants no spawn, follow-up, interruption, reset, or
  cold-restore authority, and local failures never fall back to foreign targets.
- **Prepared children & source snapshots**: malformed top-level preload references reject spawn
  before starting a child; individual read failures remain visible alongside acquired sources.
  Message/assignment file references freeze under recipient authority at send time so later edits or
  retries do not alter them. Automatic message/final attachments omit changes authored by the
  recipient.
- **Waits & reset**: `wait_agent` accepts optional `wait_mode` (`any`/`all`) and `yield_time_ms`
  (no `timeout_ms`, `compact`, or `reload` fields). Omitting `yield_time_ms` disables timed yields.
  Accepting a wait does not deliver a descendant's final reply. The parent
  receives that reply separately, whether the outcome was ready before the wait
  or became ready during it. An interrupted assignment reports an interrupted
  result to its parent. On cold resume, the parent checks saved spawns and
  accepted follow-ups against outcomes. A missing worker with no recorded
  or queued result reports interruption without starting another worker turn.
  A queued message alone does not assign work.
  `new_context` owns summary-free reset and source reload separately (wait-specific reset
  composition is deferred; a `new_context` acknowledgement is not completion proof).
- **Native waits**: [ADR-0007](../adr/0007-native-waits.md) defines
  `wait_for` inside `exec`. Use a short first-person `reason` for the
  next action. Steering returns control without killing a command or
  deleting an independent reminder. A resumed tool needs another model
  request, not another harness turn.
- **One-shot reminders**: in a saved main thread on the managed daemon,
  omit `session_ids` and pass either `after` (a
  positive integer followed by `s`, `m`, `h` or `d`) or `at` (RFC 3339
  with offset). Optional `reason` is an agent-written label up to 512 bytes.
  The receipt contains `id` and UTC `at`. Up to 32 alarms can be pending per
  thread. There is no recurrence or shell process.
  On connection and alarm changes the managed daemon broadcasts
  `thread/wakeups/changed`. Its `nextAt` map replaces the previous snapshot:
  each thread with alarms maps to its earliest deadline in Unix seconds
  rounded up, not the retry time. No reasons or scopes are disclosed
  in the snapshot. Scheduling and delivery (in the waiting turn or a
  new automatic turn) emit retained `functions` outputs `schedule_wakeup` and
  `scheduled_wakeup`, carrying the scheduled and actual UTC `at` times
  respectively and the optional `reason`. These are not model inputs.
  The daemon offers the claim to the live waiter for that exact alarm.
  The waiter consumes it before returning `wait_elapsed`. After steering,
  `steered` returns the scheduled ID and time, not a second alarm.
  When no waiter remains, including after startup recovery, the daemon
  restores the original thread and starts an automatic turn only when idle.
  It may prepare the next unloaded thread up to 30 seconds before its
  deadline. Preparation neither claims the alarm nor starts its turn.
  A deadline is the earliest start, not a guarantee under host load.
  Delivery uses a tagged internal event, not a new user request or permission.
  A changed execution scope defers delivery. Archiving cancels pending alarms.
  Only the current unexpired claim can consume an alarm, either at
  live delivery or at new task registration. After admission the alarm
  is spent even if the turn is interrupted. The alarm survives restart,
  not the running shell or its handles.
- **Shell sessions** use `exec_command` as their sole launcher. The default
  foreground wait pauses the JavaScript cell deadline until exit or a single
  handoff at the runtime threshold. `background: true` hands off on launch.
  Background handoffs return a `session_id`, `status: "backgrounded"`
  and `handoff_reason` of `foreground_wait_elapsed` or `requested`.
  A live PTY (`tty: true`) returns `status: "interactive"` and a session
  ID after its first batch unless explicitly backgrounded. Native cells
  have no stdin tool. Neither shell tool accepts `yield_time_ms`. Final
  results report `completed`, including errors.
  Bash reviews the bounded completion transcript before any waiting caller
  receives it. Waits and notices narrow the same in-memory snapshot.
  On background completion the owner receives the reviewed result as data.
  Output uses up to 512 tokens within the original budget. Longer output
  is clipped to a tail. An active wait can deliver the output directly,
  leaving only a short notice.
  Blocked results expose neither output nor the log path.
  `wait_for({})` waits for all uncollected shell sessions handed off
  in this JavaScript cell, including those already finished. Each wait
  snapshots its selection when it starts. With none it returns immediately.
  A delivered result (implicit or explicit) leaves the implicit selection;
  a pending session stays eligible. A completion notice is not collection.
  Pass a nonempty `session_ids` array to select specific sessions, including
  earlier cells. The wait targets all selected IDs. There is no `wait_mode`.

  With explicit IDs, `after` or `at` sets a command deadline, not an
  alarm. Only completion of all selected commands, steering or that
  deadline wakes the wait. No idle or 330-second observation yield
  applies. Returning drops the timer. A timeout does not kill a process.
  With a time but no IDs, the call is always a reminder, even when
  this cell has uncollected commands. A `PreToolUse` rewrite can change
  a duration but cannot switch among these three wait types.

  Native waits pause the ordinary cell timer.
  They return `wake_reason`, `waited_ms`, `results` and `pending`.
  Each selected ID appears once per wait. Explicit IDs follow request
  order within each array. Completed results remain available until
  eviction or shutdown. A blocked item returns only
  `session_id`, `event_call_id`, `status: "completed"` and `result_blocked: true`.
  Only a delivered wait suppresses the unattended output. Review alone
  does not count as delivery.

  - `completed`: all selected results are ready, regardless of exit code.
  - `command_failed`: an ordinary multi-command wait has a reviewed,
    unblocked nonzero exit and still has pending commands. Return all
    ready results. Other commands keep running.
  - `wait_elapsed`: the explicit deadline, or 300 seconds by default,
    even with output or partial completions.
  - `output_idle`: a non-PTY was silent for 120 seconds within this wait.
    This fires once per silence, including silence observed at handoff.
  - `interactive_output`: a fresh background PTY batch is ready.
  - `steered`: user input is queued, not an internal command notice.

  Pending items report `session_id`, `status`, `elapsed_ms` and `idle_ms`.
  A `running` or `interactive` item may include `log_path` and a new
  in-memory `output_tail` (256 tokens each, 1024 total). Steering and
  `finalizing` (exit through Bash review) return metadata only.
  Rewait on pending IDs. Wakes and wait interruption leave commands alive.
  Ordinary shell observation yields after at most 330 seconds from the
  first paused shell call, even across overlapping or sequential calls.
  An explicit timed wait clears that cap once concurrent ordinary shell
  calls finish. The cell stays live. Elicitation delays delivery, not
  the observation clocks.
  A hard `timeout_ms` or command cancellation stops the process group and
  flushes partial output. Large results include a bounded tail. When the
  log is available, `total_lines` and `log_path` describe the session log
  with ANSI escapes and redraws removed. A logging failure can return
  `log_error` and a tail from the captured stream without a `log_path`.
  Managed one-shot execution exposes no command handles, command waits
  or stdin. Eligible threads can still set time-only reminders.

  Gemini and ACP use the same `tools.wait_for` in `exec`, including
  early failure, command deadlines and rereading explicit IDs.
  Gemini's HTTP deadline may yield the cell while the wait continues.
  Resume the cell with `wait`, not another `wait_for`. ACP/MCP's
  `yield_time_ms` applies to the cell, not the shell wait.

  ACP has no native turn. A time-only wait returns `scheduled` with
  the ID and UTC time. The connector registers alarms from the server's
  `Reminders:` JSON header when the cell returns or yields. The header
  precedes the wall time, never the cell's printed output alone.
  Display receipt lookup can fail without losing the alarm. Replaying
  a transcript does not register it again.

  Each unblocked native shell output includes `truncated`, `original_token_count`
  and `returned_token_count`. The counts estimate tokens from captured bytes
  and returned UTF-8 bytes respectively, rounding up at four bytes per token.
  They cover the current batch or, for a wait, the selected transcript.
  `truncated` reports clipping by the output or collection limit. A timeout
  can leave a log even with `truncated: false`. The combined stdout and stderr
  in `output` contain no added warning or omission text. A clipped result
  uses the normalized log tail when available. Check before parsing, since
  even a partial JSON number can parse successfully.

  ```js
  const r = await tools.exec_command("printf 12345");
  if (r.status === "completed" && r.exit_code === 0 && !r.truncated) {
    text(JSON.parse(r.output));
  }
  ```

- **Command evidence**: Native assigns each shell launch a thread-local
  run number and its invocation position in the launching JavaScript cell.
  `[r7:2]` identifies run `r7`, the second `exec_command` in that cell.
  The first omits `:1`. A wait keeps the original run and position.
  Neither completion order nor print order assigns identity.

  The model receives the run and status even for silent, suppressed or
  clipped output. A status receipt contains no command, output or path.
  `text(r.output)` and `text([r.exit_code, r.output])` print an identified
  body as plain lines. `text.lines(r.output, first, last?)` selects
  1-based inclusive lines within the returned body, defaulting to one
  line. Tail labels use original log lines when known. Invalid ranges
  and sources without a known line mapping are rejected. These helpers
  do not fetch omitted bytes. Other JavaScript values retain their usual
  serialization. Derived text, literals, empty strings and shared strings
  without a unique source do not establish provenance.

  A completed, reviewed run can be cited in a reply as
  `[failure](mekugi:run/r7#L12-L18)`. At message completion, native
  expands inline Markdown destinations to permanent event IDs for both
  clients. Pending and blocked runs do not grant a link. Existing event
  links, unknown handles, code and prose are untouched. Private history
  metadata retains the bindings, never a second copy of the transcript.

- **Capture-aware progress & final delivery**: no new captured changes means no
  progress summary or wake. The native tool-free progress executor receives
  retained change IDs, changed paths, and capture coverage, not diffs. It
  collects changed targets into one yield without mutating primary history.
  Final delivery attaches unseen changes individually, without folding in
  intervening edits, and advances tracking only on confirmed delivery.
- **Side questions**: branch before ordinary delivery via the restricted auxiliary executor (no
  tools, no primary mutation, no fallback to messaging/steering on failure).
- **Observability & feature use**: passive native inspection reads settings/context/compaction
  counts without starting or restoring unloaded threads. Native feature-use counters are demand-read
  and never gate execution.

## Current approach (replaceable)

- Native `thread_manager` owns trees, forks, passive inspection and routing
  between loaded families in that manager. Progress and final delivery read
  immutable IDs from the family's native change store.
- Full-history children use native history forking (inheriting settings/cwd without inheriting
  execution, approval, or process handles).
- Progress `yield_time_ms` enforces a 5-minute minimum interval.
- Cross-session communication reuses stock Codex local/remote message boards alongside direct
  foreign message/BTW/list/inspect calls to a loaded native target.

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
- **Shell sessions** use `exec_command` as their sole launcher. The default
  foreground wait pauses the JavaScript cell deadline until exit or a single
  handoff at the runtime threshold. `background: true` hands off on launch.
  Background handoffs return a `session_id`, `status: "backgrounded"`
  and `handoff_reason` of `foreground_wait_elapsed` or `requested`.
  A live PTY (`tty: true`) returns `status: "interactive"` and a session
  ID after its first batch unless explicitly backgrounded. It accepts
  nonempty `write_stdin` input. Neither shell tool accepts
  `yield_time_ms`. Final results report `completed`, including errors.
  On background completion the owner receives the reviewed result as data.
  Output uses up to 512 tokens within the original budget. Longer output
  is clipped to a tail. An active wait or terminal write can deliver the
  output directly, leaving only a short notice.
  Blocked results expose neither output nor the log path.
  `wait_command({session_ids, wait_mode})` pauses the cell deadline until
  any (default) or all selected commands finish. Its `results` include
  already completed commands in selection order. Results remain available
  until eviction or shutdown. Interrupting this wait leaves commands alive.
  A hard `timeout_ms` or command cancellation stops the process group and
  flushes partial output. Large results include a bounded tail. When the
  log is available, `total_lines` and `log_path` describe the session log
  with ANSI escapes and redraws removed. A logging failure can return
  `log_error` and a tail from the captured stream without a `log_path`.
  Managed one-shot execution exposes no handles, waits or stdin.

  Every JavaScript shell result includes `truncated`, `original_token_count`
  and `returned_token_count`. The counts estimate tokens from captured bytes
  and returned UTF-8 bytes respectively, rounding up at four bytes per token.
  They cover the current batch or, for a wait, the selected transcript.
  `truncated` reports clipping by the output or collection limit. A timeout
  can leave a log even with `truncated: false`. The combined stdout and stderr
  in `output` contain no added warning or omission text. A clipped result
  uses the normalized log tail when available. Check before parsing, since
  even a partial JSON number can parse successfully.

  ```js
  const r = await tools.exec_command({cmd: "printf 12345"});
  if (r.status === "completed" && r.exit_code === 0 && !r.truncated) {
    text(JSON.parse(r.output));
  }
  ```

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

# ADR-0005: Native Gemini Web Backend in `mekugi-app-server`

- Status: Accepted
- Date: 2026-12-28
- Revised: 2026-12-30
- Related: [ADR-0003](0003-webui-acp-connector-bridge.md),
  [ADR-0004](0004-agy-acp-mekugi-codemode.md)

## Decision

**Gemini Web is a provider, not a second implementation of Codex.**
Use the same native thread, turn, input, execution, event and history paths
as GPT. Change how the model is reached, not how Mekugi runs a session.

The ACP integration maintained its own view of a Gemini conversation.
The first native experiment still bypassed parts of the Rust pipeline.
A real turn contained reasoning and commands, but reopening it showed only
the request and answer. Rust already handles command classification, file
reads, searches and clickable diffs. Removing the bypass restores that
behavior. There is no Gemini-specific work to do on those features.

## What is banned

- **No second thread or turn lifecycle.** No Gemini session store, shadow
  thread, separate sidebar state, transcript cache or rollout writer.
  No polling Google to reconcile history, working state, pins or unread
  flags. Mekugi owns these conversations. Out-of-band editing is out of
  scope.
- **No parallel projection.** No Gemini event reducer, notification builder,
  replay converter, shell parser, Code Mode parser or answer UI parser.
  Do not reconstruct calls from prose, command strings or remote history.
  Emitting lookalike native JSON from another pipeline is still a fork.
- **No parallel prompt.** No manual discovery, concatenation or formatting
  of instructions, skills, environment, tools or user input in any language.
  No synthetic thread or prompt-debug path to approximate a real turn.
  No Gemini preamble, bracketed Devbox hint, custom context wrapper or
  suffix after the request. Send **no model instructions**, not even the
  stripped version. This does not remove standing project instructions.
- **No execution journal.** Remove `devbox-exec-history.jsonl` from both
  the producer and consumers. No writing, polling, tailing, per-chat copies
  or replacement side logs. Do not guess ownership from timestamps,
  workspace paths or chat labels.
- **No second Gemini chat route.** Remove the superseded Gemini ACP adapter,
  `acp:gemini:*` routing and Gemini-specific WebUI projection in the same
  change. No fallback, parallel mode or later migration phase. Leave other
  ACP providers alone.
- **No unrelated rewrites.** Keep the native diff small, mostly additions
  needed to adapt Gemini. Do not move dictation into `codex-rs`, copy shared
  schemas or guidance into MCP, or change shared receipt IDs just to fit
  Gemini. Justify every hunk in `codex-rs/code-mode/src/receipts.rs`
  against an actual gap. Preserve behavior outside the adapter.

## Ownership and data flow

### Native thread and provider boundary

Start a normal thread with `model_provider = "gemini-web"`. Use the real
Codex turn input and feed provider output into the existing Rust event
stream **before** native projection. The same code owns notifications,
`ThreadItem` identity, `codex-rollout` persistence, paginated history and
resume. WebUI and TUI consume their usual APIs.

Keep Gemini-specific transport in a thin Bun/TypeScript adapter using
`GeminiWebClient` and the existing cookie and account code. Its job is
wire encoding, uploads, streaming, continuation and remote control.
A subprocess may carry provider data over stdio. It does not run a second
agent loop, manufacture UI items or decide what to save.

Use the ordinary `codex-state` thread and rollout for project, title,
recency, working/idle, read/unread, pins, sections, archive, wake-ups,
live diffs and change history. Keep only provider binding data in
`thread_external_backends`, keyed by local thread ID with cascade delete:
account, remote conversation, response and choice IDs, continuation token
and pending reload selection. Resume the complete cursor on the same
account. Allow only one active turn per thread.

### Turn input

- With workspace context enabled, let Codex build input for the selected
  project. Codex runs the hooks configured in `.codex` under its normal
  trust rules. The adapter uses the resulting context without knowing
  which files a hook reads. Native hook context identifies its hook name
  and event in a `<hook>` frame for Gemini.
- Share request-only reply formatting with Responses (interactive follow-up
  actions or eligible child summaries). Keep it out of stored history
  and suspended tool replies. This is not the Codex base prompt.
- Keep standing instructions (including applicable `AGENTS.md` files),
  `environment_facts` and the `skills-mgr` catalog in their native roles,
  frames and order on initial load and reset. Do not resend the full preload
  on bound follow-ups. Preserve the workspace-context opt-out across resume.
- Preserve structured input and the original user message in history.
  Use normal completion and attachment handling: bare `@` offers workspace
  files, selected `$skill` attaches its `SKILL.md`, and text references
  supply their contents. Forward local and inline images, files and other
  media through Gemini uploads. Do not reduce input to plain text.
- Put the per-turn receipt pragma instruction **before** the user request
  in an existing native context frame. Keep the warning against dumping
  base64 via `text()` in the gateway description, not a model prompt.

### Execution and output

Keep the single **Mekugi Devbox** Connected App. The public FastMCP
gateway owns OAuth, account authorization, Streamable HTTP and Gemini
schema adaptation. It forwards only `exec` and `wait` to one authenticated
private bridge. [Command waits and reminders](0007-native-waits.md) use
`tools.wait_for` inside `exec`. The bridge serves the native specs
and submits calls through the same user's live turn socket. It cannot
choose a machine, run JavaScript or start a session.

Without workspace context there is no socket or ticket. Steer and retry
rotate the ticket before a new exchange. A wait requires a cell handle
bound to that ticket. Bound HTTP replies to 25 seconds, including nested
waits and approvals. Yielding the cell does not approve its pending work.
Reject expired requests and repeated request IDs without repeating
effects. Keep only the latest reply for delivery retries in the turn.

The native turn owns the selected directory, effective MCP catalog,
permissions, execution and receipt IDs. Keep compact namespace guidance
and discover configured tools lazily via `ALL_TOOLS`. Keep distinct calls
across cells and drain accepted events before closing the turn. Do not
turn tools into assistant text or save just the final answer.

Forward provider reasoning summaries through the native summary stream
and completed summary field. Do not clear them on completion or hide them
because Gemini lacks a reasoning-effort selector. Let the same Rust path
handle tool activity, edits, interactive answers and retained history.

## Preserve Gemini behavior

Removing the old integration removes duplicate machinery, not features.

- Keep account sync. For new and resumed threads, populate the model picker
  from Gemini's live catalog for the account. Do not hardcode a list or
  infer model availability from the subscription tier.
- Use Task mode, including for images. No GPT defaults, OpenAI profile or
  sign-in, reasoning-level picker, or inapplicable Codex profile and
  hook-trust requests. Preserve applicable tool confirmations.
- Prefer available accounts by remaining five-hour quota, then weekly
  quota. Show remaining quota. Do not silently accept a downgrade, even
  when only the model name identifies it. Wait for reset when exhausted.
  Never retry a request after output or possible tool execution.
- Stop and downgrade rejection must cancel generation at Google, not just
  disconnect the UI. Stop also cancels a pending retry. Record interruption
  as interrupted. Recover from transient startup failure and worker exit
  without restarting the app-server or replaying side effects.
- Keep bounded step-limit auto-continue within the same turn. Hide its
  control marker and synthetic continuation from the transcript. Keep
  async questions, messages and actual scheduled wake-ups. Prose alone
  cannot arm a timer.
- Keep Gemini speech and dictation in the connector and TypeScript.
  The microphone works in drafts and existing threads without ChatGPT.
  Account refresh or early speech-stream closure must not lose text or
  unexpectedly end recording.

## Reset and unsupported operations

`thread/compact/start` means **summary-free rollover**. Keep the local
thread ID and history. Retain the requested reload selection or the previous
agent's preload sources, clear the old binding including its token, and
append the standard context-reset marker. Start a fresh remote conversation
with standing instructions and the selected sources. Delete the old remote
conversation. Log remote cleanup failures without wedging local reset.
Thread deletion also cleans up its remote conversation.

Gemini cannot truncate or branch remote state. Advertise reset support
but disable rollback, revert and preview, fork and attached side threads
in the clients. Reject unsupported requests on the server before mutation,
including forks with `attach_to_source`. Use the shared protocol capability
type, not a second client definition.

## Acceptance

Review the diff against `main`. Identify the Gemini-specific additions,
the deleted route and the existing Rust owners now used. Test the adapter
boundary, not a second copy of native behavior. Cover initial, follow-up
and reset input, attachments, direct receipt delivery, interruption,
concurrency and continuation after restart. Check that a configured hook
supplies context only when enabled and that the picker tracks changes
to the provider catalog even when the account tier stays the same.

Use matching builds of current `main` plus the changes in Mekugi and
Mekugi MCP, including the bridge and WebUI. A local preview does not
require a push. Use HTTPS and WSS for microphone testing. Verify a real
Gemini turn in the normal UI while streaming, after completion and after
restart and reopen. Compare the same turn's summaries, tools, changes and
answer. Mocks, service health or a saved request and answer alone do not
prove integration.

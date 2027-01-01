# Mekugi native fork changelog

This inventories the intentional native runtime, protocol, and distribution
differences from stock Codex. It excludes the host clients and changes already
in upstream Codex.

The fork started at `rust-v0.169.0`. The current comparison baseline is
`rust-v0.173.0`. Upstream imports are squashes.
Compare the release tree directly with the fork tree, not their Git merge base:

```sh
git fetch https://github.com/openai/codex.git tag rust-v0.173.0
git diff rust-v0.173.0 HEAD
```

## Runtime and distribution

- The built-in `gemini-web` provider streams Task responses through the
  native turn. It uses a bundled Bun adapter, not a Responses endpoint.
  `model/list` accepts provider and account selection and returns optional
  account limits. Native threads expose optional provider capabilities.
  Local state migrations bind the account, conversation mode (`work` or
  `chat`), and remote cursor to a thread. Chat mode exposes Low, Medium,
  and High thinking levels via `model_reasoning_effort` for non-Auto
  models while Work mode leaves reasoning effort unset. Reset rotates the remote conversation without a summary.
  Fork, side threads, rollback and revert are unavailable on this route.
  Gemini Web uses the native context window and reset settings, with a
  maximum of 1,000,000 tokens. It omits permission instructions without
  changing enforcement and skips unchanged hook guidance on resume.
  Gemini hook context names the command or MCP tool and event.
  Workspace-enabled Gemini Web conversations inject the stripped Mekugi
  base prompt, Devbox Code Mode catalog, PATH-discovered session shell
  helpers and Gemini guidance in the first request (before follow-up
  actions), omitting them on follow-up turns once a remote cursor exists.
  Idle resets mark the initial context in local history so the first turn
  can refresh stale catalogs without replacing retained inputs.
  Gemini Web disables guardian auto-review and routes MCP and tool
  approvals to the user. Retryable Gemini Web upstream errors (including
  unconfirmed model degradation) map to native stream retries while
  deferring remote cursor persistence until text, tool calls,
  confirmations, or completion arrive.
- Samples without provider counts refresh the context estimate without
  adding to cumulative usage or reporting estimated throughput.
- `--turn-bridge-listen` serves authenticated private Gemini tool specs
  and forwards `exec` and `wait` to a live native
  turn. The bridge alone accepts `receipt` in an `exec` pragma.
  Calls require workspace context, a current ticket and a request ID.
  Cell handles are valid only with the issuing ticket. Gemini can yield
  during a pending approval without authorizing the operation.
  The native turn retains its ordinary MCP policy and receipt IDs.
  The `/tool-specs` MCP descriptions stay thin so deferred MCP loading
  does not hide Code Mode instructions or shell helpers.
  Fresh Devbox context blocks also list live active cells and background
  processes when non-empty. Devbox `exec` and `wait` default
  `yield_time_ms` to the 20s ceiling.
  An empty workspace file query lists completion candidates.
- Code mode is streamlined into a minimal harness: `code_mode_only` and
  `code_mode_tool_search` toggles are removed (code mode is always enabled
  and deferred tools are discovered via `ALL_TOOLS` instead of
  `tool_search`), `web__run` is deferred with schemas stripped to one-line
  summaries in `exec`, and unused upstream tools and globals are removed
  (`tool_search`, `write_stdin`, MCP resource tools, `setTimeout` /
  `clearTimeout`, `notify`, `yield_control`, `wait_for_environment`,
  `request_permissions`, plugin-install tools and their suggestion fetches,
  `skills__*` tools, `test_sync_tool`, and the memories feature/crates).

- The native workspace targets the 0.180.0 model client contract for GPT-6.3
  Astra. This version drives catalog discovery, cache compatibility and request
  metadata; it is distinct from the full source import baseline above.
  The runtime recognizes the stream's buffering-release event and estimates
  inline audio in history by recovered PCM duration or a bounded fallback,
  independently of tool-output admission and replay.
- The native binaries are `mekugi-app-server` and `codex-code-mode-host`.
  Mekugi does not ship the stock CLI, TUI, standalone exec client, SDKs,
  or Linux `bwrap`. The stock daemon and remote client are absent; Mekugi
  owns its app-server lifecycle and private control socket.
  Its private `--auth` entry point runs login, status and logout over
  the launcher's inherited socket using existing v2 account RPCs. Unlike
  the stock CLI, it uses the running daemon's credential store and does
  not require a separate Codex executable.
  `mekugi-app-server` also exposes a hidden `--code-mode-mcp` mode that serves
  a localhost Streamable HTTP MCP endpoint (`exec`, `wait`,
  `title`), with `--code-mode-mcp-max-yield-ms` to raise
  the per-call yield cap above the 120s default (up to 300s), `GET /mcp` SSE
  `roots/list` session-workdir tracking, and `POST /sessions/{id}/owner` plus
  `mcpSessionId` receipt metadata for out-of-band ACP session attribution.
  Nested `exec_command` and `wait_for` pause the cell deadline.
  The configured yield cap bounds the initial foreground wait.
  Async questions, messages and `cd(path)` are nested in `exec`, alongside
  `fs`, `utils` and `ui`. The server uses its sibling `codex-code-mode-host`
  for bundled ACP sessions. The hidden
  `--environment-context` probe renders the local workspace, shell,
  date, timezone and host/Git facts without a native turn. The standalone
  `--environment-facts` probe remains available. The MCP server derives
  shell tools from the native handlers and runs them through unified
  exec. Use `cmd`, not separate `argv`, `env` or `stdin` fields. Neither
  shell tool accepts `yield_time_ms`. Waits return native results and
  support explicit rereads within the MCP session. The server persists
  structured execution receipts in `<figure_dir>/receipts/`. Frozen views
  travel in those receipts, not separate files or Markdown links. The
  helper does not expose a figure download route. Async
  results include a receipt ID instead of repeating compiled messages,
  question bodies and previews in model output.
  `codex-code-mode` exposes the MCP session, async tool validation and
  host file operations to other MCP servers without requiring `codex-core`.
- Shell commands run on the host. There is no Linux, macOS, or Windows OS
  sandbox, managed network proxy, or proxy-based credential masking.
  Use external isolation when required. Shell approval rules, Guardian,
  and interactive shell guards remain active. For unmatched commands,
  on-request approval does not depend on a filesystem profile.
  Standalone `command/exec` rejects the former `sandboxPolicy` and
  `permissionProfile` fields; child commands receive no synthetic
  network-isolation marker.
- Per-tool `internal_destination = true` in a matching user-owned MCP
  declaration supplies destination evidence to synchronous and asynchronous
  Guardian reviews. It grants no approval and defaults to false.
- Failed MCP tool approval delivery and invalid client replies interrupt
  approval instead of reporting a user rejection. Explicit declines and
  ordinary server elicitations keep their existing behavior.
- The stock product analytics and OpenTelemetry export pipelines are absent.
  Local tracing and per-launch feature-use accounting remain.
  `featureUse/read` adds optional invocation counts for shell helpers,
  filesystem, editing and UI helpers, directory and title changes,
  exec repairs, wake-up requests and UI components.
  Code Mode hosts can report helper use over gRPC. Retained turns
  also write private, content-free counter snapshots under
  `$CODEX_HOME/feature-use/v1`; this adds no RPC or rollout requirements.
  `gemini-web` turns record non-`gemini*` mode slugs as
  `gemini-web:<slug>`, and turns without provider usage fall back to the
  configured thread model.
- The runtime does not load stock cloud configuration bundles or expose
  Apps connectors; `app/read`, `app/list`, `app/installed`,
  `app/list/updated`, `apps_instructions`, `include_apps_instructions`,
  `apps_mcp_product_sku`, `app_mcp_routing`, the hosted Apps connector
  extension, cloud plugin discovery, `--cloud-skills-snapshot` /
  `FrozenCloudSkillProvider`, and hosted Apps MCP event streams are removed.
  Configured MCP servers remain
  available. External
  agent migration and user verification RPCs report unsupported; the
  cross-environment file-copy extension is absent.
- Native config editing omits stock terminal preference and Windows
  sandbox setters. Config parsing and generic path edits are unchanged.
- Native config writers, including plugin and marketplace edits, lock the
  resolved target across processes using a file such as `config.toml.lock`.
  A stale `expectedVersion` on `config/value/write` or `config/batchWrite`
  returns `configVersionConflict`. Lock errors or a five-second wait timeout
  fail the write. The lock releases on close or exit. The lock file stays in
  place across atomic replacements.
- The Amazon Bedrock Mantle and Runtime providers are absent, including
  model catalogs, sign-in, setup and provider configuration RPC variants.
  AWS SigV4 signing, credential export for AWS, workload identity and
  agent identity are also absent. Other configured providers are unchanged.
- `codex-arg0` dispatches `mcat`, `mchanges`, `mfinspect`, `msymbol`, and
  `mrun`. It exports `CODEX_ARG0_PATH_DIR` so login shells retain the aliases
  on `PATH`.
  Read-only helpers and `mchanges` queries skip unknown flags before `--`.
  `mrun` and `mchanges apply|revert` reject them.
  `mcat` reports a shared file error once per path in a bundle. Each failed
  read keeps its manifest entry. Ranges past EOF keep separate errors.
  Bundle headers give the source rows shown, including for `--tail`.
  Single-file unranged `mcat` reads over 300 lines emit a one-line stderr
  tip recommending `mfinspect`.
  `mrun` hands off terminal foreground ownership so child processes can read
  terminal input without losing whole-group signal handling and cleanup.
- `thread/settings/update` accepts `modelContextWindow` up to the active
  model's `max_context_window`. A positive integer overrides the window;
  `null` restores the configured default. The change persists in
  `ThreadSettingsApplied` for resume and refreshes `thread/tokenUsage/updated`.
- `features.shell_guard` enables native interactive shell guarding after user
  `PreToolUse` hooks run. Guarded VCS writes and `sudo` request approval via
  `shellGuard/requestApproval`. Sudo and GPG credentials use
  `shellGuard/requestSecret` and stay out of rollouts, tracing, and analytics.
  Guarded sudo asks for at most one password per invocation. A rejected
  answer requires running the command again with fresh approval.
  The guard supports explicit executable paths, `env -i`, `command -p`, `PATH`
  overrides, and nested `-c` shells while preserving quoted heredoc bodies.
  Guard aliases are not added to the process-wide `PATH`.
  `thread/settings/update` accepts `remoteWriteGuard` for VCS prompts
  in the live thread only. Start, fork, resume, and settings notifications
  report the switch or null when shell guarding is unavailable. It does
  not change sudo, secrets, or the configured approval policy.
  GitHub CLI help, event listeners, port listings, and checked read-only GraphQL
  queries, including bounded file-backed payloads, do not request approval.
- Native app-server publishes explicit command and file-change decisions with
  `item/approval/updated` and retains them on their transcript item, separate
  from execution results. Older history without a decision remains readable.
- Code Mode's `cd(path)` changes a local thread's working directory for
  subsequent steps and resume after a successful cell, including after
  edits. It requires idle commands and cells. The native `CwdChanged`
  hook receives the previous and current directory before model work.
  Lifecycle hooks and legacy notifications use the committed directory
  even within a turn. If a tool removes the current directory, local
  tool hooks can use a surviving workdir or ancestor without moving
  project hook approvals.
  Directory changes reach sidebar clients via the existing
  experimental `thread/settings/updated` notification, even without a
  transcript subscription. Its nullable `instructionSources` contains
  the loaded paths on workspace changes, or an empty list to clear them.
  Completed switches also emit and retain a `projectSwitch` (`from`, `to`)
  transcript item. Code Mode also appends a once-per-directory,
  once-per-context hint toward `cd(path)` after a successful
  `git worktree add` or consecutive shell cells with the same explicit
  `workdir` without `cd()`, and places `Shared MCP Types` after enabled
  tools.
- Code Mode omits the stock clock tool and its deferral flag. Automatic
  time reminders and deadlines are independent of tool availability.
- Native Code Mode uses `wait_for` for commands and one-shot reminders.
  The managed daemon stores time-only reminders in SQLite for saved
  main threads. A live waiter resumes in its original turn. Steering
  interrupts the wait but preserves the independent reminder. Gemini
  runs the same handler. Standalone MCP uses the same command observer
  and returns time-only reminders in the cell result header.
  The daemon can restore the next thread up to 30 seconds ahead of time.
  Only a due alarm can request an idle-only turn with internal context,
  without adding a user message. The additive v2
  `thread/wakeups/changed` notification reports the next pending deadline
  per thread on connection and changes. Older clients can ignore it.
  Live delivery or task admission consumes the alarm once.
  Scheduling and delivery produce retained function output items
  with the deadline or actual wake time and optional label.
- Code Mode accepts `exec_command(cmd, options?)` and
  `view_image(path, options?)`. Thread titles, mid-turn messages and
  agent inspection or interruption take a string. Context remaining
  takes no arguments. Existing single-object calls still work. Extra
  arguments and duplicate primary fields now fail before dispatch.
  Host function payloads and MCP schemas remain objects.
- Unified exec streams startup output after the command-start event.
  JavaScript `exec_command` waits for exit, supports a hard `timeout_ms`
  and can hand off to the background automatically or by request.
  Shell results carry `status` and background handoffs add
  `handoff_reason`. Completion notices include reviewed output or a tail
  unless a wait accepted the result. A cancelled
  caller does not suppress unattended output. `wait_for` waits for
  all uncollected sessions from this cell or all explicit `session_ids`,
  including retained results from earlier cells. Both native and ACP
  reject `wait_mode`. Ordinary native waits return pending sessions on
  a reviewed nonzero exit, silence, PTY output, user steering or a
  five-minute wake. Hook blocks affect individual results. Ordinary
  shell observations yield after 330 seconds without terminating
  commands. With explicit IDs and a deadline, only completion, steering
  or that deadline ends the wait.
  No command timer outlives its wait.
  PTYs batch output without a native stdin tool. The shell signatures
  track the command and wait payloads and omit unsupported policy options.
  Both shell calls reject `yield_time_ms`.
  Large results return a tail and, when logging succeeds, a line count
  and normalized session log path.
  JavaScript shell results keep warnings out of `output`. Callers can check
  `truncated` before parsing and compare the approximate token counts
  `original_token_count` and `returned_token_count`.
  Managed one-shot execution exposes no handles, command waits or stdin.
- `thread/awayMode` shares live Away state across a session family and keeps
  the family available for client reconnects. Prompts stay pending, shell-guard
  deadlines pause, and async questions hold model continuation while Away. A
  new user message or an accepted prompt answer clears the mode.
- Mekugi provides neither the stock `apply_patch` tool nor its CLI. Shell
  runs compare private Git trees under the launch directory, including
  explicit workdirs and directories outside Git. Each endpoint refreshes
  the private index in process and loads ignore rules once per directory.
  Clean walks can reuse the private Git tree. Comparisons stream changed
  blobs and verify their IDs. Small rule sets stay with the invocation.
  Larger ones use private Git storage. Buffered filesystem edits share
  an index update and change notification but retain individual IDs.
  The retained record format is unchanged. Undo checks the recorded
  directory and checkout identities before writing to the original paths.
  Older records without checkout evidence remain readable but cannot
  authorize writes. Verified Git transitions, such as rebasing or removing
  a linked worktree during branch cleanup, do not create edit receipts
  or enter rewind. Rebase checks also recognize inline editor settings
  and variable revisions. Other changes in the same command remain eligible.
  Comparisons skip sockets, named
  pipes and devices. Replacing a file or symlink with one of these entries
  or vice versa leaves shell evidence incomplete. Interactive user shell is
  not tracked. Old patch, shell-write, user-shell and VCS diagnostic records
  are skipped without reusing their IDs.
- Stock JS cells run a
  [filesystem promises subset](codex-rs/code-mode-protocol/src/agent-fs.d.ts)
  on the turn executor. Ordinary calls use host filesystem permissions,
  not the selected permission profile. `utils.updateJson` edits structured
  JSON through that filesystem. `utils.replaceText` provides checked literal
  replacement. On a miss it can suggest a line with different indentation
  or line endings, a similar line or a difference near a surviving anchor.
  Literal file edits can suggest a bounded `mcat` read; hints never edit.
  `utils.replaceFile` edits UTF-8 files with a transform or the
  same literal checks, skips unchanged writes, and supports Live Diff replay.
  It rejects files that are not valid UTF-8 before writing or previewing.
  External recursive directory removals require automatic review even under full
  access.
  A trailing slash on a directory symlink does not authorize deleting its
  target, including on macOS. During generation, an isolated V8 replay
  sends provisional fs hunks through `item/fileChange/patchUpdated` only
  for targets with a visible partial content edit. Atomic operations and
  one-shot writes remain available to later JS in the replay.
  Replay can read one bounded snapshot of committed values from the same
  session through `load`, but cannot `store` values, run tools, or publish saved
  evidence. Real mutations retain observed bytes, entry types and modes for
  review and rewind, except `rm` outside the workspace roots in temporary or
  cache storage (`/tmp`, `/var/tmp`, `$TMPDIR`, the session temp directory and
  the user cache directory), which is not captured or undone. Cells defer
  publication until completion and undo verified edits on uncaught exceptions, termination or host loss.
  Conflicts and incomplete captures are reported. Shell dispatch commits
  pending edits and ends rollback eligibility. This requires matching
  Code Mode host completion events and remote executor journal support.
  Workspace `.ignore` and `.gitignore` exclusions apply only to shell
  capture, not agent `fs` capture or Live Diff. Verified effects publish a
  completed `fileChange` item tied to the capture, including ignored paths
  (such as nested worktrees), edits outside the workspace, and temporary
  directories. Completed cells with `fs` mutations or no-op `writeFile` calls
  append a compact one-line-per-file edit receipt (status, path, line counts
  and changed line ranges, or `unchanged`) to the cell output without diff
  hunks or change IDs. Shell-driven (`git_shell`) edits to files already
  observed through `fs` calls, including background shells that finish
  after yielding, append a compact receipt with `mchanges` IDs on the next
  cell output, and stale `replaceText` misses on those files include a
  bounded unified diff hint. Completed cells with standalone `fs.readFile` calls
  (excluding paths mutated or written in the same cell) publish one coalesced
  `commandExecution` `Read` item with workspace-relative paths when inside the
  working directory (absolute otherwise) and no file contents. Incomplete
  evidence is not undo data.
- The runtime exports `MEKUGI_CHANGE_HISTORY_DIR`, the root session's store at
  `$CODEX_HOME/change-history/<session-id>`, so receipts and rewind captures
  survive reboots. A root thread's store is removed when it is archived or
  deleted, and app-server startup removes stores with no new record for 30
  days. `mchanges` lists and composes
  captured edits, reports gaps in observed history, and omits continuous
  net-zero edits. Reads keep readable results on stdout, report unavailable
  evidence by change ID on stderr, and exit nonzero. Path-scoped revert and
  apply preserve unrelated edits and fail on drift or invalid evidence without
  inserting conflict markers.
- `mekugi-app-server` enables `tikv-jemallocator` with background arena decay on
  Linux glibc (matching musl), tears down `fuzzyFileSearch` sessions on client
  disconnect, skips over-subscribing unrelated connections on already-attached
  threads, caches usage summaries for unchanged detached rollouts, streams only
  usage-relevant lines on a cache miss during detached
  `thread/read(includeTurns=false)`, and bounds `HostSkillsService::cache_by_cwd`
  to 64 entries.
- `codex-hooks` preserves `hooks.state` trust across hook insertions and
  reordering by matching trusted hashes within the same `(source, event)` when
  positional keys shift, and emits startup warnings when untrusted or modified
  enabled hooks are skipped during runtime discovery.

## Execution and model guidance

- Interactive Mekugi clients receive request-only guidance for optional
  `<follow_up_actions>` trailers on final replies. The guidance does not
  apply to child reports, answer-only forks, samples, or schema-bound
  responses. The headless client identifies itself as `mekugi-headless`
  to keep automation free of interactive suggestions.
- `thread/pendingQuestions/changed` lists loaded threads with unanswered
  async questions, including on reconnect when nonempty. Clients can
  show attention without treating idle threads as running.
- Both question tools share rich options (preview and explicit recommendation)
  and support optional headings and free-text-only questions. Runtime-assigned
  qN IDs continue
  across context resets, forks and resume. Answers are compact indexed objects;
  async replies use `<question_answers>`. Mid-turn resets retain active user
  inputs verbatim and restore the assistant questions behind indexed answers.
  The v2 response now carries an ordered answer vector, not a string-answer map;
  clients must migrate. A blocking answer can carry images for its own question;
  native passes them to the model as image input. Catalog parameter overrides
  cannot replace this schema.
  Async questions decode and serialize only the canonical rich-option shape, and
  retained authored IDs do not reset the runtime question counter. The shared
  question schema instructs using option `preview` for appearance or interaction
  choices to show the same concrete example under each option in the picker, and
  also accepts a mutually exclusive `preview_ui` source string (validated
  and size-capped at admission time; v2 clients receive a tagged text-or-figure
  `preview` object rather than a raw string).
  `request_user_input_async` appends sequencing guidance (batch independent
  questions; apply outstanding answers before asking dependent questions) to
  both bundled and catalog-supplied descriptions.

- Native Code Mode assigns short run IDs and launch positions to commands.
  The model receives status even with no printed body. Identified output
  strings and matching exit/output pairs render as labeled plain text;
  `text.lines` selects returned lines. Script values stay unchanged.
  The paired host carries optional labels over private gRPC. Optional
  history metadata restores run bindings; old sessions need no migration.
  In completed replies, short run links expand to existing event IDs for
  reviewed results. Permanent links and line range syntax are unchanged.
  The content resource accepts `runPreview` to request only reviewed
  command results. Existing explicit detail requests need no changes.

- Other tool and code-mode output uses stock upstream middle
  truncation and spills the omitted portion to
  `$SESSION_TMP/truncated_output/{id}` (created on demand), adding only a short
  `(id: {id})` marker inline. The spill directory enforces a 64 MiB per-session
  oldest-first ring-buffer cap (keeping the newest spill intact) and is pruned
  automatically when a thread is archived or deleted. Code Mode combines
  nested truncation warnings when shortening emitted text. For a JSON object
  whose other fields fit, it shortens the largest string field to keep the
  object parseable. Cell and wait budgets leave JavaScript's nested tool
  results unchanged.

- Failed JavaScript bodies of 1,500 characters or more can receive a
  session-local recovery ID before any side effect. The existing `exec`
  pragma accepts `recover` and a raw, single-script diff. Tool descriptions
  and grammar are unchanged. Older Code Mode hosts omit the positive
  recovery signal, so their failures cannot be retried by ID.

- A fresh Code Mode runtime warns about stored helpers when restoring
  history with prior store calls. Failed `eval(load(key))()` calls identify
  missing keys. Optional reads still return `undefined`.

- `codex-answer-ui` owns view admission for assistant answers, Code Mode
  and async input. Code Mode re-exports the same compiler and figure API.
  The app-server also accepts private JSON-RPC on inherited pipes with
  `--answer-ui-worker`. It retains independent answer projections until
  settlement or EOF. This does not change the public app-server API.
- Assistant `mekugi-ui` fences compile to inert `mekugi-view` data in
  streamed and retained transcript items. Model history keeps the original
  reply. Up to eight blocks can interleave JSX and local declarations.
  Agent message deltas add optional revisioned UTF-8 splices for a live
  UI tail. Unfinished item snapshots carry the latest provisional view.
  Committed text replaces that tail. Older consumers can ignore both
  fields. No generated UI code executes.
  The Code Mode `ui` tag binds computed JSON without invoking accessors
  or custom serializers. It uses the existing v1 figure transport with
  type `ui`; older clients can still read surrounding text. Each source
  and compiled block is limited to 64 KiB. JSX includes mapped child
  templates, composable cards and native data components. Conditional
  children use inert `If` nodes. Clients must select the active branch
  before rendering. Select and Tabs keep scalar options with optional
  display labels. Code Mode resolves substitutions in JSX text and
  quoted attributes as data, not markup. Timelines,
  diagrams, checks and measurements share the v1 display contracts.
  JSX `Metrics` defaults an omitted title to “Metrics” so existing v1
  consumers still receive a titled display.
  Code Mode retains up to 16 figures and 512 KiB per observation with
  budgeted type-only receipts.
  Saved v1 figures and reports do not require recompilation.

- Native [feature policy](codex-rs/features/src/lib.rs) fixes JavaScript code
  mode as the only model tool interface, with native V2 agents, token budgeting,
  step model switching, and reasoning-effort overrides. Stock direct tool mode,
  the v1 collaboration tools, the stock sleep tool, Guardian V3,
  `network_proxy` / credential brokering, Goals, agent message boards, runtime
  metrics, client tool output retention, and Apps are absent.
  `Feature::SendMessageToUserAsync` stays disabled.
  Bundled GPT models use commentary for updates, while non-GPT and fallback
  models advertise `send_message_to_user_async` through catalog capabilities
  for unrestricted root threads without commentary prompt instructions;
  Both async tools appear in `exec` with descriptions only. `ALL_TOOLS`
  supplies their schemas instead of provider functions or tool search.
  `request_user_input_async` is always registered for unrestricted root threads
  regardless of model catalog capabilities (subject to
  `experimental_request_user_input_enabled`). Codex feedback operations are unsupported.
- Explicit synchronous Guardian elastic budgets cap MCP review JSON. Oversized
  arguments use a marked preview; reviews fail before submission if mandatory
  metadata cannot fit. Fixed budgets and the actual tool arguments are unchanged.
- Bundled GPT-6.3 Astra uses the [upstream catalog and instructions](https://github.com/openai/codex/blob/219674a394f68f29af6b2a10225c5bd176c9b74c/codex-rs/models-manager/models.json)
  adapted to Mekugi's tools, commentary, summary-free reset and native agent roles.
  Root Persistent turns honor catalog deadline guidance. Bundled Astra renews its
  24-hour deadline after 12 hours without changing execution or cancellation limits.
  Persistent guidance explains renewal, uses shell `date` for time
  checks and favors interruptible waits over recurring automation.
  Sol remains the bundled default. Provider catalogs still control availability.
- The fork owns default model instructions even when capabilities come from a
  remote catalog; the bundled fallback prompt (`models-manager/prompt.md`) is
  minimal Mekugi-only harness guidance omitting stock task-execution,
  validation, coding-style, and presentation boilerplate already covered by other
  instruction surfaces. Personality comes from user instructions. Native guidance
  describes available Mekugi shell helpers and can guide substantial child
  replies through `child_reply_summary`. Plugin discovery is explicit rather
  than advertised automatically in model context. The managed skills catalog
  uses concise base guidance. Code-mode batching lives in the exec description.
  Prompts favor a `mekugi-ui` diagram over text art for workflows.
  `ui.help()` supplies expression limits, compact visual component
  signatures, and component examples.
  Async messages compile the same fences. Questions accept an
  interactive `body_ui` above their static choices. Nested calls deliver
  views after validation, not from streamed JavaScript.
  Requested exports remain standalone files.
  Astra defaults to a stripped prompt that delegates routine choices,
  reuses existing authorization and distinguishes optional clarification
  from required approval.
  Full prompts require previewed clarification via `request_user_input_async`
  before editing ambiguous user-visible representations, negative constraints
  with multiple structural fixes, rejected layouts, or unrequested UI/TUI
  snapshot diffs, and require final answers to note unguided decisions.
  Commentary guidance reflects Mekugi's persistent (non-collapsed) commentary
  display and avoids repeating commentary verbatim in final answers; GPT-6.2
  multi-agent role prompts match Mekugi's `fork_turns="none"` default.
  Bundled permission, approval, `auto_review`, and `exec_command`
  `sandbox_permissions` wording reflects host-only execution without
  OS-sandbox escalation prose, bundled multi-agent role templates omit Harmony
  channel and `to=/root` wording, and initial non-ultra explicit multi-agent
  mode omits the prior-proactive revocation notice.
- Unified exec returns rejection reasons verbatim instead of wrapping them
  as process-creation failures.
- Exec guidance notes that V8 has no `process` global and recommends
  `String.raw` for embedded scripts with data passed via argv or stdin.
- Exec guidance directs agents to return command output through the shell
  tools instead of redirecting it to scratch logs, and to summarize it
  without copying it into replies unless requested there.
- Code-mode shell results expose `event_call_id` for linking to retained
  command output.
- Code-mode waits can hold the observer while a native wait pauses the cell
  deadline. The paired host and runtime exchange observation liveness separately
  from stream heartbeats. Instant-interrupt steering defers stream preemption
  until an in-progress assistant message completes and suppresses streaming of
  partial items while draining a steered response, preventing mid-truncated
  assistant messages. Provider retry changes surface the first capacity or
  server-directed HTTP 429 wait, can resume a usage-limited turn after reset or
  retry advice, format multi-hour and multi-day waits in hours/days, and fall
  back to default `x-codex-*` window headers when `x-codex-active-limit` has no
  dedicated window prefix.
- Selective upstream Codex Code Mode and prompt-size ports (from
  `rust-v0.173.0..rust-v0.179.0-alpha.1`, MEKUGI-897) default standalone
  `web.run` to compact instructions, deduplicate MCP text fallbacks in code-mode
  output, expose TypeScript signatures on `ALL_TOOLS`, and adopt deferred tool
  discovery with bounded world-state namespace hints. Mekugi retains its custom
  `exec` and `fs` descriptions, `pauses_cell_deadline` host protocol field, and
  3-tuple nested tool metadata, and omits upstream sync `request_user_input`
  snapshots.

## Context and retained sessions

- Initial context emits `<context_window>` after static developer and
  contextual user messages so rotating context window IDs across
  `new_context` resets preserve prompt caching for the static prefix.

- Forks retain inherited context occupancy but start independent provider
  spending totals, including when the source was compacted. Native response
  records retain per-thread usage, output timing and reference OpenAI costs.
  A response completed without usage leaves a coverage gap. Spending
  updates leave context occupancy unchanged.
- Mekugi sends requests directly to the selected provider. A custom route
  requires an endpoint, cannot redirect inference or catalog requests, and has
  no built-in price. Native exchange measurements feed launch-wide diagnostics
  without retaining prompts, tool input, or response text in the private log.
  Model discovery on custom or overridden routes uses the provider catalog,
  including OpenAI-compatible ID lists, without substituting bundled GPT models.
  Catalogs that list only IDs require an explicit model to start a session.
- Workspace routing errors include the HTTP status or a sanitized network
  cause. ChatGPT's HTML block page is reported as blocked access, both there
  and on model requests, instead of a generic error or raw HTML.
- A thread-scoped `account/read` (`threadId`) resolves the loaded thread's
  provider auth requirements and credentials instead of the server's
  non-project default.
- A thread-scoped `account/rateLimits/read` uses the thread's Codex account
  and returns no quota on custom or overridden routes. Live Codex quota
  updates include the source thread ID and are not emitted for those routes.
- Persistent main threads include `tools.title(title)` and its signature
  in the initial Code Mode catalog without a discovery call.
  It renames the current thread via the same store and notification as
  `thread/name/set`. Successful tool calls emit a v2 `titleChange`
  item with a nullable previous title and the new title.
  The built-in MCP server exposes `title` for ACP.
  There is no background title request, `features.auto_title` setting
  or `thread/title/suggest` RPC.
- v2 input adds `file` (inline data URL and name) and `localFile` (path).
  Non-text files can reach session tools without embedding bytes in text.
  Audio-capable models get native audio. Hosted video adds the `video`
  modality, `input_video_reference` and the server-side `video_read` tool.
  ChatGPT-authenticated Codex turns use session file paths for video,
  including when replaying a hosted reference from another provider.
  Clients consuming these input unions must accept the new variants.
- Native request construction expands submitted attachment snapshots and
  attributes standalone tool context without rewriting retained review items.
  Side forks reuse parent cache routing; answer-only forks stop when auto
  reset is required. Native exact-model tier defaults and thread choices use
  provider capability checks. Resuming
  a stopped session keeps explicit choices and uses current defaults otherwise.

- Context resets rebuild from current sources without a generated summary.
  Near the configured hard limit, the agent gets a checkpoint step to save
  durable state and select reload sources before automatic rollover. Reset
  context includes live shell IDs, command text, and working directories.
  If the replacement still reaches the hard limit, the turn stops with an error.
  The runtime has no local summarizer, remote compaction endpoint, background
  compaction, or parent-summary reuse. App-server history distinguishes
  resets from older compaction items with saved summaries. Completed resets
  expose the pre-reset token count and effective window as `contextTokens`
  and `contextWindow`. Missing measurements in older items return null.
  `new_context` can reload selected files, skills, and captured changes.
  Summary-free resets automatically retain bounded verbatim text from recent
  completed user turns in the same thread, including after resume, without
  changing reload selections. Manual resets are cancellable and
  report settlement; reset receipts retain which
  sources were acquired. Accepted user input and agent handoffs can also attach
  sources through the same native acquisition path. Nested skill mentions
  in Markdown code and unknown inline shell variables stay literal.
  Direct skill selections still diagnose missing skills.
- User prompts exceeding 256 bytes (when the turn has environments and is not a
  basic/Guardian source) are spilled natively at admission to
  `$SESSION_TMP/user_messages/` while retaining verbatim user text across
  `ResponseItem`, `RetainedContext`, thread metadata, and context resets. Model
  requests project a `[Verbatim user message saved at @...]` note in `user`
  role, and `ThreadItem` `userMessage` adds nullable `spilledPath` (`null`
  when unspilled or absent in older items).
- Experimental `thread/compact/start.mode` can replace active work or queue
  compaction until idle. After a successful compact the runtime resumes the
  interrupted turn if no queued draft takes precedence. Existing compact and
  reset calls keep their behavior.
- The runtime captures structured environment facts, prepares the shared
  `SESSION_TMP`, and appends it to `PATH` (reported via `on_path="true"` on
  `<session_tmp>`). The native skills extension uses the local `skills-mgr`
  catalog where configured and otherwise retains stock skill discovery.
  Changing directory re-evaluates read-only destination project trust from
  configured non-project `[projects]` entries (including registered Git
  worktrees) without transferring command trust to untrusted destinations;
  untrusted destinations stay inventory-only. Managed updates send only
  differences against a visible developer catalog inside `<skills_instructions>`,
  retaining complete snapshots for reset.
- Model requests reuse repeated tool output and source text without replacing
  the original retained records, preferring a single-base unified diff over
  fragmented multi-segment references when savings stay within a bounded
  clarity budget. Detected `AGENTS.md` instruction updates are delivered as a
  compact unified diff against the previously delivered snapshot when doing so
  saves at least 128 bytes compared to repeating the full instructions (and emit
  a concise unchanged notice on directory-only changes), falling back to full
  replacement for complete rewrites or legacy sessions without a baseline.
  Context usage notices and deduplication savings come from native observations
  instead of host prompt rewriting. Mekugi only promises resume for Mekugi
  sessions.
- On cold resume, explicit model and reasoning-effort overrides replace only
  the named setting. A model change also retains an explicit saved service
  tier if the new model has neither its own saved choice nor a configured tier.
- Migration 63 records completed compactions in Mekugi state. The upstream
  0.171.0 state migrations were moved to 64 and 65 to preserve the recorded
  checksum in existing Mekugi databases.

## Native collaboration and protocol

- `turn/start` accepts `expectedPreviousTurnId` to start a user reply only
  while the thread is idle and that turn is still the latest. Stale
  selections fail instead of steering or starting duplicate work. Omitting
  the field preserves normal start-or-steer behavior.

- Native thread start and cold resume accept a private caller environment and
  named profile. Concurrent families keep separate settings and credentials;
  live reattach verifies the selector without reopening its profile.
  Managed daemon recovery leaves family threads on disk for clients to resume
  with fresh caller settings and credentials.
  `thread/presets/list` and `thread/presets/write` expose shared preset slots
  without exposing the full machine configuration. Before thread start,
  listing accepts a workspace via `cwd` or uses machine defaults. Existing
  `threadId` reads and Main-only writes are unchanged.
- V2 delegation supports recipient-authorized preload, agent and subtree
  inspection, and foreign messages routed through their original resource
  owner. Side questions and progress summaries use a tool-free auxiliary
  session. Native waits support any/all, yield progress, and are separate from
  context resets. Child startup, preloads, resets, and final change delivery
  resolve retained native resources without a client callback.
  Markdown code blocks in user and agent messages stay literal during
  source acquisition and skill selection.
- Active `thread/resume` preserves live item order, including hooks around
  commands, while merging stored history and completed results. This applies
  to full turns and initial pages without changing the wire format.
- Native delivery keeps accepted outbound mail separate from model history and
  preserves authored inbound plaintext mail, separate from acquired model
  context, for live and resumed transcripts. Progress
  and final replies can attach retained change ranges; delivery receipts
  distinguish what was rendered and sampled in the recipient's context.
  Collaboration items expose accepted plaintext and assignment direction,
  wait modes and wake evidence, passive inspection, and delivered result
  outcomes, including after migration from legacy history. Wait start events
  report already-ready results in the existing `readyThreadIds` field.
  V2 parents receive interrupted assignments through existing result mail,
  including work lost across a cold resume. Reporting an interruption does
  not restart the worker or change the wire format. Failed or canceled direct
  and queued resets are retained as outcomes. Successful resets use the
  context compaction item.
- The [JSON-RPC protocol](codex-rs/app-server-protocol/src/protocol/common.rs)
  adds thread inspection and subtree listing, agent end,
  context-reset cancellation and events, mid-turn `beforeItemId` revert targets
  on `thread/revert`, and feature-use reads. Native observation supplies
  assignment, usage, and progress facts.
  `thread/prediction/request` samples the selected finished turn without
  modifying history and returns the suggestion in the response instead of
  a separate notification. Native account eligibility gates automatic
  suggestions.
  `thread/revert` accepts verified IDs from `thread/revert/preview` to undo
  captured edits without a shell turn.
  If the history cutover fails, the server restores the workspace from its undo
  record. Captures distinguish earlier kept edits even within the same second.
  Native one-off forks inherit the source model and reasoning effort by default.
  Their model brief includes the immediate source thread ID.
  One-off and BTW forks treat Main's inherited conversation as reference only.
  One-off can work within its permissions; BTW is scoped to answering questions.
  `ThreadTokenUsage` carries per-thread reference cost (`estimatedCostUsd`,
  `costPartial`), measured output throughput (`outputTokensPerSecond`),
  cumulative work duration (`workDurationMs`), and response roundtrip count
  (`roundtrips`). The runtime restores totals, coverage, turn counts, and
  measurement times from retained history.
  A fork retains its inherited context size without claiming its source
  thread's cumulative usage.
  Context source outputs and delivered agent mail expose source receipts
  separately from model-visible content, including on saved thread reads.
  Receipts for attachments and preload identify UTF-8 byte ranges or image
  parts in the same output. Delivered mail and reload results include text
  previews up to 8 KiB per source and 64 KiB per item. Older records can
  omit content. No filesystem access is granted by a receipt.
  Received cross-tree messages appear live and on resume, attributed to the
  sending thread even when both agents are named `/root`.
  Per-thread skills used are available on saved reads and via
  `thread/skills/updated` while attached, including successful typed skill
  sources and individual managed reads in local agent shell batches.
  A subtree read during child startup returns its readable members without
  waiting for the child or reporting the parent missing.
  If the spawn descendant query fails, server diagnostics include the
  state database path and SQLite extended error code when available.
  The RPC error is unchanged.
  Live thread metadata includes a short roster action. It carries the latest
  reasoning summary title (at most 160 bytes) when the turn has one, updated
  once per complete title and held until the next title, a steering user
  message, or the turn ends.
  Generic action labels appear only without a title. Agent waits and
  messages, named waits, context resets, retry notices and a silent model
  replace it. Waits show the redacted next action or, by default, the
  command being awaited. Other tool inputs, outputs and reply text are
  never included.
  Agent-to-agent actions can include bare recipient names. Clients
  subscribed to any family member receive `thread/activity/updated` without
  opening child transcripts. Hooks do not replace the current action.
  When an item finishes, the roster shows the remaining activity, the held
  title or nothing. With no open operation, `Waiting for model response`
  replaces them after three quiet seconds between response items with a
  dispatched tool, or 30 quiet seconds before the first item or between
  items otherwise, until the stream advances or ends. Provider deadlines
  are unchanged.
  Active thread status also exposes `waitingOnCommand` during command
  waits and `waitingOnRetry` during provider backoff and usage pauses.
  List and status clients with closed flag enums must accept both values.
  Waits on background commands, and foreground commands running longer than
  five seconds, show `Waiting for` and the command until it ends or a newer
  title arrives. The command is redacted, limited to its first line and
  counted within the 160 bytes; further commands show as `and 2 more`.
  Reported retry and usage-reset waits retain their current retry message in
  live thread activity and replay the active retryable error notification on
  warm `thread/resume`, refreshing any countdown when present. Code
  Mode reports reads and edits from `fs.*`, `utils.replaceFile` and
  `utils.updateJson`. While input streams, the roster names recognized
  tool actions and uses `Preparing a tool call` for unknown calls.
  These signals use the existing notification and stay out of history.
  Memory-only V2 children publish activity without a transcript subscriber
  and remain available for follow-up across the idle-unload deadline.
  V2 delivery during startup uses the worker's existing residency reservation.
  Cancelled spawns retain that slot until cleanup finishes.
- `thread/files/search` returns fuzzy matches in the selected thread's
  live or saved workspace without resuming it or following directory
  symlinks. VCS metadata is
  excluded even when ignored files are requested. The explicit-root fuzzy
  search interface is unchanged.
- `thread/changes/read` returns native diffs, provenance, display labels, and
  signed line totals, with optional caller filtering. `includeTurns` adds
  first-page summaries by originating user turn. `changeIds` restricts
  composition or capture reads to recorded edits in the selected scope.
  Catalog summaries omit paths and line counts because files are paged.
  Selected file reviews keep net-zero paths (`=`) and mark gaps between
  edits (`?`) instead of attributing intervening work to the selection.
  Omitting both keeps the cumulative review. Per-capture pages can
  continue inside a patch and report totals for the page. An origin's full
  filtered path list is returned when it fits; oversized captures return
  paths per page.
  `callerCountsOnly` returns composed per-author counts without patches,
  paths, or capture rows. The response also reports the workspace net total
  across callers, or unknown counts for an incomplete chain. Refreshes reuse
  verified line counts for unchanged blob pairs without retaining their text.
  Both projections share blob metadata observations within each request.
  Per-capture catalog pages expose before/after content identities, scope,
  coverage, and page-local provenance without opening blobs or computing line
  counts. Composed and per-capture reads can filter absolute paths, including move
  sources, to load a selected patch independently of other captured files.
  `receiptItemIds` returns per-capture file metadata and counts without patch
  text for the requested items in the selected thread. Complete file
  receipts can also carry Git-comparable endpoints in the optional
  `catalogState` field. Older clients may ignore them. External and
  ephemeral files are available with the corresponding scope flags.
  Workspace files matching Git attributes `linguist-generated` or
  `mekugi-ignore` carry `generated: true` and sort last in composed reviews
  (non-Git workspaces skip attribute evaluation). Older clients ignore the
  optional field.
  Composed and caller-filtered pages keep their totals and continue at the
  next file when a reply would exceed the connector limit; the first composed
  page also returns `filePaths` for all files in that snapshot. An oversized
  individual patch returns metadata with a display-limit note.
  Oversized unpaged replies return an RPC error instead of closing the client.
  `thread/changes/updated` notifies clients subscribed to any family member when
  durable change history is written for a thread, instead of on read-only commands
  or turns.
- `thread/queue/shellCommand` places a standalone user-shell turn in queue
  order without submitting a model prompt.
  Existing queued prompts retain their stored format.
- `thread/queue/take` returns waiting drafts in order for editing. Queued shell
  commands cannot steer the model.
- Idle queue dispatch coalesces leading consecutive queued user messages into
  one turn separated by `\n`, stopping at queued shell commands, queued
  compactions, or `MAX_USER_INPUT_TEXT_CHARS`.
- `permissionProfile/list` can use a loaded thread's workspace. Remote
  callers cannot choose a different catalog directory. Each profile has
  a display `label` distinct from its selection `id`.
- `profile/list` lists `$CODEX_HOME/*.config.toml` profiles (with a base
  `config.toml` / `openai` fallback when unmatched) and is admitted on
  remote-human connections; `model/list` and `thread/start` accept an
  optional `profile` field to scope model discovery and new thread
  configuration to that profile, and cold `thread/resume` without an explicit
  `family` resolves a matching `$CODEX_HOME/<profile>.config.toml` when the
  thread's persisted provider is not in base `config.toml`.
- Background-terminal listings include the command's turn ID. Callers can
  resolve retained output in that turn and pass the turn and item IDs to stop
  so a stale action cannot terminate a replacement using the same process ID.
  Older process-ID-only stop requests still work. A live stop records a
  developer notice without starting a turn and warns the model if the executor
  cannot confirm termination. Unsampled notices survive a context reset. Stale
  invocation IDs stay silent. The RPC response shape is unchanged.
  A unified-exec rejection before launch publishes its native result in the
  command item, separately from closure of the approval prompt.
  A thread-ID notification reports registration or exit, including for family
  observers not subscribed to the delegate. Loaded thread observations expose
  the count in `extra.backgroundTerminalCount`.
- A named turn interrupt can stop only that turn, even if it finishes and its
  replacement starts before the interrupt reaches the runtime. JSON-RPC error
  data identifies a stale interrupt target or an unloaded process-list thread.
- Command display metadata identifies the authored shell script, step subjects
  such as skill names and read targets, structured per-step read/search details
  (`stepDetails`, derived from a display-only shell parser that supports globs,
  named variables in `mcat` paths and harmless stderr redirects without
  affecting approval or execution), and resolved effective working directory
  for live and saved commands. List and search targets preserve their
  directory components without changing the wire format.
  Batch status and output still belong to the whole invocation, not to
  individual segments.
- `item/fileChange/patchUpdated` carries optional `complete: true` on a
  final nonempty preview when the matching `exec` finishes generating.
  An empty update withdraws the preview. Both use the outer call ID.
  Completed file edits use their own saved change identities.
- `thread/inputHistory/read` and `thread/inputHistory/append` access native
  input history without submitting a turn and honor its configured persistence.
- The private Unix socket adds `/api/dictation` for streaming ChatGPT
  transcription on signed-in OpenAI profiles. This separate WebSocket
  uses `mekugi.dictation.v1` and does not change JSON-RPC or start turns.
  A target wrapped in `prewarm` connects without starting transcription
  until `{"start":true}`. Plain targets still start immediately.
- The private Unix control socket serves a restricted remote-human WebSocket
  endpoint (`/api/control`, negotiating `mekugi.control.v9`), authenticated HTTP
  endpoints for version, content, files, and images, and a local-only
  `GET /daemon/status` endpoint reporting daemon PID, build revision,
  managed-daemon/drain state, live counts and startup executable identities for
  `mekugi-app-server` and `codex-code-mode-host`. Local clients can request
  `POST /daemon/drain-if-idle/{pid}` to drain an idle managed daemon without
  interrupting connected clients or active turns. Managed daemons recover
  loaded threads only for their own socket; the default socket retains the
  existing recovery file.
  `POST /api/resources/file` accepts a bounded batch of candidate paths and
  returns readable regular files without reading their contents. File reads
  and path checks resolve relative paths against the selected thread's
  workspace, expand leading `~/`, and open readable regular files on the host
  with non-blocking opens (bounded to 8 MiB UTF-8 text on read).
  `POST /api/resources/attachment-image` and `LocalFile` turn inputs remain
  confined to the selected thread's workspace or its `SESSION_TMP`; without
  a thread ID, attachment reads still require an admitted workspace.
  Completed messages can retain decoded raster images and signature-checked
  MP4 and WebM containers by thread. Ephemeral threads keep media in memory.
  Markdown previews use `markdown` and `itemId` on the attachment endpoint,
  which can also return video bytes. Only message arrival can fetch public
  HTTP(S) media.
  Code Mode publishes image digests as `functions.image` function outputs.
  Clients can request the bytes by item ID and digest via
  `POST /api/resources/image` or ignore these transcript items.
  Remote-human connections enforce authority at `mekugi-app-server`, blocking
  native startup / host process RPCs and `is_secret` tool questions. Attached
  recipients can answer live and replayed shell guard authentication requests
  using the existing private reply. Disconnects leave active turns running.
  Both interactive clients can
  list a loaded thread's hooks and trust the exact reviewed hash. Hook trust
  refreshes loaded runtimes without giving remote humans generic config writes.

- Remote-human connections can use session approval for eligible commands
  and file changes. Guarded VCS approvals remember exact arguments,
  executable, and working directory for the same thread and attachment.
  Remote policy amendments, session grants for network access or additional
  permissions, and secret tool answers remain unavailable.
- `HookRunSummary` includes an optional `command` string for command hooks and
  syncs `entries` with post-spill model-visible output. Rollouts persist
  `EventMsg::HookCompleted`, which materializes as `ThreadItemPayload::HookRun`,
  while blocking `Stop` hooks record their continuation message into model
  history without emitting a duplicate live `TurnItem::HookPrompt`.
- Adds ephemeral `ResponseEvent::RequestSent`, `EventMsg::TurnDeliveryUpdated`
  (excluded from rollout persistence), and the additive v2 notification
  `turn/delivery/updated` (`threadId`, `turnId`, `status`: `"delivered" | "read"`).
  Per sampling request, `"delivered"` fires after the request flushes on
  Responses WebSocket (skipped for warmups) or opens on HTTP SSE, and `"read"`
  fires on `response.created`, both before response buffering or interception.
  Existing clients ignoring unknown notifications remain compatible.
- `thread/list` accepts additive optional `compact` and `updatedAfter`
  parameters. `thread/list` refreshes each thread's `gitInfo.branch` from
  the live repository `HEAD` when `cwd` exists on disk (including linked
  worktrees). When `compact` is true, responses keep only `gitInfo.branch`
  and omit `gitInfo.sha`, `gitInfo.originUrl`, `path`, and
  `preview` for named threads (capping unnamed `preview` to 240 characters)
  and exclude internal threads (`guardian_review`, `mekugi_btw`,
  `mekugi_side`, `mekugi_side_question`, and guardian sub-agents) server-side.
  Both SQLite and rollout listings preserve the saved `threadSource`.
  `updatedAfter` filters threads to an inclusive Unix-second lower bound on
  `updatedAt` and terminates `updated_at` descending pagination once older
  threads are reached.

## Upstream imports

| Release | Fork commit |
| --- | --- |
| `rust-v0.180.0` | `7157496998` (retained changes) |
| `rust-v0.178.0` | `e1b4096e76` (retained changes) |
| `rust-v0.173.0` | `69d3534579` |
| `rust-v0.172.0` | `08d4ba3328` |
| `rust-v0.171.0` | `221fbc5eed` |
| `rust-v0.170.0` | `a9129794eb` |
| `rust-v0.169.1` | `518e161a8d` |
| `rust-v0.169.0` | Initial upstream baseline |

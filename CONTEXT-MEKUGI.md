# Owner map

Use feature specs in `mekugi-tui/modules/*/SPEC.md`, `docs/index.md` for specs and
contracts, and `graphify` or source search for file-level lookup. Native Rust runtime owners live in
[CONTEXT-NATIVE.md](CONTEXT-NATIVE.md#native-runtime) (built/tested via
`runtime/build.py`; see
`docs/contributing/development.md#native-app-server`).

## Component owners

- **Native (`codex-rs`)**: family admission (app-server), root/child execution,
  coordination (`core/src/{agent,thread_manager}`), direct provider requests and
  usage (model client, `core/src/session/usage_metrics.rs`, and
  `app-server/src/request_processors/token_usage_replay.rs`),
  Gemini Web adaptation (`core/src/gemini/`), account and remote cursor
  (`state/src/runtime/external_backends.rs`), private Gemini bridge
  (`app-server/src/turn_bridge.rs` and `turn_bridge/tools.rs`),
  turn ticket and retry admission (`code-mode/src/devbox.rs`),
  local feature history (`core/src/session/feature_history.rs`,
  `app-server/src/feature_use.rs`, offline `launch/metrics.go`),
  retained edits and private Git tree comparison (`change-history`),
  account CLI (`app-server/src/auth_cli.rs`, invoked by `launch/auth.go`),
  ChatGPT transcription (`app-server/src/dictation.rs`),
  file and image resources (`app-server/src/http_resources.rs`), upload
  admission (`app-server/src/request_processors/file_inputs.rs`), session
  copies and native media (`core/src/session/file_upload.rs`,
  `core/src/client/video.rs`), Markdown
  media capture (`app-server/src/transcript_images.rs`), retained session
  media (`utils/image/src/retained.rs`),
  the stock JS `fs` global, isolated V8 replay and pre-effect failure
  detection and shell output identity (`code-mode-runtime`, including
  `runtime/shell_result.rs`), session-local `exec` repairs
  (`code-mode/src/recovery.rs`),
  generation-scoped previews, turn-bound dispatch and run attribution
  (`core/src/tools/code_mode`, including `command_runs.rs`),
  budgeted text labels (`utils/output-truncation/src/text_labels.rs`),
  shared MCP sessions, async validation and host file operations
  (`code-mode/src/{mcp_session,async_user,fs_ops}.rs`),
  ACP Code Mode tools and receipts (`app-server/src/code_mode_mcp`),
  native shell catalog (`core/src/tools/code_mode_mcp_contract.rs`) and
  standalone MCP launch context (`core/src/unified_exec/mcp.rs`),
  agy profile generation (`app-server/src/agy_agent_tests.rs`,
  `internal/acpbridge/agy_agent.md.tmpl`, `just write-agy-agent`),
  executor filesystem observations and effects (`exec-server`),
  thread cwd (`core/src/session/project_switch.rs`, `tools/src/code_mode_mcp_contract.rs`),
  cwd hooks (`core/src/hook_runtime.rs`, `hooks/src/registry.rs`,
  `hooks/src/events/session_start.rs`),
  thread titles (`core/src/tools/handlers/title.rs`,
  `app-server/src/request_processors/thread_processor.rs`),
  [native waits](docs/adr/0007-native-waits.md)
  (`core/src/tools/handlers/unified_exec/wait_for.rs`),
  one-shot wake-ups (`core/src/tools/handlers/schedule_wakeup.rs`,
  `state/src/runtime/wakeups.rs`, `app-server/src/request_processors/wakeups.rs`),
  shell comparison, session waits, PTY batches and full command logs
  (`core/src/unified_exec`), JS shell handlers and schema policy
  (`core/src/tools/handlers/{shell_spec,unified_exec}.rs`), result types
  (`core/src/tools/context.rs`, `core/src/unified_exec/command_wait.rs`),
  shared schema generation (`tools/src/code_mode_mcp_contract.rs`),
  model templates (`models-manager`), helper, child-reply and follow-up
  guidance (`core/src/mekugi_guidance`),
  native helper tools (`mcat`, `mchanges`, `mfinspect`, `msymbol`, `mrun`), native shell guard
  (`codex-shell-guard`, `features.shell_guard`, `codex-arg0` guard shims, v2 `shellGuard/*`),
  family Away state (`core/src/away_mode.rs`), live family roster actions
  (`app-server/src/thread_activity.rs`), source receipt framing
  (`protocol/src/source_frame.rs`),
  usage milestones and checkpoint admission (`session/{token_budget,context_window}.rs`),
  active input carryover (`session/context_window_inputs.rs`), shell facts
  (`unified_exec/command_sessions.rs`), source acquisition & reload
  (`context_sources*.rs`, `compact_token_budget.rs`, `ext/skills`), OS/Git environment facts
  (`environment_facts.rs`), `SESSION_TMP` (`exec_env.rs`), and detached model-input projection
  (`context_manager/{output_deduplication,request_input}.rs`).
- **Go (`internal/`, `mekugi-tui/`)**: non-TUI services and shared transport/persistence live
  under root `internal/` (`acpbridge`, `connector`, `controlapi`, `headless`, `persistence`);
  `mekugi-tui/` owns the terminal UI renderer (keys, local editing, geometry, painting),
  direct native `mekugi-app-server` client, and CLI dispatch (`launch`, `web`).
- **Browser (`mekugi-webui/`)**: Svelte renderer, native protocol types imported from
  `codex-rs/app-server-protocol/schema/typescript`, and
  assets-only Go host. In `app/src/lib/`, `hub.svelte.ts` owns machine connections and lists,
  `NewThread.svelte` selects profiles from the native `profile/list` catalog,
  `view.svelte.ts` owns target navigation and `Workbench.svelte` renders the selected machine.
  Under `app/src/lib/`, `Markdown.svelte` renders run citations,
  `inline-details.ts` shares the command and excerpt limits, and
  `detail-link.ts` resolves line ranges for quotes and Details.
  `mekugi-webui/AGENTS.md` owns WebUI invariants, gotchas, and render verification.

## Application owners (`mekugi-tui/apps/mekugi/internal/`)

| Owner | Responsibility |
| --- | --- |
| `contracts` | Shared presentation, observation, activity-detail, and inference boundary types |
| `launch` | CLI dispatch, profile selection, socket-scoped daemon lifecycle and native attachment, connector, web, and headless |
| `sessioncontrol` | Minimal headless request correlation and shared interrupt/thread types |
| `sessionpresentation` | Detached presentation view and intent types |
| `sessionapi` | Local TUI publication and native client adapter types |

Final-reply actions: `launch/direct_native_followups.go` projects offers
for `terminalsession/follow_ups.go`. The browser adapters share
`mekugi-webui/app/src/lib/follow-ups.ts`.

Non-TUI Go owners under root `internal/`:

| Owner | Responsibility |
| --- | --- |
| `internal/acpbridge` | Stdio ACP, `/api/acp`, file previews, local media and AGY dictation |
| `internal/connector` | Remote admission, native relay, Gemini sync and speech |
| `internal/gemini` | Bun: cookies, WebChannel, media and speech |
| `internal/controlapi` | Wire protocol constants, RPC envelopes, and peer-checked Unix control transport |
| `internal/headless` | Noninteractive automation client and JSONL host evidence |
| `internal/persistence` | Private directory and atomic file persistence helpers |
| `terminalsession` | Terminal attachment, input precedence, geometry, frozen selection, detached views, and frame delivery |

## Figure owners

- `codex-rs/answer-ui/src/figure.rs` dispatches admission.
  `figure/` owns v1 shapes, shared normalization, discovery and families.
  The UI compiler in `codex-rs/answer-ui/src/ui.rs` serves
  assistant fences (`answer-ui/src/answer.rs`), the Code Mode `ui` tag
  and async messages and questions. `ui/stream.rs` admits usable prefixes.
  `ui/template.rs` compiles mapped and conditional children.
  `ui/components.rs` validates controls. `ui/visual.rs` groups data
  components for the same v1 validators and local expression engine.
  `code-mode/src/async_user.rs` validates async calls; dispatch lives in
  `core/src/tools/handlers/` (`request_user_input_async.rs` and
  `send_message_to_user_async.rs`).
  `app-server/src/live_items.rs` retains active views for reattachment.
  ACP compiles through `app-server/src/answer_ui_worker.rs`.
  `internal/acpbridge/answers.go` owns batching and transcript settlement.
  `app-server/src/code_mode_mcp/receipts.rs` stores display data for
  built-in ACP calls. `internal/acpbridge/receipts.go` attaches it.
  `internal/acpbridge/wakeups.go` consumes the MCP reminder header.
  `acp-projection.ts` applies versioned patches and snapshot recovery.
  [Gemini Web](docs/guide/remote.md#gemini-web) uses native projection.
- Terminal parsing and width-adaptive rendering live in `libraries/figureview/`
  (shared by `modules/activity/terminalview` and `modules/conversation/terminalview`).
- In `mekugi-webui/app/src/lib/`, `figure.ts` and `FigureView.svelte` route
  frozen data to `figures/<family>/`. Family changes own their entrypoints.
  Interactive views live in `figures/ui/`. Saved reports inherit v1.
- [Interactive answers](docs/guide/sessions.md#interactive-answers) covers
  composition, discovery and replay.

## Key non-obvious boundaries

Go owner paths below are relative to `mekugi-tui/`; shared contracts are at root.

- `backends/codex/{appserver,binding}`
  owns Codex app-server RPC transport and protocol decoding.
- `apps/mekugi/internal/launch/direct_native_preferences.go` persists terminal
  pane layout per workspace and thread; native Codex owns inference settings.
- `apps/mekugi/cmd/workspace` owns snapshot discovery and import checks,
  plus `just docs-check` and `just integrate`
  (`docs/contributing/development.md#integrate-reviewed-work`).
- Shared cross-boundary contracts live in `docs/contracts/`: `coordination.md`, `composition.md`,
  `change-evidence.md`, `record-publication.md`, `responses-transport.md`, `provider-routing.md`.
- Controlled model comparisons live in https://github.com/yusing/codex-setup-ab (use only for comparison tasks).
- General-purpose Terminal-Bench evaluation: [Harbor adapter](benchmarks/harbor/README.md).

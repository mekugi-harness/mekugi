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
  local feature history (`core/src/session/feature_history.rs`,
  `app-server/src/feature_use.rs`, offline `launch/metrics.go`),
  retained edits and private Git tree comparison (`change-history`),
  ChatGPT transcription (`app-server/src/dictation.rs`),
  file and image resources (`app-server/src/http_resources.rs`), upload
  admission (`app-server/src/request_processors/file_inputs.rs`), session
  copies and native media (`core/src/session/file_upload.rs`,
  `core/src/client/video.rs`), Markdown
  media capture (`app-server/src/transcript_images.rs`), retained session
  media (`utils/image/src/retained.rs`),
  the stock JS `fs` global and isolated V8 replay (`code-mode-runtime`),
  generation-scoped previews and turn-bound dispatch (`core/src/tools/code_mode`),
  shared MCP sessions, async validation and host file operations
  (`code-mode/src/{mcp_session,async_user,fs_ops}.rs`),
  ACP Code Mode tools (`app-server/src/code_mode_mcp`), shared native
  receipts (`code-mode/src/{receipts,receipt_delivery}.rs`), Gemini Web
  turns (`app-server/src/{external_backend,external_backend_lifecycle}.rs`),
  remote cursors (`state/src/runtime/external_backends.rs`),
  executor filesystem observations and effects (`exec-server`),
  project switching (`core/src/session/project_switch.rs` and
  `core/src/tools/handlers/switch_project.rs`),
  one-shot wake-ups (`core/src/tools/handlers/schedule_wakeup.rs`,
  `state/src/runtime/wakeups.rs`, `app-server/src/request_processors/wakeups.rs`),
  shell comparison, session waits, PTY batches and full command logs
  (`core/src/unified_exec`), JS shell schemas and handlers
  (`core/src/tools/handlers/{shell_spec,unified_exec}.rs`),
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
| `internal/acpbridge` | Stdio ACP sessions, `/api/acp`, Markdown media, Gemini videos, AGY and Gemini dictation, [native Gemini transport](docs/adr/0005-native-gemini-web-backend.md) |
| `internal/connector` | Remote bearer-token/origin admission and WebSocket/HTTP forwarding to the local native `mekugi-app-server` socket |
| `internal/controlapi` | Wire protocol constants, RPC envelopes, and peer-checked Unix control transport |
| `internal/headless` | Noninteractive automation client and JSONL host evidence |
| `internal/persistence` | Private directory and atomic file persistence helpers |
| `terminalsession` | Terminal attachment, input precedence, geometry, frozen selection, detached views, and frame delivery |

## Figure owners

- `codex-rs/code-mode-protocol/src/figure.rs` dispatches admission.
  `figure/` owns v1 shapes, shared normalization, discovery and families.
  The Code Mode runtime installs `figure.help` beside the output callback.
- Terminal parsing and width-adaptive rendering live in `libraries/figureview/`
  (shared by `modules/activity/terminalview` and `modules/conversation/terminalview`).
- In `mekugi-webui/app/src/lib/`, `figure.ts` and `FigureView.svelte` route
  frozen data to `figures/<family>/`. Family changes own their entrypoints.
  Reports reuse the leaf views with the inherited v2 schema.
- [Figures and reports](docs/guide/sessions.md#figures-and-reports) covers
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

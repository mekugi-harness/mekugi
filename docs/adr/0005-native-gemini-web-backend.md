# ADR-0005: Native Gemini Web Backend in `mekugi-app-server`

- Status: Accepted (Experimental implementation on `feat/native-gemini-backend`)
- Date: 2026-12-28
- Related: [ADR-0003](0003-webui-acp-connector-bridge.md), [ADR-0004](0004-agy-acp-mekugi-codemode.md)

## Context

Under ADR-0003 and ADR-0004, Gemini Web sessions ran through a separate connector-hosted ACP bridge (`internal/acpbridge/`, `internal/acpbridge/gemini/acp-adapter.ts`) and a parallel WebUI projection layer (`acp-projection.ts`, `/api/acp`). Although ADR-0004 unified Devbox tool receipts with `codex-code-mode::receipts`, Gemini Web threads still suffered from a split-brain architecture:

1. **Second storage layer**: Gemini thread metadata, drafts, unread state, pinning, and archive state lived outside `codex-state` SQLite (in `DraftSessionMapStore`, remote Gemini Web lists, and connector-local state).
2. **Parallel event projection**: WebUI maintained a second state machine for `acp:gemini:*` sessions instead of consuming standard `mekugi-app-server` `ServerNotification`s and paginated rollout history.
3. **Missing native thread features**: Working/idle status, read/unread cursors, pinned/unpinned, sections, archived/unarchived, live diffs, and `ChangeHistoryStore` had to be reimplemented or approximated per adapter.

Because Gemini Web sessions in Mekugi are owned exclusively by Mekugi (not edited out-of-band in the Gemini Web UI), `mekugi-app-server` can serve as the single source of truth for thread state and rollout history.

## Decision

We introduce a native **external thread backend** architecture inside `mekugi-app-server`, starting with the `gemini-web` backend (`model_provider = "gemini-web"`):

### 1. Single Source of Truth (`codex-state` + Standard Codex Rollout)

- Every `gemini-web` thread is a first-class row in `codex-state`'s `threads` table (UUIDv7 `thread_id`, `model_provider = "gemini-web"`) with a standard `rollout-*.jsonl` file written via `codex-rollout`.
- Thread lifecycle metadata (working/idle, `thread_read_state`, `is_pinned`, `section`, `archived_at`, `project_id`, `title`, `recency_at`, `thread_wakeups`, `ChangeHistoryStore`) works identically to native Codex threads without any second store.
- External backend binding metadata is stored in a dedicated `codex-state` table (`thread_external_backends`, migration `0068_thread_external_backends.sql`) keyed by `thread_id REFERENCES threads(id) ON DELETE CASCADE`:
  - `backend_kind` (e.g. `"gemini-web"`)
  - `remote_session_id` (Gemini Web `cid`, nullable until first remote turn binds)
  - `remote_response_id` / `remote_choice_id` (continuation cursor for `streamProcessSession`)
  - `account_id` (Gemini account identifier)
  - `backend_metadata_json` (extensible JSON payload, e.g. last preload source / instructions digest)
  - `updated_at`
- No out-of-band Gemini Web UI reconciliation or GraphQL list/pin/unread polling is performed; `mekugi-app-server` is authoritative.

### 2. Thin External Turn-Runner Subprocess (Reusing `gemini-web.ts`)

- Rather than reimplementing Gemini Web's cookie rotation, JSPB/protobuf encoding, and `streamProcessSession` transport in Rust, `mekugi-app-server` manages an external turn-runner subprocess (a thin Bun/TS NDJSON stdio worker wrapping `internal/acpbridge/gemini/gemini-web.ts` + `gemini-cookies.ts` + Devbox receipt emission).
- Protocol over stdio NDJSON:
  - Requests (`app-server` -> runner): `turn/start`, `turn/interrupt`, `session/delete`, `session/reset`, `models/list`, `shutdown`.
  - Events (runner -> `app-server`): `session/bound` (`remote_session_id`, `remote_response_id`, `remote_choice_id`, `account_id`), `item/delta` (agent text / reasoning), `item/completed` (native Codex `ThreadItem` JSON, including Devbox `codex-code-mode::receipts` items), `turn/completed`, `turn/failed`.
- `mekugi-app-server` owns:
  - Persisting user messages, assistant messages, reasoning, and native tool `ThreadItem`s to the thread's `rollout-*.jsonl`.
  - Broadcasting standard `ServerNotification`s (`thread/started`, `thread/status/changed`, `turn/started`, `item/started`, `item/agentMessage/delta`, `item/completed`, `turn/completed`, `thread/changes/updated`).
  - Updating `codex-state` (`updated_at`, `recency_at`, `thread_external_backends`).

### 3. Context Reset Semantics (`thread/compact/start`)

Because Gemini Web does not support in-place server-side history compaction, `thread/compact/start` on a `gemini-web` thread executes a **session rollover**:

1. Record the current `remote_session_id` (if bound) and collect the thread's preloaded instructions plus the previous agent's preload source (from `reload: Option<ReloadSelection>` and/or prior preload metadata).
2. Clear the active remote binding in `thread_external_backends` (or bind a fresh remote session on the next turn) and store the pending rollover preload payload so the new Gemini Web session starts with the preloaded instructions and previous preload source.
3. Delete the old remote Gemini session on Google's side via `GeminiWebClient.deleteConversation(oldCid)` (best-effort with logged warning on remote 404/network failure so local reset never wedges).
4. Append a standard `ContextCompacted` / context-reset rollout marker so local `rollout-*.jsonl` and UI timeline reflect the reset continuously under the same local `thread_id`.

### 4. Explicit Capability Gating (Unsupported Operations)

Gemini Web holds opaque server-side conversation state that cannot be truncated or branched. Therefore, `gemini-web` threads **explicitly do not support**:

- **Rollback / Revert** (`thread/revert`, `thread/revert/preview`)
- **Fork** (`thread/fork`)
- **Side threads / Attached threads** (`thread/fork` with `attach_to_source: true`)

Enforcement happens at two layers:
1. **Protocol**: `codex-app-server-protocol` exposes `ThreadCapabilities` (optional field on `Thread` / `ExternalBackendCapabilities`) indicating `rollback: false`, `fork: false`, `side_threads: false`, `context_reset: true` so WebUI and TUI can hide or disable unsupported actions cleanly.
2. **Server**: `ThreadRequestProcessor` rejects `thread/revert`, `thread/revert/preview`, and `thread/fork` (including `attach_to_source: true`) on `gemini-web` threads with a clear `invalid_request` error before mutating state.

### 5. First-Turn & Rollover Context Injection

- On the **first remote turn** of a `gemini-web` thread (when `remote_session_id` is still `NULL`) and on every `thread/compact/start` session rollover, `mekugi-app-server` builds a `RolloverPreloadPayload` containing:
  1. Config `base_instructions` (when set).
  2. Standing instruction files discovered in canonical Codex order (`~/.agents/memories/CORE.md`, `~/.agents/memories/INDEX.md`, `~/.codex/AGENTS.md`, `<cwd>/AGENTS.md`), canonicalized and deduplicated.
  3. The rendered Codex skill catalog for the thread's `cwd`, loaded via `codex-skills-extension` (`thread_manager.skills_service()` + `plugins_manager()`) rather than duplicating skill discovery in TypeScript.
- On **follow-up turns** within an already-bound remote Gemini session (`remote_session_id IS NOT NULL`), `ExternalBackendManager::run_turn` omits `preload` so standing instructions and the skill catalog are never duplicated across turns.
- `native-runner.ts` prepends `<preloaded_instructions>` / `<preloaded_context>` from `preload` cleanly when starting a fresh remote session.

### 6. Explicit `$skill`, File, and Media Attachments on `turn/start`

- `prepare_external_turn_input` resolves all `UserInput` variants without dropping structured inputs while keeping the persisted `rollout-*.jsonl` `UserMessageEvent` intact:
  - **`UserInput::Skill`**: Resolves the selected skill's `SKILL.md` (matching Codex's selection behavior), deduplicates by canonical path, and appends `<skill><name>...</name><path>...</path>...</skill>` to the prompt sent to `native-runner.ts`.
  - **`UserInput::Mention` & `UserInput::LocalFile`**: Text files (up to 512 KiB) are inlined as `<file path="...">...</file>` matching Codex's treatment; binary/media files (images, PDFs, audio, video) are base64-encoded as `ExternalTurnAttachment` entries.
  - **`UserInput::LocalImage`, `UserInput::Image`, & `UserInput::File`**: Decoded or read into `ExternalTurnAttachment` entries (or inlined for text data URLs) and forwarded in the `turn/start` NDJSON payload.
- `native-runner.ts` uploads each `ExternalTurnAttachment` via `GeminiWebClient.uploadFile()` before calling `GeminiWebClient.stream(..., { attachments })`, matching `acp-adapter.ts`.

### 7. `@` Mention Menu UX (`CompletionMenu.svelte`)

- Native `gemini-web` threads use the standard Codex composer completion flow (`$` skills and `@` file mentions).
- Typing bare `@` with an empty query now queries `thread/files/search` (`FuzzyFileSearchMode::Workspace` permits empty queries) and immediately displays workspace file suggestions instead of rendering the static `"Type to search for files"` placeholder.

### 8. Incremental Rollout & Migration

- **Phase 1 (this branch, `feat/native-gemini-backend`)**:
  - `codex-state` migration `0068_thread_external_backends.sql` + `StateRuntime` CRUD + unit tests.
  - `codex-app-server-protocol` `ThreadCapabilities` + `GEMINI_WEB_PROVIDER_ID = "gemini-web"`.
  - `codex-app-server` capability gating (`thread/revert`, `thread/revert/preview`, `thread/fork`), `ExternalBackendManager` NDJSON runner client, `thread/start` / `turn/start` / `turn/interrupt` / `thread/compact/start` / `thread/delete` integration for `gemini-web` threads.
  - Thin Bun/TS runner `internal/acpbridge/gemini/native-runner.ts` wrapping `GeminiWebClient` over NDJSON stdio with full unit tests.
- **Phase 2 (follow-up after experimentation)**:
  - Wire WebUI thread creation and model picker to create native `model_provider: "gemini-web"` threads directly on `app-server`.
  - Retire `acp:gemini:*` routing from `internal/acpbridge` and `acp-projection.ts` once verified.

## Consequences

- **Positive**: One thread store, one rollout format, one notification stream, full parity for working/unread/pinned/sections/archive/diffs/wakeups, and zero drift between Codex and Gemini Web UI rendering.
- **Negative**: Requires managing a thin Bun subprocess from `mekugi-app-server` for Gemini Web transport (kept small and replaceable if transport is ever ported to Rust).
- **Trade-off**: Rollback, fork, and side threads are intentionally unavailable on `gemini-web` threads; context reset replaces them via remote session rollover + delete.

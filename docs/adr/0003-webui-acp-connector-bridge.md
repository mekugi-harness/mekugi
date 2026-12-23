# WebUI ACP support via connector bridge

Status: Accepted

## Context

Mekugi WebUI needs to run and manage Agent Client Protocol (ACP) coding agents
(starting with Antigravity CLI, `agy acp`) alongside native Mekugi/Codex
threads while preserving two hard architectural boundaries:

1. `mekugi web` is strictly a UI-only asset and machine-registry host
   (`mekugi-webui/CONTRACT.md`). It holds no runtimes, child processes, or
   machine proxy routes and may run on a separate host from execution machines.
2. `mekugi-app-server` (`codex-rs/`) owns the native Mekugi/Codex runtime
   and protocol. Adding ACP orchestration directly to `mekugi-app-server`
   would be disproportionately large and couple unrelated agent runtimes to the
   Rust daemon.

An earlier prototype (`proto/external-chat`) served a `/chat.v1` HTTP/SSE
backend with its own SQLite transcript store on the WebUI origin. That shape
does not fit ACP: ACP agents execute locally on a specific machine (with that
machine's workspaces, credentials, and MCP servers), own their own session
history (`session/list`, `session/load`, `session/resume`), and require
bidirectional JSON-RPC for streaming `session/update` notifications and
agent-to-client `session/request_permission` calls.

## Decision

### Host the ACP bridge inside `mekugi connector`

Add an internal Go package `mekugi-tui/apps/mekugi/internal/acpbridge/` and
mount it opt-in on `mekugi connector` alongside `/api/control` and
`/api/resources/*`:

- **`GET /api/acp`** (WebSocket, subprotocol `mekugi.acp.v1`): uses the
  same exact-origin admission and first-message `initialize` bearer-token
  authentication as `/api/control`. Returns `404` when no ACP agents are
  configured on the connector.
- **`GET /api/acp/figures/{id}`** (HTTP, `Authorization: Bearer`): serves
  validated Mekugi figure JSON payloads (`^[A-Za-z0-9_-]{4,64}$`) from the
  configured local figure directory (default `~/.local/state/mekugi-mcp/figures`)
  with optional fallback to `MEKUGI_MCP_URL/figures/{id}`.
- **No changes to `mekugi web` or `mekugi-app-server`**: existing machine
  entries (`{ id, label, endpoint, token }`), bearer rotation (`SIGHUP`),
  CSP (`connect-src http: https: ws: wss:`), and `/api/threads/state`
  remain unchanged.

### Wire contract (`mekugi.acp.v1`)

After the connector validates the first `initialize` message (stripping
`params.token`), the WebSocket carries JSON-RPC 2.0 frames:

- **Bridge discovery**: `bridge/agents/list` returns configured ACP agents on
  this machine (`id`, `label`, `kind`, `ready`, `error`,
  `agentCapabilities`, `authMethods`, `defaultCwd`).
- **Proxied ACP RPCs**: client requests include `agentId` in `params`
  (`session/list`, `session/new`, `session/load`, `session/resume`,
  `session/prompt`, `session/cancel`, `session/set_mode`,
  `session/set_config_option`, `session/fork`, `session/close`,
  `authenticate`). The bridge strips `agentId` before forwarding to the
  target agent's stdio pipe and injects `agentId` on outgoing notifications and
  agent-initiated requests.
- **Server-owned sessions, paginated snapshots & reconnect sync**: `acpbridge`
  owns the stdio child process(es) independently of browser connections.
  Closing or refreshing a browser tab does not kill an active turn. Rather than
  proxying multi-megabyte raw `session/load` replays directly over browser
  WebSockets, `acpbridge` singleflights `session/load` on the server, normalizes
  and caches the session's transcript items in memory, and serves
  cursor-paginated slices via `bridge/session/snapshot` (`limit`, `before`)
  alongside live delta subscription, active-turn status, pending
  `session/request_permission` prompts, reconciled runtime flags, and accurate
  context usage. `bridge/session/attach` remains available for lightweight
  subscription.
- **Agent adapters**: agent-specific behavior (such as `agy`'s
  `AGY_CLI_AUTO_COMPACT_OVERRIDE` default vs already-running session window,
  `settings.json` `toolPermission` mode label reconciliation, and runtime flags
  display) lives behind an `agentAdapter` interface inside `acpbridge` rather
  than leaking into the browser or generic ACP plumbing.
- **Bidirectional approvals**: agent-initiated `session/request_permission`
  requests are fanned out to subscribed browser clients; the first response
  settles the request and notifies other clients to clear the prompt.

### Process model for `agy acp`

Default `agy` to `agy acp --stdio --process-per-session`.

`agy` 1.6.1 includes an in-process stdio `Router` (`cli/acp/router`) that
spawns an isolated `agy acp --worker` per active session and reaps the worker
on `session/close`. Compared to single-process `agy acp --stdio`:

- Crash, hang, and memory isolation per session outweighs the ~0.5-1.5s worker
  cold start on `session/new` / `session/load`.
- Closing a session reclaims worker RSS automatically.
- `acpbridge` still talks to one stdio pipe per configured agent; low-RAM
  hosts can omit `--process-per-session` in their connector config.

### Unified thread list with backend logo

ACP sessions appear in the **same thread list** as native Mekugi threads in the
WebUI sidebar and quick switcher, ordered by pinned status and latest update:

- Each `ThreadCard` and session header displays a compact backend logo
  (Mekugi mark for native threads, Antigravity logo for `agy`, generic ACP
  glyph for other ACP agents).
- Hash navigation uses `#machine=<id>&acp=<agent>&session=<sessionId>` and
  `#machine=<id>&acp=<agent>&new=1`.
- Pin and unread state reuse `/api/threads/state` with namespaced thread IDs
  (`acp:<agentId>:<sessionId>`).

## Consequences and non-goals

- Every execution machine running `mekugi connector` gains ACP support over
  its existing endpoint, token, and reverse proxy with zero new ports.
- `acpbridge` is structured as a standalone internal Go package so a future
  ACP-only host could mount it without `mekugi-app-server` if needed.
- This decision does not add ACP support to `mekugi-app-server` or
  `mekugi-tui`, and does not introduce server-side transcript duplication in
  SQLite.

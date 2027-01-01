# Antigravity (agy) ACP customization for Mekugi philosophy

Status: Accepted

## Context

Running stock `agy acp` exposes Antigravity's full builtin file, shell,
search, edit, and swarm toolset alongside its own prompt defaults and UI modes.
Mekugi's philosophy centers on one JavaScript Code Mode execution interface,
structured figures/reports, lean token budgets, guardian/auto-review with human
approvals, and one quiet flat UI without competing modes.

## Decision

### Replace builtin execution tools with Mekugi's built-in Code Mode MCP

Configure `agy` under `acpbridge` to run in a Mekugi-aligned profile with zero
external service dependencies:

- **Minimal builtin tool surface**: launch `agy acp` with
  `--process-per-session`, `--include-default-customizations=false`, and an
  embedded `--agent mekugi` custom agent profile that disables overlapping
  builtin shell, file editing, grep/find, and swarm tools. Enable
  `view_file` (exposed as `read_file`) for images because agy offloads
  MCP image blocks to disk. This reader can also read ordinary files;
  it is not an image-only permission.
- **Built-in localhost Code Mode MCP (`mekugi-app-server --code-mode-mcp`)**:
  by default (when `--acp-mcp-url` is not explicitly overridden), `mekugi
  connector --acp-agy` spawns its sibling `mekugi-app-server --code-mode-mcp`
  bound to `127.0.0.1:0` with a random per-process bearer token and stdin-EOF
  parent-death cleanup. That helper runs Mekugi's own sibling
  `codex-code-mode-host`, serves Streamable HTTP MCP (`exec`, `wait`,
  `title`) with `cd(path)` inside `exec` and nested
  `tools.request_user_input_async`, `tools.send_message_to_user_async`,
  native `fs`, `utils`, `tools.exec_command`, `tools.wait_for`, and
  `ui`, and stores frozen views inside execution receipts. The ACP
  adapter uses native unified exec with one process store per MCP
  session. [Wait semantics](0007-native-waits.md) match the native
  shell. The result header carries reminders to the connector.
  The local launcher supplies the cell cwd and session log
  directory. Turn-only approvals, hooks and transcript notifications
  require a Codex turn and are not simulated by MCP.
- **MCP configuration**: `acpbridge` starts agy with a `--gemini-dir`
  overlay. Its `config/mcp_config.json` preserves other servers and sets
  `timeoutSeconds: -1` for `mekugi-code-mode` to disable agy's 180s
  tool-call timeout. The bundled server tracks the session working
  directory through MCP `roots/list`. If the bridge cannot prepare the
  overlay, it passes the server through ACP `mcpServers` with an
  `X-Mekugi-Workdir` or `X-Mekugi-Workdir-Base64` header instead.
  This fallback does not disable agy's timeout. Use `--acp-mcp-url`
  to connect to an external server instead of the bundled one.
- **Cell waits**: the connector requests a 300s cap for `exec` and `wait`
  instead of the standalone server's 120s cap. The generated agy profile
  reports the bundled cap. Shell calls pause the cell timer. The same
  cap bounds the initial foreground wait, not the command's lifetime.
- **Disable client `fs` / `terminal` capabilities**: `acpbridge`
  advertises `clientCapabilities: { fs: { readTextFile: false, writeTextFile: false }, terminal: false }`
  so all workspace execution routes through Code Mode rather than ad-hoc
  ACP client callbacks.

### Align prompts, review, and telemetry with Mekugi

- **Generated agent**: render the shared Code Mode guidance and built-in
  MCP catalog into the embedded agent. The bridge installs its static
  part through `--agent` or, if unavailable, as a prompt append without
  frontmatter. Only new sessions receive the final workspace context
  through `_meta.antigravity.systemPrompt.append`. No per-session data
  goes in the shared file. External MCP overrides must implement the
  same interface.
- **Auto-review and human approvals**: enable `_meta.antigravity.autoReview`
  by default (configurable per agent) instead of blanket
  `--dangerously-skip-permissions`, and surface `session/request_permission`
  through Mekugi's existing `Prompt.svelte` approval bar.
- **Usage and runtime flags visibility**: bridge-started `agy` sessions apply
  `AGY_CLI_AUTO_COMPACT_OVERRIDE` (defaulting to `350,000` when unset) and
  surface it as the session's context window, while already-running /
  externally started sessions report their actual model/session window (never
  clamping below used tokens). `acpbridge` also exposes effective runtime flags
  (e.g., `toolPermission`, `--agent`, `--sandbox`, active window) and
  reconciles the `default` mode label with `settings.json` `toolPermission` so
  Session Details and the composer reflect the session's real behavior.

### Native-feeling WebUI presentation

- **One UI, no extra modes**: keep Mekugi's single flat reading surface and
  floating composer (`mekugi-webui/DESIGN.md`); map ACP `models` /
  `configOptions` to Mekugi's existing picker controls without adding
  Antigravity-specific mode panels.
- **Code Mode cell rendering & structured receipts**: `mekugi-app-server
  --code-mode-mcp` records structured execution receipts (exact `fs` unified
  diffs, `exec_command` exit codes/output, `view_image` paths, and `figure`
  emissions, plus async messages and questions) under `<figure_dir>/receipts/`.
  The key hashes the script (or `wait` cell ID) and output. Each receipt
  adds a unique ID to the output to disambiguate repeated calls. `acpbridge`
  attaches those receipts (`mekugiItems`) to both `bridge/session/snapshot` items
  and live `tool_call` / `tool_call_update` updates, and the WebUI projects
  them directly into native `Read` / `Edit` / `Run` / `Image` / `Figure` rows
  (falling back to lightweight JS AST parsing only for legacy sessions without
  receipts).
- **Figure rendering**: render frozen views from structured receipts.
  The connector still resolves file-backed figures in older histories.

## Consequences and non-goals

- `agy` sessions in Mekugi WebUI share the same Code Mode execution workflow,
  figures/reports, visual hierarchy, and approval ergonomics as native Mekugi
  threads.
- Generic non-`agy` ACP agents remain supported by `acpbridge` without
  requiring `_meta.antigravity` fields.
- This decision does not modify `mekugi-mcp`'s tool schema or add a second
  figure renderer in the WebUI.

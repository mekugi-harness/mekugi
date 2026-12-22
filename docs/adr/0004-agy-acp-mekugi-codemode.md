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
  builtin shell, file-read/edit, grep/find, and swarm tools so the model
  executes through Mekugi Code Mode.
- **Built-in localhost Code Mode MCP (`mekugi-app-server --code-mode-mcp`)**:
  by default (when `--acp-mcp-url` is not explicitly overridden), `mekugi
  connector --acp-agy` spawns its sibling `mekugi-app-server --code-mode-mcp`
  bound to `127.0.0.1:0` with a random per-process bearer token and stdin-EOF
  parent-death cleanup. That helper runs Mekugi's own sibling
  `codex-code-mode-host`, serves Streamable HTTP MCP (`exec`, `wait`,
  `request_user_input_async`, `send_message_to_user_async`) with
  native `fs`, `utils`, `tools.exec_command`, `tools.write_stdin`, and
  `figure(spec)`, and writes emitted figures directly into `acpbridge`'s figure
  directory. `acpbridge` attaches the server via ACP `mcpServers` (passing
  per-session `X-Mekugi-Workdir` from the session `cwd`) so `agy` works out of
  the box without deploying or running an external `mekugi-mcp` service.
  `--acp-mcp-url` remains an optional override for external clusters.
- **Disable client `fs` / `terminal` capabilities**: `acpbridge`
  advertises `clientCapabilities: { fs: { readTextFile: false, writeTextFile: false }, terminal: false }`
  so all workspace execution routes through Code Mode rather than ad-hoc
  ACP client callbacks.

### Align prompts, review, and telemetry with Mekugi

- **Lean system prompt append**: pass a concise, token-lean guidance block via
  `_meta.antigravity.systemPrompt.append` instructing `agy` to batch
  workspace inspection and edits inside `mekugi-mcp` `exec` cells, use
  `figure(spec)` for diagrams/tables/reports and emit
  `[Figure: <title>](mekugi:figure/<id>)` on its own line, and avoid verbose
  tool narration.
- **Auto-review and human approvals**: enable `_meta.antigravity.autoReview`
  by default (configurable per agent) instead of blanket
  `--dangerously-skip-permissions`, and surface `session/request_permission`
  through Mekugi's existing `Prompt.svelte` approval bar.
- **Usage visibility**: map `_meta.antigravity.turnUsage` into the WebUI's
  session details / usage display.

### Native-feeling WebUI presentation

- **One UI, no extra modes**: keep Mekugi's single flat reading surface and
  floating composer (`mekugi-webui/DESIGN.md`); map ACP `models` /
  `configOptions` to Mekugi's existing picker controls without adding
  Antigravity-specific mode panels.
- **Code Mode cell rendering**: when projecting ACP `tool_call` /
  `tool_call_update` events into `Transcript.svelte` / `EntryView.svelte`,
  recognize `mekugi-mcp` `exec` / `wait` calls and render their JS code
  and output with Code Mode styling rather than raw JSON blobs.
- **Figures rendering**: parse `[Figure: <title>](mekugi:figure/<id>)` lines
  in ACP assistant messages and render them inline using `FigureView.svelte`
  backed by `GET /api/acp/figures/{id}` on the machine's connector.

## Consequences and non-goals

- `agy` sessions in Mekugi WebUI share the same Code Mode execution workflow,
  figures/reports, visual hierarchy, and approval ergonomics as native Mekugi
  threads.
- Generic non-`agy` ACP agents remain supported by `acpbridge` without
  requiring `_meta.antigravity` fields.
- This decision does not modify `mekugi-mcp`'s tool schema or add a second
  figure renderer in the WebUI.

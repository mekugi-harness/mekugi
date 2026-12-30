# Mekugi product

## Intent and authority

**User requirements** define the outcomes, capabilities and limits that
redesigns must preserve unless the user changes them. **Current approach**
describes how Mekugi meets those requirements today. Architecture,
protocols, algorithms, defaults, bounds and UI mechanics can change when
their contracts and consumers change together.

Owner specifications (`SPEC.md`) and boundary contracts (`CONTRACT.md`,
`docs/contracts/`) follow the same distinction. Implementing or documenting
a design choice does not make it a requirement.

## User requirements

### Required outcome

Make coding agents more efficient, easier to supervise, and less dependent
on constant human attention. Let users start work, step away, and return
from another device without losing progress or control.

- **Agent efficiency:** deliver faster, cheaper, higher-quality work than
  stock Codex with fewer model round trips and less unnecessary context.
- **Human efficiency:** let users supervise several tasks without watching
  each one. Show what needs a decision and let independent work continue.
- **Continuity and control:** let users review, steer and recover work
  across devices, machines and agents while keeping each machine's
  permissions and each agent's capabilities clear.

Speed or cost gains alone do not establish success. Claims of improvement
over stock Codex require [controlled comparisons](benchmarks.md) that
also assess the quality of the completed work.

Rank tradeoffs within a change, while preserving correctness:

1. **Stock Codex cost**: reduce unnecessary round trips and payload size.
2. **AX / UX**: make agent and user workflows clearer, observable, and
   recoverable.
3. **Agent performance**: improve task effectiveness without weakening
   correctness or host authority.

### Explicit scope constraints

- **Codex remains the root execution authority for native sessions.**
  Preserve command execution (`exec_command` via JavaScript `exec`),
  approvals, permissions, process control and batch/parallel semantics.
  External agents retain their own execution and permission models.
  Mekugi has no OS sandbox and does not ship the stock patch tool or CLI.
  Do not introduce custom editing languages or transports.
- **One interactive UI and one stock JavaScript execution interface.**
  Internal identifiers do not introduce extra user-facing modes. Direct
  execution mode is unsupported.
- **Product-local session resume.** Mekugi resumes Mekugi sessions; stock
  Codex resumes stock Codex sessions. Neither resumes the other's sessions.
- **Session identity.** A session starts only after the first message is
  sent and saved. An empty transcript is not a session and has no Mekugi
  session ID. If stock Codex already assigns an ID, keep it unchanged.
- **Auxiliary features stay non-invasive.** Presentation, previews,
  metrics and diagnostics do not change execution outcomes or add
  display-only text to model context.
- **Fallback harness prompt stays Mekugi-only.** Include only what an
  agent needs to use Mekugi that tool schemas, runtime guidance and
  developer context do not already cover. Omit general task execution,
  validation, coding style and presentation coaching.

### Core user capabilities

#### Agent efficiency

- **Source-grounded continuity.** Reset context without a summary, reload
  selected current sources, report measured context usage and preload
  relevant sources for fresh delegates.
- **Bounded, recoverable context.** Support batched, bounded source reads,
  semantic and structural navigation, bounded command output with exact
  continuation, and lossless reference deduplication.
- **Measurable efficiency.** Show [feature use, token consumption and
  estimated costs](guide/configuration.md#metrics). Distinguish estimates
  from billed charges and missing measurements from zero.

#### Human efficiency

- **First use.** Let a user or setup agent install Mekugi, configure a
  provider and verify a first reply in either client without a separate
  Codex CLI. Users can supply credentials privately, outside the chat.
- **Attention management.** Across machines, surface pending approvals,
  unanswered questions and failures so users can tell where to intervene.
  Let agents ask questions without blocking unrelated work. Never treat
  silence as approval.
- **Scheduled follow-up.** Let a user ask an agent to check back once in
  a saved conversation without keeping a client open or polling the model.
  Keep the conversation's permissions in force.
- **Interactive answers.** Let users explore results locally, for example
  by changing a chart threshold, without sending another message, running
  a command or changing the saved evidence.

#### Continuity and control

- **Server-owned sessions.** Start a task in the terminal, disconnect and
  pick up the same work in a browser while the agents keep running. A
  server shutdown stops active work; saved conversations remain resumable.
- **Multiple machines and agents.** Manage work on different machines
  from one workspace. Use native Codex alongside external agents and
  make differences in supported actions visible. Keep headless automation
  and custom Responses providers available.
- **Review and recovery.** Prioritize explicit agent edits over recognizing
  user shell activity. Live Diff must show provisional changes as model
  tokens arrive, not just the completed diff. Use [edit evidence](contracts/change-evidence.md)
  for short-ID review, Saved Diff, surgical undo and agent handoffs.
- **Supervision.** Group activity by reasoning and let users steer or
  interrupt work. Preserve hook trust prompts and interactive remote-write
  and `sudo` guards in native sessions. `--yolo` alone must not bypass
  those guards. Keep private `sudo` and GPG inputs out of model context.

## Current approach (replaceable)

- **Native runtime (`codex-rs/`).** The Rust app server owns native
  sessions. Rust handles execution, V2 agent coordination, provider routing,
  account operations, shell guards, environment facts, source and skill
  acquisition, usage notices and retained edit history.
- **Terminal and browser.** The Go launcher and terminal client
  (`mekugi-tui/`) connect directly to the local native server. The Svelte
  client (`mekugi-webui/`) connects to each execution machine through
  its authenticated Go connector (`internal/connector/`). The web host
  serves the UI and stores machine connections; it does not run agents.
- **External agents.** The connector's [Agent Client Protocol bridge](guide/remote.md#acp-agents-and-antigravity-agy)
  (`internal/acpbridge/`) brings Antigravity, Gemini Web and other ACP
  agents into the browser. They support a subset of native capabilities.
- **Context and coordination.** [Context resets](guide/sessions.md#compaction-and-recovery)
  use `new_context` for explicit checkpoints and optional source reload,
  separate from agent waits. Child reply summaries travel in the original
  reply. Optional timed [progress summaries](contracts/coordination.md)
  require new retained edit evidence.
- **Model input.** Deduplicate repeated output and keep guidance, tool
  descriptions and results concise. Native helpers include `mcat`, `mrun`,
  `msymbol`, `mfinspect` and `mchanges`.
- **Edit capture.** Mekugi records explicit filesystem changes. It also
  compares eligible files under each agent shell command's starting
  directory, with or without a Git checkout. Concurrent edits can appear
  in that diff.

See the [user guides](../README.md#guides), [contributor workflows](contributing/development.md)
and [specifications and contracts](index.md).

## Non-goals

**Binding exclusions** (from scope constraints above):

- Replacing Codex's approval or permission flow, root agent runtime, or
  stock execution tools other than the removed patch tool and CLI.
- Direct execution mode or cross-product session resume with stock Codex.

**Current implementation exclusions** (not necessarily permanent):

- Relevance-filtered tool output, cross-session memory, interactive code
  editing, hosted benchmarking, binary file editing through source readers,
  or crash-atomic multi-file writes.

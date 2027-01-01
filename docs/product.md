# Mekugi product

## Intent and authority

**User requirements** define the outcomes, philosophy, capabilities and limits
that redesigns must preserve unless the user changes them. **Current
approach** describes how Mekugi meets those requirements today. Architecture,
protocols, algorithms, defaults, bounds and UI mechanics can change when their
contracts and consumers change together.

Owner specifications (`SPEC.md`) and boundary contracts (`CONTRACT.md`,
`docs/contracts/`) follow the same distinction. Implementing or documenting a
design choice does not make it a requirement.

## User requirements

### Required outcome

Make coding agents more efficient, easier to supervise, and less dependent on
constant human attention. Let users start work, step away, and return from
another device without losing progress or control.

- **Agent efficiency:** deliver faster, cheaper, higher-quality work than
  stock Codex with fewer model round trips and less unnecessary context.
- **Human efficiency:** let users supervise several tasks without watching
  each one. Show what needs a decision and let independent work continue.
- **Continuity and control:** let users review, steer and recover work across
  devices, machines and agents while keeping each machine's permissions and
  each agent's capabilities clear.

Mekugi builds on upstream Codex foundations (JavaScript Code Mode, `ALL_TOOLS`
deferred discovery, async user questions and messaging, `wait_command`,
`new_context`, Guardian auto-review, V2 multi-agent and hooks) while solving
four recurring problems in stock Codex:

- **Token, latency and round-trip waste:** bloated system prompts and tool
  schemas, optional direct-mode and legacy tool surface, short polling loops
  that expire KV-cache TTLs, repeated tool output, and hidden background LLM
  calls.
- **Long-session and multi-agent degradation:** lossy LLM compaction summaries
  that carry stale noise and drift from disk, subagent warm-up tax,
  terminal-bound process lifetimes, and no durable one-shot follow-ups or
  persistent directory switches.
- **Supervision and edit-safety gaps at scale:** no streaming diff preview,
  fragile `apply_patch` editing and noisy process-write diffs, no surgical
  per-edit undo, blocking user questions, `--yolo` bypassing remote writes or
  `sudo`, and private credentials leaking into chat or history.
- **Client and provider fragmentation:** a single-machine terminal CLI tied to
  OpenAI and cloud defaults, and fragile parallel pipelines whenever new
  providers or external agents are bolted on.

Speed or cost gains alone do not establish success. Claims of improvement over
stock Codex require [controlled comparisons](benchmarks.md) that also assess
the quality of the completed work.

Rank tradeoffs within a change, while preserving correctness:

1. **Stock Codex cost**: reduce unnecessary round trips and payload size.
2. **AX / UX**: make agent and user workflows clearer, observable, and
   recoverable.
3. **Agent performance**: improve task effectiveness without weakening
   correctness or host authority.

### Product philosophy and rejected stock Codex patterns

Future changes and upstream imports must preserve these principles and avoid
re-introducing the stock Codex patterns Mekugi deliberately changed or removed:

- **Enforce efficiency in the runtime, not via prose.** When a failure mode is
  structural (short polling loops that break KV-cache TTLs, unnecessary tool
  or skill probing, or wasted wakeups), fix it via structural enforcement in
  runtime mechanics (dropping `sleep`/`clock` and short shell yield timers,
  defaulting `wait_command` to uncollected cell sessions, durable one-shot
  `schedule_wakeup`, injected catalogs and typed constraints) instead of
  rule-by-exception prompt bloat.
- **Minimal, model-scoped harness instructions.** Default frontier models to a
  stripped Mekugi-only prompt and keep fallback prompts free of personality,
  coding-style, validation, presentation and OS-sandbox essays. Leave
  personality and workflow coaching to user and project instructions, and keep
  non-GPT and external agent surfaces free of stock Codex base prompts.
- **Native model idioms over bespoke edit or wire DSLs.** Prefer interfaces
  models already know natively (standard JS `fs` promises and small checked
  helpers inside upstream Code Mode) over `apply_patch`, custom editing
  languages, hashline formats or compressed wire protocols that inflate prompt
  overhead and fight model priors.
- **Postel's Law for tool ergonomics; fail fast on ambiguity.** Be liberal in
  what tools accept when agent intent is unambiguous and safe (tolerant
  clamping of `end` past EOF in `mcat` and `utils.replaceText`, skipping
  benign unknown flags in read helpers), and conservative in what they emit.
  Fail fast on genuinely ambiguous, destructive, or invalid operations (such
  as `start` past EOF, `start > end`, or mismatched literal edits) so agents
  do not burn round trips fighting pedantic validation.
- **Lean cold-start surface with no competing modes.** Make upstream Code Mode
  the sole execution interface and keep one quiet flat UI. Reject direct tool
  mode, collaboration/plan modes, `update_plan`, blocking `request_user_input`,
  v1 multi-agent, and redundant or rare globals (`tool_search`, `write_stdin`,
  `clock`, `sleep`, `setTimeout`/`clearTimeout`, `notify`, `yield_control`,
  `wait_for_environment`, `request_permissions`, `skills__*`, MCP resource
  tools and plugin-install suggestions). Route async and rare tools through
  upstream `ALL_TOOLS` with one-line descriptions in `exec`, and omit
  irrelevant parameters (such as approval fields under `never` policy).
- **Single-generation structure and fresh-source continuity.** Never add
  hidden background LLM calls for compaction summaries, thread titles or
  shadow skill ranking. Replace stock Codex's summary compaction with
  summary-free `new_context` resets that prune to system instructions, recent
  verbatim user inputs and fresh reads of selected current sources (proactively
  at phase boundaries, dead ends and task switches, without wiping context on
  brief same-thread follow-ups). Let agents name threads directly
  (`tools.title`) and deliver child summaries and updates once without
  redundant relay or echo.
- **Token-minimal, diff-first model boundary.** Use short, scannable scoped
  IDs (runs, changes, questions, spills) instead of long random or UUID
  tokens. Deduplicate repeated output (preferring unified diffs over
  fragmented references), deliver instruction and catalog changes as diffs,
  spill omitted output from upstream middle truncation (and large user
  prompts) to session storage with exact continuation links, and repair large
  failed scripts by diff rather than resending them in full.
- **Diff-first, caller-attributed review ("git for agents, lazygit for
  humans").** Project edits as live and saved diffs sectioned by caller and
  source, never raw edit scripts. Roll back failed filesystem cells
  automatically, scope shell diffing to the active directory while filtering
  verified Git transitions, and support surgical per-ID and per-path undo.
- **Direct host execution with real guardrails and calibrated autonomy.**
  Reject OS-sandbox theater, managed network proxies, product telemetry/OTel
  exports, cloud configuration bundles/Apps connectors and unused cloud-vendor
  identity stacks. Pair retained upstream Guardian auto-review and human
  approvals with Mekugi's hook trust prompts and `--yolo`-resilient
  remote-write and `sudo` guards with private secret entry. Delegate routine
  choices to agent judgment, ask early with concrete previews when
  user-visible design is genuinely ambiguous, defer instant-interrupt steering
  until an active assistant message completes, and never treat silence or
  delivery failure as user approval or decline.
- **One native runtime pipeline and clean stock-checkout degradation.**
  Integrate native providers (including Gemini Web) into the single native
  Codex turn, thread, event and history pipeline rather than building parallel
  stores or reducers. For external ACP agents, strip overlapping built-in
  tools and route execution through Mekugi's native Code Mode MCP with
  contract-generated guidance. Keep optional integrations (such as external
  skill managers or custom MCP servers) cleanly degradable on a stock
  checkout without assuming a personal setup.

### Explicit scope constraints

- **Codex remains the root execution authority for native sessions.** Preserve
  upstream command execution (`exec_command` via JavaScript `exec`),
  approvals, permissions, process control and batch/parallel semantics. Native
  file edits replace the removed `apply_patch` tool with the JS `fs` promises
  subset and checked helpers. External ACP agents retain their own outer
  session and permission models while routing local execution through Mekugi's
  Code Mode MCP where configured. Mekugi has no OS sandbox, no managed network
  proxy, and does not ship the stock CLI, TUI, SDKs or patch tool. Do not
  introduce custom editing languages or transports.
- **One interactive UI and one stock JavaScript execution interface.**
  Internal identifiers do not introduce extra user-facing modes. Direct
  execution mode, collaboration/plan modes and `update_plan` are unsupported.
- **Single native pipeline for native providers.** Native providers share
  `mekugi-app-server`'s thread, turn, event and history pipeline. Do not build
  parallel session stores, event reducers or prompt pipelines per provider.
- **Product-local session resume.** Mekugi resumes Mekugi sessions; stock
  Codex resumes stock Codex sessions. Neither resumes the other's sessions.
- **Session identity.** A session starts only after the first message is sent
  and saved. An empty transcript is not a session and has no Mekugi session
  ID. If stock Codex already assigns an ID, keep it unchanged.
- **Auxiliary features stay non-invasive.** Presentation, previews, metrics
  and diagnostics do not change execution outcomes or add display-only text to
  model context. Metrics stay local; stock telemetry export pipelines stay
  removed.
- **Harness prompts stay minimal and Mekugi-only.** Default frontier models to
  the stripped prompt and include in fallback prompts only what an agent needs
  to use Mekugi that tool schemas, runtime guidance and developer context do
  not already cover. Omit personality, general task execution, validation,
  coding style, presentation and OS-sandbox coaching.

### Core user capabilities

#### Agent efficiency

- **Source-grounded continuity.** Reset context without a summary, reload
  selected current sources, report measured context usage and preload
  relevant sources for fresh delegates.
- **Bounded, recoverable context.** Support batched, bounded source reads,
  semantic and structural navigation, bounded command output with exact
  continuation, and lossless reference deduplication.
- **Measurable efficiency.** Show [feature use, token consumption and
  estimated costs](guide/configuration.md#metrics). Distinguish estimates from
  billed charges and missing measurements from zero.

#### Human efficiency

- **First use.** Let a user or setup agent install Mekugi, configure a
  provider and verify a first reply in either client without a separate Codex
  CLI. Users can supply credentials privately, outside the chat.
- **Attention management.** Across machines, surface pending approvals,
  unanswered questions and failures so users can tell where to intervene. Let
  agents ask questions without blocking unrelated work. Never treat silence as
  approval.
- **Scheduled follow-up.** Let a user ask an agent to check back once in a
  saved conversation without keeping a client open or polling the model. Keep
  the conversation's permissions in force.
- **Interactive answers.** Let users explore results locally, for example by
  changing a chart threshold, without sending another message, running a
  command or changing the saved evidence.

#### Continuity and control

- **Server-owned sessions.** Start a task in the terminal, disconnect and pick
  up the same work in a browser while the agents keep running. A server
  shutdown stops active work; saved conversations remain resumable.
- **Multiple machines and agents.** Manage work on different machines from one
  workspace. Use native Codex and built-in native providers alongside external
  agents and make differences in supported actions visible. Keep headless
  automation and custom Responses providers available.
- **Review and recovery.** Prioritize explicit agent edits over recognizing
  user shell activity. Live Diff must show provisional changes as model tokens
  arrive, not just the completed diff. Use [edit evidence](contracts/change-evidence.md)
  for short-ID review, Saved Diff, surgical undo and agent handoffs.
- **Supervision.** Group activity by reasoning and let users steer or
  interrupt work. Preserve hook trust prompts and interactive remote-write and
  `sudo` guards in native sessions. `--yolo` alone must not bypass those
  guards. Keep private `sudo` and GPG inputs out of model context.

## Current approach (replaceable)

- **Native runtime (`codex-rs/`).** The Rust app server owns native
  sessions, including built-in native providers such as OpenAI Responses,
  custom Responses endpoints and [Gemini Web](adr/0005-native-gemini-web-backend.md).
  Rust handles execution, V2 agent coordination, provider routing, account
  operations, shell guards, environment facts, source and skill acquisition,
  usage notices, durable one-shot wake-ups and retained edit history.
- **Terminal and browser.** The Go launcher and self-contained terminal client
  (`mekugi-tui/`) connect directly to the local native server. The Svelte
  client (`mekugi-webui/`) connects to each execution machine through its
  authenticated Go connector (`internal/connector/`). The web host serves the
  UI and stores machine connections; it does not run agents.
- **External agents.** The connector's [Agent Client Protocol bridge](guide/remote.md#acp-agents-and-antigravity-agy)
  (`internal/acpbridge/`) brings Antigravity (`agy`) and other stdio ACP
  agents into the browser, pairing `agy` with Mekugi's built-in Code Mode
  MCP and contract-generated guidance. External agents support a subset of
  native capabilities.
- **Context and coordination.** [Context resets](guide/sessions.md#compaction-and-recovery)
  use `new_context` for explicit checkpoints and optional source reload,
  separate from agent waits. Child reply summaries travel in the original
  reply, and agents name threads directly via `tools.title`. Optional timed
  [progress summaries](contracts/coordination.md) require new retained edit
  evidence.
- **Model input.** Default frontier models use a stripped Mekugi-only prompt.
  Native context deduplicates repeated output, sends instruction and catalog
  updates as diffs, spills oversized output and prompts, and keeps guidance,
  tool descriptions and results concise. Native helpers include `mcat`,
  `mrun`, `msymbol`, `mfinspect` and `mchanges`.
- **Edit capture.** Mekugi records explicit JS `fs` promises and `utils`
  edits with live V8 replay and rollback on uncaught failure. It also compares
  eligible files under each agent shell command's starting directory, with or
  without a Git checkout, filtering verified Git transitions. Concurrent edits
  can appear in that diff.

See the [user guides](../README.md#guides), [contributor workflows](contributing/development.md)
and [specifications and contracts](index.md).

## Non-goals

**Binding exclusions** (from scope constraints and philosophy above):

- Replacing Codex's approval or permission flow, root agent runtime, or
  JavaScript Code Mode execution interface.
- Direct execution mode, collaboration/plan modes, `update_plan`, blocking
  `request_user_input`, or cross-product session resume with stock Codex.
- Restoring `apply_patch`, bespoke editing/wire DSLs, OS sandboxes,
  `network-proxy`, stock CLI/TUI/SDKs, v1 multi-agent, summary-based
  compaction, background title/ranking LLM calls, product telemetry/OTel,
  cloud config/Apps bundles, or unused cloud-vendor identity stacks.
- Building parallel session, event or prompt pipelines for native providers.

**Current implementation exclusions** (not necessarily permanent):

- Relevance-filtered tool output, cross-session memory, interactive code
  editing, hosted benchmarking, binary file editing through source readers, or
  crash-atomic multi-file writes.

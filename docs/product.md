# Mekugi product

## Intent and authority

This document separates **binding user requirements** from **replaceable design approaches**:

- **User requirements**: outcomes, capabilities, and explicit scope constraints imposed by the
  user. Redesigns must preserve them unless the user changes them.
- **Current approach (replaceable)**: architecture, protocols, algorithms, defaults, bounds, and
  UI mechanics chosen by agents to satisfy those requirements. Being implemented or documented does
  not make a choice a requirement; redesigns may replace any of them while updating affected
  contracts and consumers together.

Owner specifications (`SPEC.md`) and boundary contracts (`CONTRACT.md`, `docs/contracts/`) follow
the same split.

## User requirements

### Required outcome

Deliver faster, cheaper agent work with fewer model round trips and higher quality than stock Codex,
within the explicit constraints below. Speed or cost gains alone do not establish success; claims
require controlled measurement (see [codex-setup-ab](https://github.com/yusing/codex-setup-ab)).

Rank tradeoffs within a change, while preserving correctness:

1. **Stock Codex cost**: reduce unnecessary round trips and payload size.
2. **AX / UX**: make agent and user workflows clearer, observable, and recoverable.
3. **Agent performance**: improve task effectiveness without weakening correctness or host authority.

### Explicit scope constraints

- **Codex remains the root execution authority.** Keep command execution
  (`exec_command` via JavaScript `exec`), approvals, permissions, process control,
  and batch/parallel semantics. OS-level sandboxing has been removed. Mekugi does not ship the stock patch tool or
  CLI. Do not introduce custom editing languages or transports.
- **One interactive UI and one stock JavaScript execution interface.** Internal identifiers do not
  introduce extra user-facing modes. Direct execution mode is unsupported.
- **Product-local session resume.** Mekugi resumes Mekugi sessions; stock Codex resumes stock Codex
  sessions. Cross-product resume is unsupported in either direction.
- **Session identity.** A session starts only after the first message is sent
  and saved. An empty transcript is not a session and has no Mekugi session
  ID. If stock Codex already assigns an ID, keep it unchanged.
- **Auxiliary features stay non-invasive.** Presentation, previews, metrics, and diagnostics do not
  alter execution outcomes or add display-only text to model context.
- **Fallback harness prompt stays Mekugi-only.** The fallback system prompt
  carries only what an agent needs to understand and use Mekugi that other
  instruction surfaces (tool schemas, runtime guidance, and developer context)
  do not already cover, omitting general task-execution, validation,
  coding-style, or presentation coaching.

### Core user capabilities

- **Source-grounded continuity**: summary-free context resets that reload selected current sources,
  measured context-usage notices, and preloaded context for fresh delegates.
- **Bounded, recoverable context**: batchable bounded source reads, semantic/structural navigation,
  bounded command output with exact continuation, and lossless reference deduplication.
- **Agent edits first**: prioritize explicit agent edits over recognizing user
  shell activity. Keep short-ID review, Saved Diff, surgical undo, and agent
  handoffs as consumers of [edit evidence](contracts/change-evidence.md).
  Mekugi records explicit filesystem changes. In sessions started at a Git
  worktree root, it also compares eligible files across each agent shell run.
  Concurrent changes can appear in that run's diff.
  Live Diff streams provisional target changes as model tokens arrive.
  A completed diff alone is not a live preview.
- **Observable, controllable sessions**: live edit previews, reasoning-grouped activity, interactive
  remote-write and `sudo` guards (even with `--yolo`), private secret dialogs (`sudo`/GPG) kept out
  of model context, and hook trust prompts.
- **Server-owned multi-client sessions**: terminal and browser UIs sharing a reusable Session API
  over an authenticated connector, surviving client disconnect, plus headless automation, custom
  Responses providers.

## Current approach (replaceable)

The current product implements these requirements through:

- **Native runtime (`codex-rs`)** owning execution, V2 collaboration/waits, summary-free reset
  (`new_context`), source/skill acquisition, OS/Git environment facts, context-usage notices,
  model-input output deduplication, provider routing, retained edit history and
  `mchanges`, and native helper commands (`mcat`, `mrun`, `msymbol`, `mfinspect`).
- **Go server and clients (`mekugi-tui/apps/mekugi`, `mekugi-tui/modules/`)** owning client
  attachments, terminal and Svelte browser UIs, live edit presentation, and
  shell guards.
- **Single-generation model structure**: compaction selections and child reply summaries ride
  existing replies rather than adding separate summarization calls (except opt-in wait progress
  summaries for changed developers).
- **Minimal model-facing text**: guidance, tool descriptions, and results omit decoration.

User operation is documented in the [guides](../README.md#guides); contributor workflows live in
[Development](contributing/development.md); specs and contracts are listed in the
[documentation index](index.md).

## Non-goals

**Binding exclusions** (from scope constraints above):
- Replacing Codex's approval/permission flow, root agent runtime, or stock
  execution tools other than the removed patch tool and CLI.
- Direct execution mode or cross-product session resume with stock Codex.

**Current implementation exclusions** (not necessarily permanent):
- Relevance-filtered tool output, cross-session memory, interactive code editing, hosted
  benchmarking, binary file editing through source readers, or crash-atomic multi-file writes.

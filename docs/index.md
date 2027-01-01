# Documentation

- [README](../README.md): user overview, installation, and quick start.
- [Product requirements and design](product.md): binding outcomes, scope constraints, and
  [authority rules](product.md#intent-and-authority).
- [User guides](../README.md#guides) (`docs/guide/`): day-to-day operation.
- [Interactive answers](guide/sessions.md#interactive-answers) in saved sessions.
- [Contributing](../CONTRIBUTING.md) and [Development](contributing/development.md): builds,
  tests, diagnostics, and profiling.

All `SPEC.md` and `CONTRACT.md` files separate binding **Requirements** (or **Boundary contract**)
from **Current approach (replaceable)**. Internal helper libraries and app-wiring packages are
documented by their code and tests rather than standalone specs.

## Architecture decisions

- [ADR 0001: Client interaction parity](adr/0001-client-interaction-parity.md)
- [ADR 0002: Native evidence and validation](adr/0002-native-evidence-and-validation.md)
- [ADR 0003: WebUI ACP support via connector bridge](adr/0003-webui-acp-connector-bridge.md)
- [ADR 0004: Antigravity (agy) ACP customization for Mekugi philosophy](adr/0004-agy-acp-mekugi-codemode.md)
- [ADR 0005: Native Gemini Web backend](adr/0005-native-gemini-web-backend.md)
- [ADR 0006: Persistent guidance](adr/0006-persistent-guidance.md)
- [ADR 0007: Native waits](adr/0007-native-waits.md)

## Shared boundary contracts

- [Native agent coordination](contracts/coordination.md): delegation, preloads, waits, progress,
  side questions, and cross-session delivery.
- [Workspace composition](contracts/composition.md): Go workspace layout, descriptors, lifetimes,
  and import boundaries.
- [Edit evidence](contracts/change-evidence.md) covers the JavaScript filesystem subset,
  Live Diff, Git-indexed shell diffs, and what can be undone.
- [Record publication](contracts/record-publication.md): durability, retention, and cross-owner
  publication ordering.
- [Responses transport](contracts/responses-transport.md): HTTP/WebSocket admission, projection,
  and failure delivery.
- [Provider routing](contracts/provider-routing.md): native OpenAI and custom profile Responses
  routing.

## External and user-facing specs

- [Launch](../mekugi-tui/apps/mekugi/internal/launch/SPEC.md): CLI invocation, profiles, server lifecycle,
  and host wiring.
- [Headless client](../internal/headless/SPEC.md): noninteractive automation and JSONL
  output.
- [Session API](../mekugi-tui/apps/mekugi/internal/sessionapi/SPEC.md) and
  [wire contract](../mekugi-tui/apps/mekugi/internal/sessionapi/CONTRACT.md): server-owned runtime control,
  JSON-RPC/WebSocket protocol, and HTTP resources.
- [Connector](../internal/connector/SPEC.md): authenticated remote forwarding.
- [Terminal session](../mekugi-tui/apps/mekugi/internal/terminalsession/SPEC.md): interactive terminal UI.
- [Web UI](../mekugi-webui/SPEC.md) and
  [contract](../mekugi-webui/CONTRACT.md): browser client and asset host.
- [Codex backend](../mekugi-tui/backends/codex/SPEC.md): host execution authority, RPC transport, shell
  hooks, output deduplication, and rollout decoding.

## Feature modules

- [Activity](../mekugi-tui/modules/activity/SPEC.md)
- [Changehistory](../mekugi-tui/modules/changehistory/SPEC.md)
- [Conversation](../mekugi-tui/modules/conversation/SPEC.md)
- [Livepreview](../mekugi-tui/modules/livepreview/SPEC.md)
- [Notifications](../mekugi-tui/modules/notifications/SPEC.md)
- [Usage](../mekugi-tui/modules/usage/SPEC.md)

## Measurement and host evidence

- [Benchmarking](benchmarks.md): controlled comparisons and the Harbor Terminal-Bench integration.
- [Dated Codex checks](codex-router-e2e.md): dated host observations and verification limits.
- [Bug-fix property tests](testing/bug-property-tests.md): commit-by-commit traceability matrix mapping Mekugi fix history to deterministic property tests.
- [Implicit invariant verification](verification/implicit-invariants.md): Z3 SMT-LIB2 model analyses and empirically reproduced counterexamples.

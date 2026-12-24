# Workspace composition

## Requirements

Preserve [product outcomes and scope constraints](../product.md#user-requirements), stock execution,
bounded/batched reads, live diffs, and captured-change review. Structural rules are replaceable
means, not proof of better cost or quality.

## Boundary contract

- **Single Go module**: the terminal client and WebUI asset host share the
  repository root’s `go.mod` and ship together.
- **Import boundaries** (enforced by `just workspace-check`):
  - `contracts` imports no local implementation.
  - `libraries` imports no application, feature, or backend.
  - Backends import only contracts, libraries, and their own packages locally.
    Production code never imports `testsupport`.
  - Feature modules import only `contracts`, `libraries`, and public packages of sibling
    feature modules (never another module's root, `internal`, `codexbinding`,
    `terminalview`, or `presentation`). Only a feature's `codexbinding` imports
    `backends/codex/binding`.
  - Root `internal/` non-TUI packages (`internal/acpbridge`, `internal/connector`,
    `internal/controlapi`, `internal/headless`, `internal/persistence`) never import
    terminal libraries, feature terminal views, TUI application packages, or `mekugi-webui`.
  - Application `sessioncontrol`, `sessionpresentation`, and `sessionapi`
    never import terminal libraries, feature terminal views, or `terminalsession`. The
    Web UI asset host does not depend on Go application code. `sessionapi` does
    not depend on the asset host; `frontends` never depends on `launch` or
    `composition`.

## Current approach (replaceable)

- Each module under `mekugi-tui/modules/` documents its scope in `SPEC.md` and exposes
  presentation/terminal view packages directly to the TUI application.

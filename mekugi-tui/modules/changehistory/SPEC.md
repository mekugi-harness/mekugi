# Change history

## Requirements

- Passively capture observed edits from stock `apply_patch` and shell writes under durable short
  change IDs, supporting cross-agent review across each record's authored workspace.
- Across all `mchanges` read modes, attempt every independently selected ID.
  Keep readable results on stdout, including the readable portion of a range.
  Report unavailable IDs on stderr by target and exit nonzero if any read fails.
- Support surgical reversal (`revert`) and reapplication (`apply`) of selected captured edits
  (including path-scoped and `/rewind` reversals) without discarding unrelated or uncommitted work.
- Keep model-authored rewind scoped to the caller's own captured edits.

## Current approach (replaceable)

### Capture and storage

- Works with [Change evidence](../../../docs/contracts/change-evidence.md) and
  native session history to acquire bounded pre-edit baselines, reconcile
  endpoint differences (plus private Git workspace checkpoints), allocate stream-scoped IDs (e.g.
  `amber1`), and persist per-file chunked evidence before exposing IDs.
- Diagnostic VCS operations (e.g. `git checkout`/`merge`) are retained under `--history` only and
  excluded from authored counts, saved Diff, rewind, and child handoffs.

### `mchanges` command

```text
mchanges --list [ID[..ID] ...]
mchanges [--mine | ID[..ID] ...] [--summary|--history] [PATH ...]
mchanges revert|apply ID[..ID] ... [PATH ...]
```

- Bare `mchanges` / `--mine` selects the calling thread's IDs; explicit IDs/ranges (including
  abbreviated `amber1..3`) read across agents in the shared namespace without reading the live
  workspace. Default view outputs one composed patch; `--summary` outputs composed status/counts;
  `--history` outputs per-attempt inputs, host outcomes, and diagnostics. Incomplete, pending, or
  retired IDs remain explicit (never silently empty diffs), and `mchanges` returns complete output
  without `--max-tokens` pagination.
- `revert` (latest-first) and `apply` (capture-order) require explicit IDs and all dependencies,
  locate hunks via anchored context, three-way merge drifted regions (emitting git-style conflict
  markers rather than guessing), write in-memory results cleanly, and are themselves captured as new
  change records with an `undo:` hint.

### Saved review presentation

Saved Diff shows native captures, including explicit user shell edits.
Diagnostic VCS records do not contribute to authored totals.

- Saved Diff lists captured workspace files before requesting patch text. It
  loads the selected file's captures together so the net diff and caller
  filters use the same baseline. A patch too large to display affects only
  that file. Moves, empty-file operations, and incomplete evidence remain
  distinguishable from a confirmed net-empty edit.
- Activity requests receipts for completed command items, including compact
  summaries of external and temporary changes. Opening a captured file in
  command Details requests that operation's patch, even when a later command
  reverted it. Neither read depends on Saved Diff being open.
- See [Terminal UI](../../../docs/guide/terminal-ui.md#live-diff-pane) and
  [Agent tools](../../../docs/guide/agent-tools.md#wrapped-session-helpers).

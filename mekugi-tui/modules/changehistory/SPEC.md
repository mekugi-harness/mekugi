# Change history

## Requirements

- Review retained change IDs across agents and their working directories.
- Across all `mchanges` read modes, attempt every independently selected ID.
  Keep readable results on stdout, including the readable portion of a range.
  Report unavailable IDs on stderr by target and exit nonzero if any read fails.
- Support surgical reversal (`revert`) and reapplication (`apply`) of selected captured edits
  (including path-scoped and `/rewind` reversals) without discarding unrelated or uncommitted work.
- Keep model-authored rewind scoped to the caller's own captured edits.

## Current approach (replaceable)

### Retained evidence

- `mchanges` reads immutable evidence from explicit fs operations,
  qualifying agent shell runs and `mchanges revert` or `apply`. See the
  [edit evidence contract](../../../docs/contracts/change-evidence.md).
- Old observer IDs are skipped without renumbering other records.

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
  locate hunks via anchored context, and reject conflicts without inserting
  conflict markers. Successful operations record their own reversal evidence.

### Saved review presentation

- Saved Diff starts with the latest turn containing edits. Review earlier
  turns independently or switch to the cumulative view. Apply turn scope
  before composing files or filtering by caller.
- Saved Diff lists captured files from every scope before requesting patch text.
  It loads the selected file's captures together so the net diff and caller
  filters use the same baseline. Visible file rows show net counts for that
  filter independently of which patch is open. A patch too large to display
  affects only that file. Moves, empty-file operations, and incomplete evidence remain
  distinguishable from a confirmed net-empty edit.
- Activity requests receipts for completed edits and commands. Workspace,
  external, and temporary paths use the same presentation. Opening a
  captured file in Details requests that operation's patch, even when a
  later edit reverted it. Neither read depends on Saved Diff being open.
- See [Terminal UI](../../../docs/guide/terminal-ui.md#live-diff-pane) and
  [Agent tools](../../../docs/guide/agent-tools.md#wrapped-session-helpers).

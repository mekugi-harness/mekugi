# Live preview

## Requirements

- For the [fs producer](../../../docs/contracts/change-evidence.md#live-diff-during-generation),
  stream diffs of in-memory replay targets as model output arrives. A
  completed diff is not a substitute. Opaque writes remain valid.
- Allow preview content to scroll while keeping file headers accessible.
- Previews are display-only. Replay cannot invoke live tools, change the
  workspace, allocate change IDs or establish durable evidence.

## Current approach (replaceable)

- The runtime publishes cumulative replay hunks for each generating JS
  call. An empty update withdraws the draft. Neither client reads the
  working file to fill in missing preview content.
- Collapse large deletion blocks to a hidden-line marker while following
  additions. Wait 300 ms before revealing each call. On explicit completion,
  hold only files already visible for that call for 1.5 seconds. Withdrawing a
  draft or hiding Live Diff clears its card immediately.
- Main shows attributed previews for its session family; a selected child
  shows its own. Preview state is bounded and local to the attachment, not
  persisted on resume or shown in replay. Use `/live` to toggle visibility.

# Live preview

## Requirements

- Show provisional diffs when native patch input supplies hunks.
- For the [proposed fs producer](../../../docs/contracts/change-evidence.md#live-diff-during-generation),
  stream diffs of in-memory replay targets as model output arrives. A
  completed diff is not a substitute. Opaque writes remain valid.
- Allow preview content to scroll while keeping file headers accessible.
- Previews are display-only. Replay cannot invoke live tools, change the
  workspace, allocate change IDs or establish durable evidence.

## Current approach (replaceable)

- Render patch updates from the runtime. A direct patch can stream as its
  arguments arrive. A patch called from JavaScript appears when the tool
  runs. Do not predict file writes from JavaScript or shell source, or read
  the working file to fill in missing preview content.
- Collapse large deletion blocks to a hidden-line marker while following
  additions. Withdraw a completed patch with no displayable hunks and hold
  completed cards for 1.5 seconds before returning to the transcript.
- Main shows attributed previews for its session family; a selected child
  shows its own. Preview state is bounded and local to the attachment, not
  persisted on resume or shown in replay. Use `/live` to toggle visibility.

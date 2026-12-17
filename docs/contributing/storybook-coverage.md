# Mekugi Storybook coverage

The catalog is for reviewing visible states and comparing renderers. It is not a
replacement for terminal snapshots, browser acceptance, or a connected session.
A photo of the terminal alone is not a terminal story: the gallery replays
the Go renderer's validated rows with the original grid.

## Review by capability

| Current standalone capability | WebUI review | TUI review |
| --- | --- | --- |
| New thread, draft and shell mode | Workspace / New thread; Client comparison / Shell composer | Same three shell/draft states; Session and shell; Native palette |
| Model, effort, tier, workspace and preferences | Conversation / Model settings; Workspace / Settings | Session and shell; model controls and narrow/status variants |
| Fleet, pairing, cached or unavailable machines, quick switcher | Coverage / Machine workbench; Saved machine settings; Workspace / Sidebar | WebUI fleet integration is browser-only; native reconnect and resume have their own terminal states |
| Approvals, hook review, questions and answer availability | Coverage / Approvals and questions; Client comparison / Approvals and questions | Shared command, guard and file requests, async and blocking question panels; Conversation input and Session and shell |
| Composer roles, files, presets, skills and command completion | Coverage / Thread composer; Composer presets; Attached images | Session and shell; Conversation input; activity media and completion variants |
| Thread queue, active processes, side-answer and input recovery | Coverage / Thread docks | Session and shell; transcript and agent activity |
| Thread history, running and retained activity, agent handoff | Coverage / Conversation history; Conversation / Transcript and Prompt | Transcript and agent activity; rendering, live, restored and detail variants |
| Agent roster, usage, feature counters and edit totals | Coverage / Agent roster; Session metrics; Client comparison / Session review | Shared family edit totals; Transcript and agent activity and Session and shell |
| File and command details, reasoning and source previews | Coverage / Item and file details; Client comparison / Session review | Shared file change receipt; Session and shell, Transcript and agent activity |
| Saved Diff, per-file view and the active Live Diff lifecycle | Coverage / Saved changes; Coverage / Live edits | Saved changes; Live preview; Diff styling |
| Terminal text layout, cell styles and terminal-specific navigation | Not a browser product state | Terminal text and layout; Diff styling; Native palette |

The terminal gallery includes every baseline declared by the current checkout,
not just the hand-picked pairs. Choose a named fixture in Canvas or with its
story arg. Terminal-facing regions are read-only; do keyboard, resize,
interrupt, shell, and clipboard behavior checks in the interactive terminal
preview or maintained integration tests. Shared stories use the same data in
the two clients, not the same pixel geometry. Groups and tags describe which
client a review case shows, rather than claiming that every underlying
capability is exclusive.

## Boundaries

- The standalone catalog excludes stack #235's structured UI, ledger pairings,
  chart authoring and changed rewind presentation until verified landing.
- Frontend local state, visibility and supported variants are reviewable. Live
  connector authentication, native provider activity, the actual OS file
  picker, and destructive confirm effects require the normal consuming runtime
  or their existing integration fixture. Synthetic stories never make those
  operations real.
- Shared low-level WebUI primitives are reviewed in their reachable product
  conditions instead of building duplicate stories for every implementation
  fragment. The terminal gallery includes mechanical variations because they
  are selectable review inputs, not additional expected baselines.

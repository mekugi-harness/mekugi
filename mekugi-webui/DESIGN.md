# Web UI design

Visual and interaction rules for the browser UI (`mekugi-webui/app`).
[SPEC.md](SPEC.md) owns required behavior; these rules are replaceable presentation design.

## Components and tokens

- Build from the locally owned shadcn-svelte primitives (`app/src/lib/ui/`) and Mekugi/AI Elements
  compositions; Session API publications and semantic controls remain the source of data and
  actions.
- Give the conversation one flat reading surface. Use IBM Plex Sans for UI and prose,
  JetBrains Mono for commands and code. Reserve color for state, links, and actions, not
  heading levels. Keep one floating composer, quiet neutral surfaces, and 44px phone targets.
  The reading canvas is ink-dark or near-white. Set navigation and the open inspector
  apart with a graphite or paper ground. Lift the composer and opaque menus above the
  canvas, not whole messages or lists. Apply the same hierarchy to alternate palettes.
  Place hairlines at structural divisions and inside inputs, code, and diff wells, not around
  every group. Overlays can use elevation; selected navigation rows use a tonal change.
- Support keyboard-first desktop navigation: `Cmd/Ctrl+K` opens the Quick Switcher across machines,
  threads, and actions; `Cmd/Ctrl+\` toggles the sidebar; `Cmd/Ctrl+.` toggles the right workbench
  panel.
- Reuse shared recipes in `ui/styles.ts`: callers add layout only and never override recipe
  properties. Add a recipe when two places share a new look.
- Use semantic tokens in `app/src/app.css` for both light and dark palettes; never hardcode hex
  values in components. Keep `ui-muted`/`ui-accent` distinct from muted text and violet accent ink,
  and give destructive hover fills readable ink.
- **Tailwind gotcha**: use literal class names only (never assemble classes with string operations).
- Page chrome uses icon buttons, chips, or segments. Native inputs belong in dialogs/forms
  wrapped in `Field`. Keep one glyph per meaning.

## Layout, space, and alignment

- Keep the 17rem desktop rail stable: group Search and Hide sidebar beside the
  Mekugi wordmark, with a separate New thread action below and ahead of the list.
  Put machines and Settings at the foot. Keep the selected machine
  unmistakable, even in a long fleet. Keep thread titles in focus on a separate line.
  Show the project icon and name above it, time since the last update at the far edge,
  and the machine below. Disambiguate equal workspace names with their path suffix.
  Hide unavailable update times rather than substituting thread creation.
  Use quiet section labels and compact thread rows, a tonal fill for selection,
  and trailing status indicators only when they carry information.
  Let the narrow drawer return focus on dismissal.
- The single session header pairs a quiet machine target with a stronger thread title,
  including while the sidebar is hidden. Keep Agents and Changes directly accessible.
  Reopen selected Details from the header or, on phones, Session details. Don't mount
  an inspector by default. Budget the dock against the available pane *before* it
  opens: leave at least 528px for reading and 400px for file inspection or use a sheet.
- Reserve no space for hidden content; conditional padding applies only when rendered.
- **Svelte `:empty` gotcha**: `:empty` fails on Svelte whitespace/comment nodes; hide empty rows
  with `not-has-[>:first-child>*]:hidden` or `{#if}`.
- Place icon-only Copy and Details controls after the reply or beside the item
  they act on. Revealing an action must not shift the text. Keep failures beside the action that failed.
- Shared grid/subgrid columns span empty neighbors; elide leading path segments via `Path` while
  keeping full text selectable/copyable.
- Size toolbar breakpoints from measured widths (desktop tools fit one row with side panel open;
  phone keeps Stop/Send on the tools row). Center-align mixed-height wrapping flex rows.
- Scroll the region that grows (card bodies scroll under pinned headers; never scroll multiple cards
  together).
- Center the transcript and composer on one 48.75rem maximum-width rail, with 1.5rem insets
  (1rem on phones). Grow type, controls and rails together as CSS space allows,
  guarding the text measure. Phone layout and browser text/zoom settings still
  apply; never use physical screen resolution or DPR as a size input. Do not reserve empty timestamp or action columns. Clock visibility
  follows the display preference; preserve keyboard and touch access to row actions.
- Keep assistant replies unboxed and user prompts distinguishable. Set prose at
  1rem with 1.5625 line height; use weight and spacing for headings. Disclose routine completed work without
  obscuring running tasks, failures, file edits or requests for input. Preserve reading
  position while inspecting details.
- Place the draft above one row of tools. Show machine and workspace above the first message. Group attachments,
  presets and shell entry under +. Keep model and effort in reach; Stop and Send stay separate, and shell mode identifies the execution machine.
- Use one global Settings destination for appearance, conversation defaults and machine
  management. Keep thread-specific commands in the session and operational controls
  by their target; opening preferences must not change the active connection or draft.

## Type, focus, dialogs, and content

- Match sibling text size/weight in a row; use the same model panel for starting and
  continuing a thread. Show the model list beside reasoning, stacked on a phone;
  offer Standard/Fast only where a supported thread tier can be changed.
  For icon buttons, give icon-only controls tooltips and accessible names. Render agent names
  through `AgentName` (`quiet` in secondary text) and empty states in muted ink.
- Keyboard navigation shows one thin neutral outline on the active control.
  Clicking, tapping or dismissing a pointer-opened dialog leaves no outline.
  Keep focus on the trigger after dismissal. Temporary hand-off rows drop
  `tabindex` on blur. Self-focused dialogs show no outline.
- Panel tabs are underlined text tabs (even when alone); segments are for in-content toggles.
  Dialogs use `Field`, quiet Cancel first, primary submit, `danger` for destructive confirms, and
  `Alert` (not warning `Notice`) for failures; phone dialogs are safe-area bottom sheets.
- Metrics dialogs use compact tabular-numeral tables with pinned view/exchange navigation, preserving
  zero values, units, and paths.
- Show reader-facing text, not raw wire diagnostics; only image paths get image preview boxes.

## Refresh, loading, and themes

- **Keep shown content until its replacement arrives**: refresh, reconnect, or navigation never
  flashes back to a skeleton, empty list, or Ended. Keep roster and family navigation mounted across
  thread navigation.
- Discard superseded reads silently; show only current failures. Key reads by source identity
  (attachment, revision, index), not wrapper objects.
- Loading/busy states take no in-flow row; preserve reading anchor and focus as content arrives.
- Verify at least 4.5:1 text contrast in both palettes, including syntax on
  tinted diff rows. CSS sets dark ground before script runs to prevent light
  flash.

## Rendered verification

Use the [native browser fixtures](../docs/contributing/development.md#build-and-test)
and compare golden renders across affected viewports (desktop 1280px, tablet,
phone 390px), light and dark palettes, and realistic long content. Measure
geometry with `getBoundingClientRect` and verify delayed refreshes retain old
content. Check session metrics and responsive Features independently of file
Details. Verify affected controls, attached-input recovery, and native
continuation separately from appearance. Where no fixture exercises an
affected surface, check it directly in the browser and report the missing
automated coverage.

`just test-browser-renders` compares the built application's output against
`testdata/browser/*.txt`. The session fixture captures Metrics and the
Features accessibility tree and checks geometry on all six viewport/palette
pairs. To update the checked-in browser baselines after building the assets:

```sh
MEKUGI_TEST_WEBUI_BROWSER=1 just update-ui-snapshots ./mekugi-webui \
  '^TestBrowser(AsyncQuestions|SessionRenderMatrix)$'
```

Review the baseline diff and the affected states in the browser before
accepting an update.

# Web UI guidance

Durable invariants and gotchas for `mekugi-webui/app` (Svelte 5 + Tailwind v4).
[SPEC.md](SPEC.md) owns required behavior.

## Styling & component gotchas

- **Tailwind palette stripped**: `app/src/app.css` sets `--color-*: initial` inside
  `@theme inline`, so default Tailwind color utilities (`bg-sky-400`, `bg-emerald-400`,
  `ring-*`, etc.) compile to nothing and leave rings falling back to `currentColor`. Use
  semantic tokens from `app.css` or explicit scoped CSS classes.
- **Literal Tailwind classes only**: never assemble class names via string interpolation.
- **Reuse shared recipes**: compose from `app/src/lib/ui/` and `ui/styles.ts`; callers add
  layout only and do not override recipe properties.
- **Svelte `:empty` gotcha**: `:empty` fails on Svelte comment/whitespace nodes; hide empty
  containers with `not-has-[>:first-child>*]:hidden` or `{#if}`.
- **Dialog & Storybook gotcha**: `Dialog` defaults to `520px` width and applies
  `wrap-anywhere`. Pass `wide` (`720px`) for multi-column layouts, reset
  `overflow-wrap: normal` on labels that must not break mid-word, and wrap dialog Storybook
  fixtures in the real `<Dialog>` component instead of a custom `max-w-*` `div`.

## Interaction, refresh & theme invariants

- **No flash on refresh**: keep shown content mounted until its replacement arrives; never
  flash back to a skeleton, empty list, or `Ended` on refresh, reconnect, or navigation.
- **Stale reads**: discard superseded reads silently, show only current failures, and key
  reads by source identity (attachment, revision, index) rather than wrapper objects.
- **Focus & contrast**: maintain >= 4.5:1 text contrast in both light and dark palettes;
  return focus to the trigger after dialog dismissal; pointer-opened dialogs leave no focus
  outline. Use `Field` for dialog inputs and `Alert` (not warning `Notice`) for failures.

## Verification

- Type/Svelte check: `just webui-check` (or `bun run check` inside `mekugi-webui/app`).
- Browser render baselines: `just test-browser-renders` compares built assets against
  `testdata/browser/*.txt` across desktop/tablet/phone viewports and light/dark palettes.
  Update baselines after reviewing diffs:

  ```sh
  MEKUGI_TEST_WEBUI_BROWSER=1 just update-ui-snapshots ./mekugi-webui \
    '^TestBrowser(AsyncQuestions|SessionRenderMatrix)$'
  ```

- Dictation review: from `app/`, run `bun run build:storybook` then
  `bun scripts/preview-composer.mjs <dir>`. Inspect the full 2× composers
  at desktop and phone widths in both themes, not just the waveform.
- Storybook visual review: `just webui-story-visuals update <dir> --with-gallery`
  refreshes `test/storybook-visuals.json` and stale `docs/assets/gallery/` shots in one
  Storybook build (`pre-commit` also auto-updates and stages them on normal commits; set
  `MEKUGI_PRECOMMIT_AUTO_UPDATE=0` to block instead).

# Host acceptance

`codex_e2e`-tagged fixtures exercise `mekugi-app-server` and installed Codex
against local mock providers with fake credentials and isolated configuration.

Run `just build-native` to stage the runtime and its companions in `bin/native`.
Separate stock-CLI fixtures need `codex` on `PATH`, but `test-host` does not.
If you run compaction fixtures with raw `go test`, set `MEKUGI_E2E_MODEL`
yourself.

## Running fixtures

Run the focused host suite against the managed runtime. It
checks terminal resume, pickers, steering and queues, approval denial,
side questions, one-off execution, and manual titles. Managed-runtime cases
also exercise native `mrun` with piped input, `wait_for` with background
commands, steering a reminder after registration, nested shell edits
captured on command exit, and execution through a user hook,
workspace relocation, Dash, and both restricted Linux sandbox modes.

```sh
PATH="$PWD/bin/native:$PATH" just test-host
```

Check the native approval protocol separately:

```sh
just test-native --test-filter suite::v2::shell_guard
```

To hold an answer mid-heading, edit the same slider in the terminal and
browser, then finish the calculation and check focus and state, stage
the runtime and run `just webui` first. This fixture uses a gated local
provider. It attaches the browser while the heading is incomplete.

```sh
PATH="$PWD/bin/native:$PATH" MEKUGI_TEST_WEBUI_BROWSER=1 \
  just test ./mekugi-tui/apps/mekugi/internal/launch \
    -run '^TestProgressiveAnswerThroughNativeBrowser$' -tags=codex_e2e
```

The Storybook **Visualizations** group includes Progressive answers
(Step through), Mathematics and Async question. In Step through, change
the slider before advancing to the calculation. Both the chart and the
formula should reflect your edit.

Compile all tagged launch fixtures (`mekugi-tui/apps/mekugi/internal/launch/*_codex_e2e_test.go`) without
running them:

```sh
just test ./mekugi-tui/apps/mekugi/internal/launch \
  -run '^$' -tags=codex_e2e
```

Report skips (such as Linux-only sandbox checks) as missing coverage. These local-mock fixtures do
not establish live-provider behavior; see [live Codex checks](testing-live-codex.md).

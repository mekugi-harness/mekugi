# Live Codex requests

Run commands from the repository root using the [build and test](development.md#build-and-test) runner.

`just test` defaults `MEKUGI_E2E_MODEL` to `gpt-6-luna` for real Codex provider
requests. Set it in the environment to choose another model. Raw `go test`
requires a nonblank value before it can start Codex. The `e2e` build tag enables
`TestCodexMekugiGrammarE2E` (file-edit acceptance) and `TestCodexCacheAffinityE2E`
(request identity and cache-affinity observations). Both use the installed Codex and forward
requests to the live OpenAI Codex endpoint using its authentication.

`TestCompactReloadLiveOpenAI` requires both `codex_e2e` and `e2e`. It drives
terminal `/compact` with the built-in OpenAI provider and real authentication,
covering summary-free reset after completed work and ordinary model-directed
file and skill reads on live continuation. Run it with:

```sh
just test ./mekugi-tui/apps/mekugi/internal/launch \
  -run '^TestCompactReloadLiveOpenAI$' -tags=codex_e2e,e2e -count=1
```

`TestSideCacheEligibilityLiveOpenAI` also requires both tags. It warms Main, then checks
that the first `/btw` and `/oneoff` requests preserve the prepared prefix and
report cached input. Each command runs with Main-first and fork-first continuations,
checking each branch's prepared prefix, native thread identity, separate history and
cached input. Provider cache availability can still cause a miss despite an identical
prefix. Run it with:

```sh
just test ./mekugi-tui/apps/mekugi/internal/launch \
  -run '^TestSideCacheEligibilityLiveOpenAI$' -tags=codex_e2e,e2e -count=1 -v
```

`TestRewindCacheEligibilityLiveOpenAI` uses both tags and checks the first request
after terminal `/rewind` against a warmed retained prefix. It verifies same native
thread and provider affinity, retained/excluded history, prepared fields and
cached input. Confirmed same-workspace rewind preserves the immutable environment
snapshot while the native context/history revision still advances. Later resets
and workspace changes refresh independently. Provider cache availability can
still cause this opt-in check to fail despite an identical prefix.

```sh
just test ./mekugi-tui/apps/mekugi/internal/launch \
  -run '^TestRewindCacheEligibilityLiveOpenAI$' -tags=codex_e2e,e2e -count=1 -v
```

To compare interactive answers, stage the native runtime in `bin/native`
and run `just webui`. Use a fresh, empty directory per model:

```sh
PATH="$PWD/bin/native:$PATH" MEKUGI_TEST_WEBUI_BROWSER=1 \
  MEKUGI_E2E_MODEL=gpt-6-luna \
  MEKUGI_INTELLIGENT_UI_DIR="$PWD/bin/proof/luna" \
  just test ./mekugi-tui/apps/mekugi/internal/launch \
    -run '^TestIntelligentUILiveOpenAI$' -tags=codex_e2e,e2e -count=1 -v
```

`TestIntelligentUILiveOpenAI` sends one CI regression example, attaches the
browser to the terminal's thread and checks the inference trace. It saves
both screens before and after moving the threshold from 10% to 15%.
Both tables must show name, before, after and percent change in order.
Inspect the count and chart: Build and Tests should narrow to Build.
Check for private material before sharing the screenshots.

The scheduled GC check uses a temporary managed daemon. The model
receives a baseline and a future GC time, then chooses how to follow up.
The test verifies a native wake-up receipt without waiting for the GC.
Put the checkout's staged runtime first on `PATH`:

```sh
just build-native --profile dev-small
PATH="$PWD/bin/native:$PATH" just test \
  ./mekugi-tui/apps/mekugi/internal/launch -tags=codex_e2e,e2e \
  -run '^TestScheduledGCWakeupLiveOpenAI$' -count=1 -v
```

To test recovery through the terminal, stage the runtime as above. The
first `exec` must send the full broken script. The fixture gives no
recovery syntax or ID to the model. It checks the native inference trace
for the actual failure, a smaller edit using the offered ID and the
repaired script's output.

```sh
PATH="$PWD/bin/native:$PATH" MEKUGI_E2E_MODEL=gpt-6.2-sol \
  just test ./mekugi-tui/apps/mekugi/internal/launch \
  -run '^TestExecRecoveryLiveOpenAI$' -tags=codex_e2e,e2e -count=1 -v
```

Compile these fixtures without making live requests:

```sh
just test ./mekugi-tui/apps/mekugi/internal/launch \
  -run '^$' -tags=codex_e2e,e2e
```

Report real-provider coverage separately; use an isolated workspace and temporary build outside
the repository, never an installation build.

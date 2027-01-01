# Development

Build, test, diagnose, and profile Mekugi. Run checkout commands from the repository root.
See [Contributing](../../CONTRIBUTING.md) for the contributor entry point.

## Build and test

From a checkout with [source prerequisites](../../README.md#build-from-source):

```sh
just build
just test
just lint
just docs-check
```

For a fast path-scoped verification loop in feature branches or worktrees, run
`just affected` (defaults to diffing `origin/main...HEAD` plus uncommitted
changes; pass a base ref or `--dry-run` to inspect planned commands). It runs
`just webui-check`, scoped `just test`, and scoped `just test-rust` (or
`just test-native` on workspace-level Rust changes) only for touched areas, and
skips Rust builds when `codex-rs/` is untouched. Recipe and test-runner
changes also select their own tests.

After staging snapshot companions, run `just affected <base>` again against
the base **before** the production change. It checks without updating Insta
snapshots. Linux CI uses the same
[contract map](../../scripts/affected.py) on the final event diff. Prompt,
tool and world-state edits select first-request guidance, ordered annotations
and context resets. Protocol and request processor changes select RPC tests.
Files inherit every matching owner. For example, a new file inside
`core/src/session/` gets the request tests without a list edit.

Before selection, CI and native `just affected` runs compare Cargo workspace
members and test targets, Git paths and registered runtime suites against
the contract map and [remaining inventory](../../scripts/native-coverage.json).
Run `python3 scripts/affected.py --check-coverage` to check without building.
The pre-commit hook checks the staged tree when native modules, tests,
Cargo manifests or coverage rules change. Stage the classification with
the code it covers. An unstaged fix does not satisfy the check.

- For a new crate, add a key to `other_modules`. List its top-level `src`
  modules there unless they have their own contract. Use the module name
  for both `foo.rs` and `foo/`. Add ordinary crate targets to `package_tests`.
- For a new producer, add its owner to the matching contract and cover
  a producer-only edit in [the selector tests](../../scripts/test_affected.py).
- Classify runtime targets and registered modules as supported contract
  tests or explicitly leave them outside the weekly selection in `retained`.
  The latter still get their normal local checks. Remove obsolete entries.

For imports or to reproduce the weekly offline check, run from the root:

```bash
contracts=$(python3 scripts/affected.py --native-contracts all)
read -ra selectors <<< "${contracts:?no native contracts selected}"
INSTA_UPDATE=no just test-native "${selectors[@]}"
```

Run `just formal-check` with Bash 4+ and Z3 on your path, or set `Z3_BIN`
to the solver executable. Both `just affected` and the pre-commit hook
select it for changes under `formal/`, `codex-rs/shell-guard/`,
`codex-rs/change-history/` or to either question reply validator
(`mekugi-tui/backends/codex/binding/conversation_questions.go` and
`mekugi-webui/app/src/lib/questions.ts`). The hook checks the staged
tree. Linux amd64 CI runs it on full builds and the WebUI job runs it
on browser-only changes to that validator.

The [invariants](../verification/implicit-invariants.md) are handwritten
models. Update the models and their registered outcomes in
`formal/invariants/run_all.sh` together. Five expected `sat` witnesses
reproduce counterexamples in the models. Keep testing the implementation
separately.

Recipes suppress command echoes and compact passing Go, WebUI, and Rust
output by default while streaming full failure diagnostics without RTK filtering.
Lint keeps native diagnostics and exit status. Set `RTK=` for native tool output.

On failure, compact `just test` prints a focused command for each package
with recognizable failing tests. It selects the top-level tests, including
all their subtests, and bypasses the test cache. Keep any required flags
and environment from the original run. Add `-v` to check which tests ran.
Build errors and crashes without named failures may have no command.

`just webui` builds the pinned Svelte application for embedding.
`just build-binaries` and the release workflow include it. Plain `just build`
builds and checks the Go workspace.
Browser build and check recipes use **Bun 1.4.4+** on `PATH` to install pinned
dependencies from `bun.lock` and run package scripts.
`just webui-check` runs browser binding tests, `bun check` for TypeScript,
`svelte-check` for Svelte script/template and CSS diagnostics, lint and formatting
checks. To run one file, use `bun test ./src/lib/theme.test.mjs` from
`mekugi-webui/app/`.
`just webui-fmt` formats the browser sources with `bun fmt`, using the existing
`.oxfmtrc.json` configuration. The assets host returns 503 until assets are built.

Story tests (`just webui-story-check`) and browser acceptance both use
the Playwright package pinned in `mekugi-webui/app`. Run `just webui` first.
If its Chromium is missing, run the following from the repository root.

```bash
mekugi-webui/app/node_modules/.bin/playwright install chromium --no-shell
```

In `mekugi-webui/app/`, run `bun run storybook` after `bun install --frozen-lockfile`.
Open [Storybook](http://localhost:6006/) to edit synthetic states with Controls
or change theme, palette and viewport. The development server exposes the
Storybook MCP addon at `/mcp`. Keep this server private. Use `bun run test`
for both unit and story tests, `bun run test:stories` for stories alone, and
`bun run build:storybook` for a standalone catalog outside the app bundle.

Client-comparison stories pair the ordinary WebUI component with a read-only
frame from the Go terminal renderer. Story Controls select a shared fixture
state; editing the browser draft does not edit the terminal frame. The
`paired`, `webui-only`, and `tui-only` tags distinguish the review surfaces.
The terminal frames are derived assets, not additional accepted baselines.

The pre-commit hook evaluates staged files, including partially staged
changes. On renderer inputs or terminal Storybook assets it runs
`just terminal-story-frames`, which rerenders the accepted terminal snapshots,
exports the shell frames and gallery catalog, and compares the generated bytes.
It does not replace the terminal text snapshots. When derived terminal story
assets, WebUI visual baselines, or README gallery screenshots are stale on a
normal commit (and have no unstaged edits), the hook auto-updates them from the
staged tree in a single Storybook build, stages the updated baseline files into
the commit, and prints the updated paths and review PNG directory.
Set `MEKUGI_PRECOMMIT_AUTO_UPDATE=0` to block instead;
pathspec commits
(`git commit -- <paths>`) always block rather than mutating the temporary index.
To review and refresh the exported terminal files manually:

```sh
just terminal-story-frames update
git diff -- mekugi-webui/app/stories/terminal
```

Authored WebUI and paired stories have review captures for desktop dark
(1280×800) and phone light (390×844). The hook checks the staged input hashes
(CI also runs full `just webui-story-visuals check` against compiled Storybook
index and stylesheet bytes). It requires a capture entry for each authored
story at both sizes, but it does not compare browser pixels. The separate
`just webui-story-check` runs the play interactions. Unrelated commits run
neither Storybook gate.

To check for screenshot drift, pass an empty output directory to `check`.
This forces fresh renders and compares their exact PNG hashes to the record
without updating it. Use the recorded Chromium version. List story IDs after
the directory to limit captures, or omit them to render every story.

For exact comparisons, use Linux with the locked WebUI dependencies.
The capture browser uses `.storybook/fonts.conf` for grayscale text and
DejaVu fallbacks. Storybook loads the same terminal symbols on macOS,
but native font smoothing differs. Compare layout there, not PNG bytes.

```sh
just webui-story-visuals check /tmp/recheck \
  workspace-settings--add-machine composer-dictation--finishing
```

To refresh the review record (and any stale README gallery screenshots in the
same Storybook build) after installing the pinned WebUI dependencies and
Playwright's Chromium:

```sh
just webui-story-visuals update /path/to/review-screenshots --with-gallery
git diff -- mekugi-webui/app/test/storybook-visuals.json docs/assets/gallery/manifest.json
```

Use an empty review directory so older PNGs cannot obscure the changes.
Review the emitted PNGs before staging the record. The update builds
Storybook and captures both sizes for new stories and stories whose Vite
imports changed. Editing one story file refreshes all its examples.
Changes to shared styles, the preview, renderer, browser version or build
configuration refresh every story. Unchanged stories keep their reviewed
hashes. Even when no PNGs change, stage the updated source record.

If a linked worktree inherits an absolute hooks path from an older checkout,
use this worktree's hooks on the actual commit until that checkout is updated:

```sh
git -c core.hooksPath="$PWD/.githooks" commit -m "Describe the change"
```

For a one-time check without committing, replace `commit -m ...` with
`hook run pre-commit`. This does not change Git's saved hooks path.

See the [scope map](storybook-coverage.md) for paired and client-specific
coverage and the [terminal preview](#preview-the-terminal-ui) for interactive
terminal behavior.

Both browser checks build the WebUI automatically. They require Playwright
with Chromium. On Linux, the browser installer accepts `--with-deps` if
system browser libraries are missing.

- `just test-browser-renders` checks renders without a native runtime.
- `just test-browser` also checks browser and terminal behavior. It stages
  the checkout's `dev-small` native runtime in `bin/native` and prepends it
  to `PATH`. Set `MEKUGI_NATIVE_RUNTIME_DIR` to use a pre-staged runtime.

Release CI reuses the browser assets it built for the packaged binary.

Both recipes require a top-level `PASS` from every selected test, rejecting
skips and unmatched selectors even when Go exits successfully.
Render checks use a
scripted peer. Native-runtime checks use local mock providers for
Details/Reference, queued input and permissions, async answers, and shell
approval across clients. These checks do not replace live-provider or
deployed TLS checks.

Run Go commands from the repository root, for example `go list ./...`.
`just build-binaries` stages the client and native runtime in `bin/`.
See [package boundaries](../contracts/composition.md).

Interpreter and query fixtures use Node.js/ripgrep; lint needs `golangci-lint`/`deadcode` and installs neither.
Pass package paths and `go test` flags to focus tests. Use `./...` to
include all workspace packages when passing flags; `-count=1` bypasses caching.

```sh
# Saved Diff: presentation, rendering and shared diff primitives
just test ./mekugi-tui/modules/changehistory/presentation \
  ./mekugi-tui/modules/changehistory/terminalview \
  ./mekugi-tui/libraries/diffrender
# Live preview: provisional projection, streaming and rendering
just test ./mekugi-tui/modules/livepreview/...
```

Launch retains host/session integration checks. Run its affected tests when
changing those boundaries. Focused tests do not replace the snapshot gate.
Go builds use `-trimpath` to reuse cached packages across worktrees and staged
checks; use raw Go commands when you need absolute source paths.
Use `just test-host` for the focused runtime checks with local mock providers;
see [host acceptance](testing-host.md).
`just test-ui-snapshots` checks fixtures; review before updating. See
[snapshot procedures](testing-snapshots.md).
Enable the repository's Git hooks from the main checkout once per clone:

```sh
git config --local core.hooksPath "$(git rev-parse --show-toplevel)/.githooks"
```

When Git checks out a new linked worktree, the hook seeds it with a copy of the main
checkout's Graphify output, if present. This is a snapshot, not a refresh, and it
does not replace existing output.

Run `just check` with Python 3.11+ after importing upstream Codex changes
or rebasing. The pre-commit hook checks the staged tree for additions under
`codex-rs`, `sdk` or `codex-cli` and edits to the workspace manifest, tool or
protocol sources, checker or policy. Linux CI checks before reusing a
validated tree and on tag and manual builds.

[The policy](../../scripts/pruned-surfaces.toml) lists retired paths, Cargo
members, tools and protocol methods. Keep it current when pruning upstream
features. The check looks for literal declarations and known registrations
in Rust source. It skips test files and allows compatibility data. Review
new registration forms, computed names and changes to the source locations
during imports. Keep running native router and protocol tests.

When documentation changes are staged, the gate checks local link targets and Markdown
heading anchors across the staged documentation. It excludes dependency, build and
test-fixture directories. Run `just docs-check` to check the working tree.
The gate checks affected UI snapshots against the staged source in a temporary checkout.
Go source changes select snapshot packages through transitive imports, including test and
platform-tagged imports. Snapshot baseline changes select their owning package; shared
renderer changes still check downstream rendering consumers. Other inputs, including build
configuration and resources without known ownership, retain the full snapshot gate.
It skips commits made while a rebase is in progress, including amended or reworded steps, so
run `just docs-check` on the rebased tip when documentation changed, and
`just test-ui-snapshots` when UI sources changed.
The absolute hook path also applies the gate to this clone's other worktrees. To test changes
to the hook in another worktree, use `git -c core.hooksPath="$PWD/.githooks" commit` there;
this selects that worktree's hook without changing the clone's configuration.
Checkouts predating the Just migration need their own checkout's hook.
Unstaged fixes cannot hide stale staged fixtures. A mismatch blocks the commit and
prints its diff. Review and update the affected baselines, then stage them with the
source change. The existing Linux CI suite also checks all UI snapshots.
The [release workflow](../../.github/workflows/release.yml) packages Linux/macOS; tags publish assets.

## Preview the terminal UI

Build the native runtime with `just build-native`, then run
`just preview-native-ui` in a terminal. The preview runs real Mekugi against a
scripted local provider. It needs no credentials and calls no live model. Its
workspace and session data are discarded when it exits.

- Submit `demo` to watch an edit to `pane.txt` and an agent review. Use
  **Ctrl+B, 2** to open Diff. Use **Ctrl+B, 3** to open Agents, then `a`
  to read the reviewer's transcript.
- Submit `questions` and choose **Customers** or **Internal team** in the
  audience picker. Then answer the scope question in its picker. Use
  **Ctrl+B, Q** to reopen either picker if you dismissed it.
- Use `/quit` to exit.

## Native app-server

Build the [native runtime](../../codex-rs) from the same checkout, without
installing anything:

```sh
just build-native
just check-native
just test-native
just package-native
```

Building needs Python 3.11+, Bun 1.4.4+, Rustup and a C/C++ toolchain.
Linux builds also need `pkg-config`, `libcap-dev`, `libssl-dev` and
`zlib1g-dev`. Rustup selects the
fork's pinned toolchain; the build uses its pinned V8 downloader. First builds need network
access. Checks and tests default to `dev-small`. Local builds through
`just build-native` and `just install` use the release profile with
`lto = "off"` and 16 codegen units. Set `CARGO_PROFILE_RELEASE_LTO=false`
to enable ThinLTO within each crate, or `off` to disable all LTO.
Changing LTO can trigger a one-time rebuild of release dependencies.

`just build-native --profile release`, `just package-native` and CI release
packaging default to cross-crate ThinLTO and four codegen units.
Full CI runs native integration tests in `dev-small` when needed
and smoke-tests the packaged archive on each platform. Changes confined to
`mekugi-webui/app/` run the WebUI checks, browser build, and render fixtures
without compiling Rust. Release and manual runs still use the full workflow.
To cap local compile concurrency, optionally set `CARGO_BUILD_JOBS=2`; the
native runner does not set a jobs limit.

For an affected crate, pass Cargo selectors after `--`:

```sh
just check-native -- -p codex-core --tests
just test-native -- -p codex-core --lib -- capture_delivery
```

To stage the runtime and run workspace test harnesses in one batch, select each
library, named binary, or named integration target:

```sh
just test-native --lib-test codex-change-history \
  --lib-test codex-app-server=changes_read \
  --bin-test codex-app-server:mekugi-app-server \
  --integration-test codex-app-server-subprocess-tests:subprocess=command_exec
```

The runner stages the binaries first (reusing `bin/native` when its
`.staged-identity` stamp already matches the checkout and profile), then runs
each target selector group in the same profile and target directory using
`cargo-nextest` when installed (six workers and up to four app-server
integration tests in the `local` profile outside CI) or
`cargo test` otherwise. Filters are literal test-name substrings. Repeat a
target to match any of its filters; omit its filter to run the whole harness.
Integration filters must each select runnable tests. Allow local mock
servers for these checks. Cargo starts each native harness with its
package's test environment.
For raw Cargo selectors, use the separate `--` form.

To run matching app-server integration cases with the freshly staged server and
code-mode host, use a test name or substring instead of Cargo selectors. The
filter applies to both the subprocess and broader app-server integration suites:

```sh
just test-native --test-filter suite::v2::code_mode_host
```

Use `check-native` to catch compilation errors without generating or linking the
application and test binaries.
Focused Cargo selectors skip separate runtime staging and packaging. A test-name
filter limits execution, not compilation of the selected test binary. Keep the same
profile and target directory across runs; Cargo retains separate check and test
artifacts.

In the `dev-small` profile, workspace crates and test/binary targets use rustc's
incremental compilation locally, while external dependencies and build scripts
keep `incremental = false` so `sccache` shares them across worktrees (CI sets
`CARGO_INCREMENTAL=0` to cache workspace crates too). `codex-workspace-hack`
and `[workspace.dependencies]` unify shared dependency features across package
selections so switching between builds, checks, and crate-scoped tests reuses
existing artifacts and incremental caches. If your global Cargo config sets
`build.incremental = false`, scope that default to `[profile.dev]` instead so
it does not suppress `[profile.dev-small]`. With sccache as the compiler
wrapper, set `SCCACHE_ALLOW_INCREMENTAL=1` so incremental builds bypass the
cache.

When staging the runtime for integration tests, `test-native` builds the runtime
binaries and default suites together. Explicit batches enable `tokio/test-util`
when staging so core and app-server tests reuse the same dependencies.
By default the runner does not build the broader
app-server integration suite. The default subprocess harness does not link the
app-server library, so an app-server-only source edit does not rebuild it.
Both commands use the pinned V8 environment; tests inherit the fork's 8 MiB test
stack default. No cache cleanup is needed between runs.

The native runner honors Cargo's configured target directory, including global
`build.target-dir` and `CARGO_TARGET_DIR` overrides. When target directories
live under a shared `targets/` root, V8 artifacts are shared in the sibling
`v8-artifacts/` directory across worktrees; otherwise they use
`<target-dir>/v8-artifacts`.
The runner forwards `CARGO_TARGET_DIR`, `CARGO_INCREMENTAL=0`/`1`, and release
profile strip/LTO settings as Cargo options (never leaking release env vars
into `dev-small` runs), avoiding unnecessary sccache key splits. Equivalent
configured and environment settings can reuse the same cache entries; genuinely
different compilation settings still have separate keys.

Builds and the default native regression suite put executables in `bin/native`;
packaging puts the archive in `bin/mekugi-native.tar.gz`. Native recipes accept
`--output` and `--archive` to change these paths. `just build-binaries` places
the complete client and runtime together in `bin/`; `just install` installs both
in `~/.local/bin`. Keep the server beside `codex-code-mode-host` and the
bundled Gemini adapter (`gemini-web.ts`). The archive also includes protocol
schemas, the model catalog, licenses and the source revision. Shells and
`rg` remain host tools.
Release CI packages native Linux amd64/arm64 and macOS arm64 builds.

Run `bin/native/mekugi-app-server` for stdio JSON-RPC, or pass
`--listen unix:///absolute/path/server.sock` for a Unix-socket attachment.
The fork's existing configuration and transport options remain available through
`--help`. Terminal, browser and headless sessions use this executable, including
their Codex children, Side and One-off turns. Launch resolves it from the caller's
`PATH`, then beside the Mekugi executable. There is no stock-runtime fallback for
these sessions. Mekugi does not wrap stock CLI commands such as `exec` or `review`.
Use `mekugi codex headless --yolo` with a stdin prompt for noninteractive
execution and [`mekugi auth`](../guide/launch.md#account-commands) for the
shared local account. Run other Codex administrative commands directly.

`just test-native` runs standalone CLI, command execution, connection,
code-mode-host and strict-configuration tests using local fixtures, not live
providers. When importing upstream Codex changes, review security changes, rerun
these checks and compare protocol changes with client consumers before packaging.

## Integrate reviewed work

Main can batch ready operations through the [workspace helper](../../mekugi-tui/apps/mekugi/cmd/workspace/integrate.go),
without a receipt or acceptance-state store. Supply explicit commits in pick order
or one reviewed Mekugi merge ref, and check argv after `--`:

```sh
just integrate --commits "COMMIT1 COMMIT2" -- \
  just test ./mekugi-tui/apps/mekugi/cmd/workspace
just integrate --merge REVIEWED_MEKUGI_REF -- just test-native
```

For `--merge`, rebase unpublished feature commits onto the integration
checkout's current HEAD and recheck them. The helper rejects stale bases
and merge commits in the feature, fast-forwards a single commit and uses
`--no-ff` for a series. It never rebases the source. Only one integration
can run per worktree. After an interrupted run, confirm the process has
exited before removing the empty lock directory shown in the error.

Preparation does not infer acceptance or set statuses. After Main's QA,
reuse already-completed related-batch checks by explicitly
attesting their full HEAD and choosing the desired status:

```sh
just integrate --checked-head FULL_HEAD --accept \
  --items "MEKUGI-123 MEKUGI-124" --state "Pending QA"
just integrate --checked-head FULL_HEAD --accept \
  --items "MEKUGI-123 MEKUGI-124" --state Done --cleanup .worktrees/task-name
```

`--accept` is Main's explicit authorization of the requested status/cleanup, not
an inferred result of a passed command. Check argv can instead accompany these
steps in one call when QA and authorization are already settled. Main owns the
coverage claim: the helper neither selects tests nor verifies that a successful
command ran adequate tests. Checks run in the actual integration worktree,
including preserved unrelated dirty files. A checked-HEAD attestation is not an
immutable-clean-tree certificate. Its full hash must match current HEAD and
cannot accompany new picks. No fresh full suite is imposed for each item.

A staged index is refused before mutation; unrelated unstaged/untracked files
are not staged, stashed or discarded. Git cherry-pick refuses actual overlaps
and retains configured signing. Merges also refuse local untracked or ignored
paths that overlap the incoming tree. If a merge fails, inspect Git and finish or
abort the merge manually. Earlier writes are not rolled back, and checks and
finalization do not run after a merge failure.
Check or Plane failures stop the sequence before cleanup; all requested statuses
must succeed first. Earlier successful writes are not rolled back. Inspect an
uncertain Plane write before retrying.

Repeat `--cleanup PATH` for explicitly authorized source worktrees beneath this
checkout's `.worktrees`. Cleanup checks exact repository/worktree identity, source
dirt, `git cherry` patch equivalence and unmatched merges, because `git cherry`
omits merge-only changes. Ignored files also block cleanup, except fixed
generated outputs:

- Browser dependencies and bundles: `mekugi-webui/app/node_modules/` and
  `mekugi-webui/dist/app/`.
- Native outputs: `codex-rs/target/`, `bin/native/` and
  `bin/mekugi-native.tar.gz`.
- Local generated data: `graphify-out/`, `runtime/__pycache__/` and
  `scripts/codex_package/__pycache__/`.

These outputs are discarded with the worktree. Neighboring ignored files and
custom output paths remain protected, and output outside the worktree is
untouched. Cleanup removes the checked worktree and, if attached, its branch.
A detached worktree passes the same checks. Removing it leaves all branches
intact, including any that point to its commit.
A cleanup failure retains whatever has not yet been removed; status writes
remain, and a failed branch removal leaves the branch for
recovery. Serialize integration and source edits; this is sequencing, not a
transaction or concurrent-mutation guarantee. Commit gates, signing, pushes and
additional browser/live-provider QA remain unchanged.

## Diagnostics

`--debug` records future requests under `$XDG_STATE_HOME/mekugi/debug` (default
`~/.local/state/mekugi/debug`). **Bundles contain private content and are not
sanitized.** Inactive bundles expire after 14 days; copy elsewhere to keep one. Exit
prints the debug bundle path. Codex tracing uses uncapped private temporary storage;
shutdown removes it, forced kills may leave it.

Automatically started local servers also retain private stderr and start/exit
records under `$XDG_STATE_HOME/mekugi/server` (default
`~/.local/state/mekugi/server`), even without `--debug` and after the client exits.
Inspect `process.jsonl` for timestamps, PID, build and exit evidence; read
`stderr.previous.log` before `stderr.log` for the retained tail. Stderr is bounded
to 1 MiB per server. These files are unsanitized and expire after 14 inactive days.

For the bundled agy agent, edit `internal/acpbridge/agy_agent.md.tmpl`
or the owning native tool contract, not `agy_agent.md`. Run
`just write-agy-agent` and review the generated diff. `just check-agy-agent`
checks drift without writing. The last slot is resolved at session creation,
not from the build machine. The app-server binary tests check the same
file in CI.

To check inline answers through a live ACP provider, stage the native
runtime first and sign in to Antigravity:

```sh
MEKUGI_ANSWER_TEST_BIN="$PWD/bin/native/mekugi-app-server" \
  MEKUGI_ANSWER_LIVE=agy just test ./internal/acpbridge \
    -tags=e2e -run '^TestLiveProviderAnswer$' -count=1 -v
```

The test sends a slider and formula example, consumes quota and can
leave a saved chat. It checks streamed delivery, reconnect and a
history refresh. A provider may deliver a complete block without a
separate preview.

For **Gemini Web**, check the adapter and the native turn separately:

```sh
just test-gemini-transport
just test-native --integration-test codex-app-server:all=gemini_web
```

For a live check, use a private preview daemon and the
[matching turn bridge and gateway](../guide/remote.md#gemini-web).
Set `socket` to its private control socket, `project` to a disposable
directory and `model` to a current ID from `model/list` on `gemini-web`.
Use a project and configuration safe to send to Google. The default
check sends a real prompt and the
[session context](../guide/providers.md#gemini-web-session-context),
consumes quota and asks for a read-only command.

```sh
just preview-gemini-smoke --provider gemini-web --model "$model" \
  --socket "$socket" --cwd "$project" --keep-thread
```

To prove MCP discovery, configure a new read-only server in the preview
daemon only. For example, for server `probe` with a no-argument tool
`ping`, add `--prompt "Find probe in ALL_TOOLS, call ping and report its
reply" --expect-mcp probe/ping`. A shell command or a claimed invocation
doesn't count. The named call must succeed live and on reload.

On Linux, add `--app-server-bin bin/native/mekugi-app-server` to check
both processes against the staged binary. If multiple bridges run,
specify `--bridge-pid "$bridge_pid"`.

To check the connector, replace `--socket "$socket"` with
`--url "wss://HOST/api/control" --token-file "$token_file"`. Add
`--codex-home "$preview_home"` to check its local rollout too.

Compare the streamed summary, commands and reply to the retained items.
Also send a turn in the HTTPS Web UI through the WSS connector. Check
dictation in a draft and a bound thread, review a live edit and reopen
the thread after restarting the preview daemon. Check the same command,
diff and answer, not just the presence of a saved thread.

## Profile live sessions

For reported live CPU/RAM faults, identify the affected binary, retained history/store scale,
and lifecycle phase. Sample the actual process within the authorized isolation boundary, or
reproduce those dimensions in an isolated process. Fresh sessions cannot establish
coverage of missing retained process state.

`just mekugi-pprof` builds a separate optimized executable with symbols and the
`pprof` build tag, plus its sibling executor, without installing or replacing the
normal command. Launch arguments, worker dispatch and hooks retain their behavior.
The normal build starts no profiling listener.

Launch with `bin/mekugi-pprof`.
Each owning process binds its own OS-assigned IPv4 loopback port and prints
`mekugi-pprof: http://127.0.0.1:PORT/debug/pprof/` to stderr before UI handoff.
The native interactive client opens its listener before connecting to the server;
profile that URL for client rendering and the server URL for session execution.
The standalone server opens its listener before accepting sessions. Start a CPU
capture before connecting a client to include session startup and resume costs;
all server-owned sessions share that listener. Use its URL with `go tool pprof`.
Workers and hooks start no listener; process completion cancels active captures
and closes the profiling listener.

Standard routes expose CPU, heap, allocs, goroutine, block, mutex and execution
trace data. CPU and trace collection start only on request. Block sampling uses
a 1 ms blocked-time rate; mutex sampling records one in ten contention events.
Instrumentation may perturb performance. Profiles cover the Mekugi process,
including UI and routing, not separate Codex, executor or worker processes.

The routes have no additional authentication: local callers can read command-line
arguments and other private process data. Keep captures private. Profiling is
independent of sanitized metrics and debug evidence.

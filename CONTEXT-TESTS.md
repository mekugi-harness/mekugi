# Testing

Load a specialized guide only when that operation applies:

| Operation | Guide |
| --- | --- |
| Native Rust runtime checks/tests | [Native validation](CONTEXT-NATIVE.md#native-validation-and-generation) |
| Installed-Codex `codex_e2e` fixtures (local mock providers) | `docs/contributing/testing-host.md` |
| Live-provider `e2e` fixtures | `docs/contributing/testing-live-codex.md` |
| Terminal UI snapshots | `docs/contributing/testing-snapshots.md` |
| Browser control transport fixture & wire types | `docs/contributing/testing-browser-control.md` |
| Benchmarks and test CPU/block profiles | `docs/contributing/testing-performance.md` |

## Runner

Use `just test` from the repository root:

```sh
just test ./mekugi-tui/backends/codex/appserver \
  ./mekugi-tui/apps/mekugi/internal/launch -run AppServer
```

- Bare `just test` checks all Go packages. With arguments, pass package
  paths or `./...` and ordinary `go test` flags. Set `RTK=` for raw output.
  The default `-parallel=32` overlaps process/PTY waits; keep env/cwd-mutating
  tests serial.
- Use `just affected` (optionally `just affected <base>` or `just affected --dry-run`)
  for fast path-scoped local verification against `origin/main` plus working-tree
  edits. Run it after staging generated companions, using the base before
  the production change. [Native contract selection](scripts/affected.py)
  also routes unchanged request and RPC consumers in Linux CI.
  It skips Rust builds when `codex-rs/` is untouched, runs `just webui-check`
  only when `mekugi-webui/` changes, scopes `just test` to touched Go packages,
  and runs fail-fast package tests for ordinary Rust crates. Core, app-server and its subprocess
  suite use the fork's maintained `just test-native` lane for production, shared or workspace
  changes. Directly changed integration targets and individual `tests/suite/` modules run through
  the same native runner with staged helpers, as do changed library modules containing tests. This is a fast fork regression check, not a claim
  that every retained upstream test passes.
- Prefer `just test` inside an active Mekugi shell. It clears session
  variables and removes shell-guard directories from `PATH` so tests can
  reuse cached results. Raw `go test` needs at least `env -u BASH_ENV`.
- Tests neither generate assets nor install binaries. Interpreter/query fixtures need Node.js and `ripgrep`.
- CI runs the offline suite on Linux amd64; other platforms run command/version checks.
- Report wall time for full runs (cold build/race/live separately); do not rerun passing tests to chase the ~30s warm-cache target.

## Coverage & static checks

- **UI regressions**: Both the terminal and browser UIs require checked-in
  golden baselines from their actual renderers. Add or extend baseline coverage
  for new or changed presentation and reproduce each visual regression in a
  baseline check. Review rendered differences before accepting updates; keep
  interaction checks separate.
- **Native vs Go E2E**: when moving behavior to `codex-rs` or adding a native-binary Go E2E test, check Rust coverage first. Put native behavior tests in Rust and keep Go E2E only for distinct Go-side integration.
- **Static checks**:
  - `just docs-check`: checks Markdown links and anchors (also in pre-commit).
  - `just lint`: runs `golangci-lint` and `deadcode` before committing Go changes.
  - `just preview-native-ui`: runs Mekugi against a scripted local provider.
    See [Preview the terminal UI](docs/contributing/development.md#preview-the-terminal-ui).
- **Opt-in focused checks** (never install missing tools):
  - Helper guidance (native and wrapped launcher):

    ```sh
    just test-native -- -p codex-core --lib -- mekugi_guidance::tests
    just test ./mekugi-tui/apps/mekugi/internal/frontends \
      ./mekugi-tui/apps/mekugi/internal/launch \
      -run 'Guidance|ComposedFrontendCatalog|ToolFrontend'
    ```
- After API changes, compile tagged host/live fixtures (`-run '^$'` with
  `-tags=codex_e2e` or `-tags=codex_e2e,e2e`).

## Fixture gotchas

- Go's test cache tracks only files inside the test's own module. Read files
  like `justfile` and `.githooks` through `testdata` symlinks so edits invalidate
  cached results. Never `t.Chdir` into the repository root.
- Isolate mutable thread/workspace/process state; reuse immutable registries. Disposable Git fixtures must isolate global/system config to avoid personal hooks/signing.
- Resolve host fixture shells via `hostFixtureShellExecutable` in the launch
  package's `codex_e2e_harness_test.go`. Go resolves executables before
  `Cmd.Env`, so environment isolation alone can hit the live approval guard.
- Use controlled time for lifetimes/locks; keep subtests and parallel scheduling outside `synctest` bubbles (create/clean up workers inside).

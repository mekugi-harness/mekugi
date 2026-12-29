# Invocation launch

## Requirements

- Codex remains the root execution authority with one interactive UI and one stock JavaScript
  execution interface; direct execution mode is unsupported.
- Preserve stock editing, execution, batch/parallel control, live diffs and
  review of retained changes without mutating user Codex configuration files.
- Interactive launches auto-start the local server when absent; server-owned threads outlive client
  and connector closure; server shutdown ends active work while saved Mekugi sessions remain
  resumable (product-local resume only).
- Support native OpenAI (`mekugi codex`) and explicit custom Responses profiles (`mekugi -p NAME`),
  plus explicit headless automation (`mekugi codex headless --yolo`).

## Current approach (replaceable)

### Invocation selection and settings

- `mekugi` dispatches authenticated frontend workers and offline inspection before live startup.
- `mekugi auth login [--device-auth | --with-api-key]`, `auth status` and
  `auth logout` invoke the native account CLI. Go relays v2 account calls
  to the shared local daemon and keeps the connection open for native
  cancellation on interrupt or termination. Only Rust reads the piped key.
- `mekugi/config.toml` under `$XDG_CONFIG_HOME` provides optional `[features]`
  (`child_reply_summary`, `debug`) and `[service_tiers]`. Precedence per feature: explicit CLI flag
  (placed before `codex`/`--`) > config file > built-in default. Config errors never print secrets.
- Bare `mekugi` requires a custom Responses profile (`-p NAME`); `mekugi codex` selects native
  OpenAI. Unsupported flags, redirected ordinary launches, and stock CLI subcommands fail rather
  than falling back to stock `codex`.
- Reasoning shortcuts (`--low`, `--medium`, `--high`, `--xhigh`, `--max`, `--ultra`) map to
  invocation-local reasoning-effort overrides.
- Interactive `-C` / `--cd` sets the thread working directory and the initial
  resume-list scope. `--add-dir` can be repeated. If supplied, the launch sends
  the working directory and those extra directories as the thread's runtime
  roots. Relative extra directories use the selected working directory, or the
  saved directory when resuming without `--cd`. Omitted overrides keep the
  native defaults or saved settings; live reattachment keeps running settings.

### Deferred stock TUI flags

The shared-daemon client does not add these interactive flags:

- Permissions and hooks: `-s` / `--sandbox`, `-a` / `--ask-for-approval`,
  `--approve-for-me` / `--not-so-yolo`, `--dangerously-bypass-hook-trust`.
- Launch and input: `--worktree`, `-i` / `--image`, `--search`, `--oss`,
  `--local-provider`.
- Server selection and config: `--no-daemon`, `--remote`,
  `--remote-auth-token-env`, `--strict-config` (still a server startup option).
- Display and version: `--no-alt-screen`, `-V` / `--version`.
- Resume filters: `--all`, `--include-non-interactive`.

### Codex profile overrides

- With `-p NAME` / `--profile NAME`, the app server reads `NAME.config.toml`
  from the admitted caller's `$CODEX_HOME`. Explicit CLI overrides take
  precedence over the profile, which overrides base and project settings.
  Managed policy remains authoritative. Launch does not rewrite these files.
- The family freezes the admitted profile and caller environment (including `PATH` and auth-command
  dependencies); children, Side, One-off, and forked/rewound roots inherit them. Fresh resume
  reloads the profile; live reattachment keeps running settings and rejects a mismatched profile.
  See [provider routing](../../../../../docs/contracts/provider-routing.md).

### Host integration and lifecycle

- Launches resolve `mekugi-app-server` and bundled `mekugi-models.json` from `PATH` then beside
  `mekugi` (no fallback to stock `codex`). Managed daemons start with `--managed-daemon`, record
  socket-scoped PID/process/binary identity in `<socket>.pid`, and expose local-only
  `GET /daemon/status` on the private Unix control socket. Status shows the
  native revision from that process. `mekugi server {status,stop,restart}`
  manages the daemon under the startup lock; interactive startup auto-restarts stale idle managed
  daemons and surfaces a notice when busy or externally managed. Native runtime enforces
  JavaScript-only execution and disables `features.sleep_tool` and Codex goals.
- Native rollout tracing runs in a private session-scoped temp dir cleaned on exit.
- Native shell guarding (`features.shell_guard`, enabled by default in interactive runs and forced
  off in headless runs via `-c features.shell_guard=false`) runs inside `mekugi-app-server` after
  user `PreToolUse` hooks and prompts the Go host UI over App-Server Protocol v2
  (`shellGuard/requestApproval` and `shellGuard/requestSecret`). `--yolo` disables Codex
  approvals/sandbox without disabling native shell guards or bypassing hook trust
  (`-c bypass_hook_trust=true` controls hook trust).
- Detached servers retain bounded private stderr/exit evidence via a supervisor.
- On attached exit, idle threads release cleanly; busy `/quit` (including a shell still running
  after its turn) offers Continue in background vs Stop; `/detach` leaves execution running. Exit
  restores the terminal and prints unsent notices, cumulative Main token usage, and a
  `resume` command when the thread can be resumed.
- `/reload` or `Ctrl-B` then `Shift-R` requires Main. The shortcut also works
  while editing a draft or reading a delegate. Defer reload while waiting
  messages or images are being restored. Detach and wait up to 500 ms for
  the managed daemon to become idle. Restart it through the conditional idle
  drain. Then exec the original invocation name (`os.Args[0]`, searched on
  `PATH` when bare) with the preserved options and `resume <Main>`. A busy,
  external, or legacy daemon keeps running. The replacement UI shows a
  UI-only notice passed through `MEKUGI_RELOAD_NOTICE`, which it removes
  before starting anything.
- Reload transfers Main and open One-off drafts, the One-off fork and its
  first turn ID, and the displayed thread via a private 0600 temporary file.
  The replacement consumes `MEKUGI_RELOAD_STATE_FILE` and unlinks the file
  before server startup. Match the resumed Main and workspace, and resolve
  the displayed delegate against the current family. Preserve editable
  attachments and caret positions. Never resubmit input or append transferred
  drafts to history. Report uncertain sends separately. On failure, print
  recoverable drafts and warn about lost state.

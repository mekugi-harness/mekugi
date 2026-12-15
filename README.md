# mekugi

A *mekugi* is the small peg that pins a Japanese sword's handle to the blade.
Take it out and the handle comes off. Leave it in and the blade is still the
blade.

**Mekugi is a fast, source-grounded workspace for Codex.** It keeps long
sessions and multi-agent workflows lean, observable, and surgically reversible,
with Codex in charge of execution and approvals. OS-level sandboxing has been
removed; auto-review (guardian), human approvals, and the shell guard remain the
active guardrails.

[Why Mekugi](#why-mekugi) · [Install](#install) · [Quick start](#quick-start) ·
[Guides](#guides) · [Documentation](#documentation)

## Why Mekugi

### Zero-summary compaction & compact context

- **Compaction that rereads real sources.** Reset context without lossy LLM
  handover summaries. Agents select the exact files, skills, and captured
  changes needed for unfinished work, and Mekugi reloads them fresh before the
  next turn.
- **Agent-chosen checkpoints.** Agents can save state and reset before the
  window fills. Near a hard limit, Mekugi gives the agent a checkpoint step
  while it can still read the old history.
- **Built-in token-saving helpers.** Wrapped sessions put `mcat` (batched UTF-8
  reads), `mrun` (head/tail-bounded commands that discard out-of-window output),
  `msymbol` (Go, TypeScript, Python, and Rust semantic definitions/references),
  and `mfinspect` (structural outlines) on `PATH`. Automatic output deduplication
  replaces repeated outputs with compact references while keeping full results in
  history and the UI. Large user prompts stay verbatim in model input and
  history while saving a scratch copy under `$SESSION_TMP` (for subagent
  forwarding) and rendering as compact `@path` tokens in the UI.
- **Workspace facts up front.** Sessions start with an observed OS and Git
  snapshot and mark attached files and skills as reusable, cutting warm-up turns.

### Multi-agent workflows without the warm-up tax

- **Preloaded delegates.** Fresh subagents start with selected files, skills,
  and captured changes already loaded under their own permissions, with no wasted
  first turns rediscovering parent context.
- **Non-polling waits with progress check-ins.** Parents wait for any or all
  descendants without polling loops. When retained change evidence is
  available, progress yields can pair a status summary with those edits.
- **Side questions & isolated one-offs.** Ask quick read-only questions with
  `/btw` or spin up an isolated work-capable `/oneoff` branch without polluting
  Main's transcript, and coordinate across active sessions.

### Change tracking & surgical undo

- **Hand off the edits, not the whole worktree.** Agents edit files through a
  built-in JavaScript [`fs` promises subset](docs/guide/agent-tools.md#filesystem-edits)
  and a checked `utils.replaceText` helper, with automatic
  per-cell edit receipts that avoid extra readback turns. Verified filesystem
  edits and changes observed during agent commands get short IDs; start the
  session at a Git worktree root to include command diffs, and give a reviewer
  a range like `amber1..amber3` to inspect with
  [`mchanges`](docs/guide/agent-tools.md#captured-changes).
- **Undo just the part you reject.** Revert an eligible change by ID or by
  path within it. Unrelated edits stay in place when they can be merged.
  To revisit an earlier turn, [rewind](docs/guide/sessions.md#rewind) the
  conversation with or without undoing its recorded edits.

### Live visibility, control & safety guards

- **Watch edits take shape.** [Live Diff](docs/guide/terminal-ui.md#live-diff-pane)
  shows the agent's filesystem edits as it writes the code, before files
  change. Saved Diff lets you review the recorded result afterward.
  Operations and `fs.readFile` reads appear under the reasoning that led to
  them, and the [Agents sheet](docs/guide/terminal-ui.md#agents) lets you
  inspect live-streaming subagent transcripts and metrics in place.
- **Intervene before mistakes land—or step away safely.** Steer the running
  turn (`Enter`), queue the next (`Tab`), interrupt (`Esc`), or inspect and
  stop one running command without killing the turn (`/ps`). Toggle
  [`/away`](docs/guide/terminal-ui.md#answering-questions) to let a session
  family run unattended and pause at approvals or questions without timing out.
- **Remote-write & `sudo` guards, even with `--yolo`.** Interactive sessions
  prompt before supported Git, GitHub, Mercurial, SVN, and Jujutsu remote
  writes and `sudo` commands, alongside auto-review and human approvals (OS-level
  sandboxing has been removed; see [Approvals and guards](docs/guide/approvals.md)).
- **Private secrets, never in model context.** Enter `sudo` passwords and GPG
  passphrases (including Git signing) in a dedicated masked dialog that stays
  completely out of model input and session history. New or modified Codex
  hooks ask for trust before work starts.

### Terminal & browser UI, server-owned sessions

- **Detach without killing work.** Sessions are owned by a local background
  server: close your terminal or browser and agents keep running. Reattach
  anytime from the terminal, control multiple machines from desktop or phone
  through the [Web UI and authenticated connector](docs/guide/remote.md), and
  manage or gracefully drain upgrades with `mekugi server status|restart|stop`
  while open clients reconnect automatically.
- **Full session lifecycle.** [Resume, fork, or rewind](docs/guide/sessions.md)
  sessions, inspect per-agent usage, throughput, and cost (`/session`), use
  [reusable prompt presets](docs/guide/terminal-ui.md#composer),
  and connect [custom OpenAI-compatible Responses providers](docs/guide/providers.md).

## Install

Requirements:

- The **managed native runtime**, bundled in release archives and source builds.
  Use **Codex CLI** directly for `codex login`.
- Built-in helpers need neither Node.js nor Bun. Semantic lookup (`msymbol`)
  uses language servers on your `PATH`; see
  [Agent tools](docs/guide/agent-tools.md#wrapped-session-helpers).

### Release binaries

| Platform | Archive | Minimum OS |
| --- | --- | --- |
| Linux x86-64 | `mekugi_linux_amd64.tar.gz` | glibc 2.39 (e.g. Ubuntu 24.04) |
| Linux ARM64 | `mekugi_linux_arm64.tar.gz` | glibc 2.39 (e.g. Ubuntu 24.04) |
| macOS Apple Silicon | `mekugi_darwin_arm64.tar.gz` | macOS 15 |

Install `mekugi`, the native server, helpers, and model catalog
into `~/.local/bin` (checksum-verified):

```sh
curl -fsSL https://raw.githubusercontent.com/mekugi-harness/mekugi/main/install.sh | sh
```

Add `~/.local/bin` to your `PATH` if needed. The installer uses
[GitHub Releases](https://github.com/mekugi-harness/mekugi/releases/latest)
and falls back to the [archived v0.7.0 release][legacy-release] until the first
release from this repository. You can also download archives from a
[Build and release run][ci]. Non-glibc Linux environments (such as Alpine)
require a source build.

[ci]: https://github.com/mekugi-harness/mekugi/actions/workflows/release.yml
[legacy-release]: https://github.com/yusing/mekugi/releases/tag/v0.7.0

### Build from source

Requires **Go 1.27+** (CGO enabled), a C/C++ toolchain, **Just 1.51+**,
**Bun 1.4.4+**, **Node.js 24.21+**, **Python 3.11+**, and **Rustup**. See
[native build dependencies](docs/contributing/development.md#native-app-server)
for Linux libraries and the pinned Rust toolchain.

```sh
git clone https://github.com/mekugi-harness/mekugi.git
cd mekugi
just install
```

Add `$GOBIN` (or `$(go env GOPATH)/bin`) to your `PATH`. Use `just uninstall`
to remove the executables and bundled model catalog. Start a new
session after updating.

## Quick start

```sh
mekugi codex                   # Native OpenAI (uses `codex login`)
mekugi -p work                 # Custom Responses provider profile
```

Put Mekugi flags **before** `codex` or Codex arguments. Bare `mekugi` requires
a [custom provider profile](docs/guide/configuration.md#codex-profile-imports).
Closing the UI leaves threads running. See
[Launch and automation](docs/guide/launch.md) for headless runs and flags.

| To | Do |
| --- | --- |
| Steer the running turn / queue next | `Enter` / `Tab` |
| Interrupt | `Esc` |
| Show Main / toggle Diff / focus Agents | `Ctrl-B`, then `1` / `2` / `3` |
| Inspect or stop a running command | `/ps` |
| Pause at prompts while away | `/away` |
| Ask a side question / run a one-off task | `/btw`, `/oneoff` |
| Compact, fork, or rewind | `/compact`, `/fork`, `/rewind` |
| Show all shortcuts | `?` in an empty draft |

## Guides

- [Terminal UI](docs/guide/terminal-ui.md): panes, composer, live diffs, Agents sheet, and output dialogs.
- [Sessions and recovery](docs/guide/sessions.md): resume, fork, rewind, and
  compaction.
- [Agent tools and change review](docs/guide/agent-tools.md) covers filesystem edits, shell diffs,
  source reads, and review by change ID.
- [Approvals and guards](docs/guide/approvals.md): Codex approvals, remote-write/sudo guards, and GPG passphrase entry.
- [Server, connector and browser](docs/guide/remote.md): remote control, browser UI, and Docker deployment.
- [Providers](docs/guide/providers.md): custom Responses providers.
- [Launch and automation](docs/guide/launch.md): launch options, execution policy, and headless runs.
- [Configuration and metrics](docs/guide/configuration.md): settings file, flags, metrics, and integrations.

## Documentation

[Product requirements and design](docs/product.md) ·
[Documentation index](docs/index.md) ·
[Contributing](CONTRIBUTING.md) ·
[Controlled comparisons](docs/benchmarks.md) ·
[Codex end-to-end checks](docs/codex-router-e2e.md)

For controlled comparisons against stock Codex, see
[codex-setup-ab](https://github.com/yusing/codex-setup-ab).

## License

The terminal client and web UI are [MIT licensed](LICENSE-MEKUGI).
The Codex runtime is [Apache 2.0 licensed](LICENSE).

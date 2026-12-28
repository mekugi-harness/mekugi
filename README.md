# mekugi

A *mekugi* is the small peg that pins a Japanese sword's handle to the blade.
Take it out and the handle comes off. Leave it in and the blade is still the
blade.

**Mekugi is a fast, source-grounded workspace for Codex and ACP agents.** It
keeps long sessions and multi-agent workflows lean, observable, and surgically
reversible, with Codex in charge of execution and approvals, and runs Agent
Client Protocol (ACP) agents such as Antigravity (`agy`) and Gemini Web
alongside native threads in the browser. OS-level sandboxing has been
removed; auto-review (guardian), human approvals, and the shell guard
remain the active guardrails.

[Screenshots](#screenshots) · [Why Mekugi](#why-mekugi) · [Install](#install) ·
[Quick start](#quick-start) · [Guides](#guides) · [Documentation](#documentation)

## Screenshots

Captured from synthetic sessions across the terminal and browser clients.

<table>
  <tr>
    <td align="center"><a href="docs/assets/gallery/tui-agents.webp"><img src="docs/assets/gallery/tui-agents.webp" alt="Mekugi terminal UI showing a live session with tool runs, active agent, and full usage metrics" width="440" /></a><br>Terminal UI: live session and metrics</td>
    <td align="center"><a href="docs/assets/gallery/tui-hidpi-images.webp"><img src="docs/assets/gallery/tui-hidpi-images.webp" alt="Mekugi terminal UI rendering a native HiDPI Kitty inline image preview" width="440" /></a><br>Terminal UI: HiDPI inline images</td>
  </tr>
  <tr>
    <td align="center"><a href="docs/assets/gallery/webui-machines.webp"><img src="docs/assets/gallery/webui-machines.webp" alt="Mekugi Web UI showing threads across multiple connected machines" width="440" /></a><br>Web UI: multi-machine fleet</td>
    <td align="center"><a href="docs/assets/gallery/webui-profiles.webp"><img src="docs/assets/gallery/webui-profiles.webp" alt="Mekugi Web UI new thread composer with custom Responses provider profile picker" width="440" /></a><br>Web UI: provider profile picker</td>
  </tr>
  <tr>
    <td align="center"><a href="docs/assets/gallery/webui-figures.webp"><img src="docs/assets/gallery/webui-figures.webp" alt="Mekugi inline report rendering status checks, metrics strip, bar chart, and trend chart" width="440" /></a><br>Inline figures and reports</td>
    <td align="center"><a href="docs/assets/gallery/webui-changes.webp"><img src="docs/assets/gallery/webui-changes.webp" alt="Mekugi saved changes and Live Diff review panel" width="440" /></a><br>Saved changes and Live Diff</td>
  </tr>
</table>

## Why Mekugi

### Zero-summary compaction & compact context

- **Compaction that rereads real sources.** Reset context without lossy LLM
  handover summaries. Agents pick the exact files, skills, and captured changes
  needed for unfinished work, and Mekugi reloads them fresh before the next turn.
- **Proactive checkpoints that keep active work.** Agents can save state and
  reset at phase boundaries or task switches before the window fills, keeping
  verbatim prior user turns and in-flight work intact. Near a hard limit, Mekugi
  grants a checkpoint step while old history is still readable.
- **Visual context inspection (`/context`).** Inspect live context-window usage
  as a proportional category grid with auto-compact headroom and itemized skill,
  MCP server, and attached source totals in both the terminal and browser, backed
  by a live context usage meter tracking tokens, elapsed work time, and cost.
- **Workspace facts up front.** Sessions start with an observed OS and Git
  snapshot and mark attached files and skills as reusable, cutting warm-up turns.
- **Automatic deduplication & prompt spilling.** Repeated outputs become compact
  references while full results stay in history and the UI. Large prompts stay
  verbatim in model input, spill a copy to `$SESSION_TMP` for subagents, and
  render as compact `@path` tokens.
- **Built-in token-saving helpers on `PATH`:**
  - `mcat`: batched UTF-8 file and line-range reads.
  - `mrun`: head/tail-bounded commands that discard out-of-window output.
  - `msymbol`: semantic definitions and references for Go, TypeScript, Python, and Rust.
  - `mfinspect`: structural file outlines.

### Multi-agent workflows without the warm-up tax

- **Preloaded delegates.** Fresh subagents start with selected files, skills,
  and captured changes already loaded under their own permissions, skipping
  warm-up discovery turns.
- **Non-polling waits for subagents and shells.** Parents wait for any or all
  descendants, and long-running shell commands wait for completion without
  polling loops, pairing progress check-ins with retained change evidence.
- **Async questions & mid-turn updates:**
  - Non-blocking questions (`request_user_input_async`) let agents keep working
    while you answer in any order, with optional `preview_ui` visuals and
    compact timeline anchors for delayed replies.
  - Async user messages (`send_message_to_user_async`, where supported) let
    agents post mid-turn progress updates without ending the turn.
- **Side questions & isolated one-offs.** Ask quick read-only questions with
  `/btw` or branch an isolated work-capable `/oneoff` without polluting Main's
  context.

### Change tracking & surgical undo

- **Direct JS file edits with receipts & rollback.** Agents edit files via a
  built-in [`fs` promises subset](docs/guide/agent-tools.md#filesystem-edits)
  and checked `utils.replaceText` / `utils.replaceFile` helpers. Per-cell edit
  receipts skip extra readback turns, and failed filesystem cells roll back
  automatically.
- **Short-ID change handoffs.** Verified filesystem edits and Git worktree
  command diffs get short IDs; pass a range like `amber1..amber3` to a reviewer
  using [`mchanges`](docs/guide/agent-tools.md#captured-changes).
- **Undo just the part you reject.** Revert an eligible change by ID or by path
  without disturbing unrelated edits, or [rewind](docs/guide/sessions.md#rewind)
  a conversation with or without undoing its recorded edits.

### Live visibility, control & safety guards

- **Watch edits take shape.** [Live Diff](docs/guide/terminal-ui.md#live-diff-pane)
  streams provisional filesystem edits before files change, while Saved Diff
  reviews the recorded result afterward.
- **Reasoning-grouped activity & Agents sheet.** Operations and `fs.readFile`
  reads group under the reasoning that triggered them, and the
  [Agents sheet](docs/guide/terminal-ui.md#agents) streams live subagent
  transcripts and metrics in place.
- **Inline figures, reports & HiDPI images.** Render structured diagrams,
  charts, tables, and [interactive answers](docs/guide/sessions.md#interactive-answers)
  inline in both clients, with native HiDPI Kitty previews (including tmux
  passthrough) in the terminal and a zoom-and-pan
  [image viewer](docs/guide/sessions.md#images-in-messages) in the browser.
- **Intervene before mistakes land, or step away safely:**
  - Steer (`Enter`), queue (`Tab`), interrupt (`Esc`), or stop one command
    without killing the turn (`/ps`), with live delivery status on your latest
    message.
  - Toggle [`/away`](docs/guide/terminal-ui.md#answering-questions) to run
    unattended and pause at approvals or questions without timing out.
- **Remote-write & `sudo` guards, even with `--yolo`.** Interactive sessions
  prompt before supported Git, GitHub, Mercurial, SVN, and Jujutsu remote writes
  and `sudo` commands, alongside auto-review and human approvals (see
  [Approvals and guards](docs/guide/approvals.md)).
- **Private secrets, never in model context.** Enter `sudo` passwords and GPG
  passphrases in a dedicated masked dialog kept completely out of model input
  and session history. New or modified Codex hooks ask for trust before work
  starts.

### Terminal & browser UI, server-owned sessions

- **Detach or reload without killing work.** A local background server owns
  every session: close your terminal or browser and agents keep running. Run
  `/reload` or `mekugi server status|restart|stop` to upgrade in place while
  keeping drafts, delegate views, and running turns intact.
- **Multi-machine browser workbench.** Control multiple hosts from desktop or
  phone via the [Web UI and authenticated connector](docs/guide/remote.md), with
  an **All machines** thread view, automatic Git worktree grouping, server-side
  saved machines, and persistent pin and unread state.
- **ACP agents & Antigravity (`agy`) in the browser.** Run Agent Client
  Protocol ([ACP](docs/guide/remote.md#acp-agents-and-antigravity-agy)) agents
  alongside native Codex threads in the same Web UI thread list via
  `mekugi connector`. ACP support is browser-only and exposes a subset of the
  native Codex feature set: shared thread list, server-owned sessions, live
  approvals, queueing and steering, usage tracking, and inline figures (features
  such as the terminal UI, Live/Saved Diff, surgical change undo/rewind,
  zero-summary compaction, `/btw`, and `/oneoff` remain Codex-only). When `agy`
  is on `PATH`, `mekugi connector` automatically enables Antigravity
  (`agy acp --process-per-session`) backed by Mekugi's built-in Code Mode MCP
  for JS execution receipts, inline figures, and auto-review; pass
  `--acp-agy=false` to disable or `--acp-config <file.json>` to add other stdio
  ACP agents.
- **Gemini Web in the browser.** Use Task mode for text, images,
  audio, video, and other files. Reopen conversations or dictate drafts
  with Gemini Web speech.
  **First, set up [Mekugi Devbox](https://github.com/mekugi-harness/mekugi-mcp#4-connect-in-gemini-web)
  on each paid Gemini account you plan to use.** In Gemini Web, add the
  MCP endpoint under Settings → Connected Apps → Custom apps and
  authorize it. Account sync alone does not set up Devbox.
  Then [configure the connector](docs/guide/remote.md#gemini-web) and
  [sync the account](extensions/mekugi-gemini-sync/README.md) in Mekugi.
  Before your first prompt, review the
  [instruction files sent to Google](docs/guide/providers.md#gemini-web-session-context),
  including private sections.
- **Full session lifecycle, `/persistent` mode & provider profiles:**
  - [Resume, fork, or rewind](docs/guide/sessions.md) sessions, inspect
    per-agent usage and cost (`/session`), toggle `/persistent` reasoning on
    eligible models, and use composer predictions, auto-naming (`/title`), and
    [prompt presets](docs/guide/terminal-ui.md#composer).
  - Pick [custom OpenAI-compatible Responses providers](docs/guide/providers.md)
    via `-p` or the browser's profile picker.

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

Add `~/.local/bin` to your `PATH` if needed. The installer downloads the
latest archive from
[GitHub Releases](https://github.com/mekugi-harness/mekugi/releases/latest).
You can also download archives from a [Build and release run][ci]. Non-glibc
Linux environments (such as Alpine) require a source build.

[ci]: https://github.com/mekugi-harness/mekugi/actions/workflows/release.yml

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

Add `~/.local/bin` to your `PATH` if needed. Use `just uninstall`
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
| Inspect context window breakdown | `/context` |
| Compact, fork, or rewind | `/compact`, `/fork`, `/rewind` |
| Show all shortcuts | `?` in an empty draft |

## Guides

- [Terminal UI](docs/guide/terminal-ui.md): panes, composer, live diffs, Agents sheet, and output dialogs.
- [Sessions and recovery](docs/guide/sessions.md): resume, fork, rewind, and
  compaction.
- [Agent tools and change review](docs/guide/agent-tools.md): filesystem edits, shell diffs,
  source reads, and review by change ID.
- [Approvals and guards](docs/guide/approvals.md): Codex approvals, remote-write/sudo guards, and GPG passphrase entry.
- [Server, connector and browser](docs/guide/remote.md): remote control, browser UI, ACP/Antigravity (`agy`) bridge, and Docker deployment.
- [Providers](docs/guide/providers.md): custom Responses providers and
  Gemini Web session context.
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

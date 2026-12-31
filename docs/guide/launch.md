# Launch and automation

Setting up for the first time? Start with
[installation and sign-in](../../README.md#install) or the
[local Web UI quick start](../../README.md#local-web-ui). This guide covers
terminal launches, execution policy, and headless automation.

## Start Mekugi

| Launch | Models | Authentication |
| --- | --- | --- |
| `mekugi -p NAME` | Custom Responses provider | [Profile credentials](configuration.md#codex-profile-imports) |
| `mekugi codex` | Native OpenAI models | [ChatGPT or API key](#account-commands) |

Bare `mekugi` expects an explicit custom Responses profile. Put Mekugi flags
**before** `codex` or any Codex arguments.

OS-level sandboxing has been removed; Codex's approval policy (human
approval and auto-review) and Mekugi's
[remote-write/sudo guard](approvals.md#approvals) are the active guardrails.
Pass `--yolo` to bypass Codex approvals while keeping the interactive
remote-write and `sudo` guard. To turn off that guard and GPG passphrase
entry while keeping Codex's approval policy, set `shell_guard = false`
under `[features]` in `$CODEX_HOME/config.toml` or pass
`-c features.shell_guard=false`.

```sh
mekugi codex
mekugi -p work
mekugi codex -C ./project --add-dir ../shared --add-dir ./assets
```

Use `-C` or `--cd` to select the interactive workspace and `--add-dir` to
include additional workspace roots under the current permission policy.
Repeat `--add-dir` for multiple directories. Relative paths passed to
`--add-dir` are resolved from the selected workspace. When resuming without
`-C`, they are resolved from the saved thread's working directory.

Interactive launches start the local server if it is not running and attach
the [UI](terminal-ui.md); closing the UI leaves the thread running, and
Ctrl-C cancels the startup wait. Use headless execution for scripts. Mekugi
does not support redirected ordinary launches, stock CLI subcommands, or
`--oss`; it requires JavaScript `exec` and, for custom Responses endpoints,
a [profile import](configuration.md#codex-profile-imports). See
[launch limits](../../mekugi-tui/apps/mekugi/internal/launch/SPEC.md) and
[request integration](../contracts/responses-transport.md). Per-invocation
overrides leave config files untouched.

## Account commands

Run these on the execution machine as the user who runs Mekugi. They
start the local server if needed and use its account for both UIs.

- **Browser:** `mekugi auth login` prints a sign-in URL and tries to open
  it on a local desktop. Finish sign-in before closing the terminal.
- **SSH or headless:** `mekugi auth login --device-auth` prints a URL and
  a one-time code. Enter it on a device you trust. Never share the code.
  Press Ctrl-C to cancel either ChatGPT flow.
- **OpenAI API key:** pipe the key on stdin, never as a command argument.
  If your shell already has the key, run
  `printenv OPENAI_API_KEY | mekugi auth login --with-api-key`.
  The server saves the key and checks it on your first request.

Run `mekugi auth status` to check the method and, for ChatGPT, the email
and plan when available. It exits 0 for a configured account and nonzero
when signed out or on error. To remove saved credentials, run
`mekugi auth logout`. This affects other clients sharing the same
`CODEX_HOME`, including Codex. It does not revoke API keys or remove
environment variables, custom profile credentials or connector tokens.

## Headless execution

```sh
mekugi codex headless --yolo < prompt.txt
```

Headless requires `--yolo` and one nonempty stdin prompt up to 16 MiB.
It translates launch settings such as `-m` and passes app-server options
such as `--strict-config` through unchanged. Mekugi owns the stdio transport.
To continue a saved thread, pass `resume THREAD_ID` after the flags.
Use the root `params.threadId` from `mekugi/headless/completed`.
Headless rejects the session picker, `--last` and positional prompts.
Interactive launches use
per-thread settings on the shared server, not server startup options.
Headless supports the same native collaboration and child preloads as the
interactive client: Main waits for required child outcomes, and shutdown
joins its owned runtimes once Main finishes. Interactive questions or
approvals fail the run, and Ctrl-C stops the family. Stdout emits JSONL
with private host messages and a completion event; diagnostics go to
stderr, and run or shutdown failures exit nonzero.

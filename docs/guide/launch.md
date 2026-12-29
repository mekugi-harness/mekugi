# Launch and automation

First run? See [installation and sign-in](../../README.md#install) or the
[local Web UI quick start](../../README.md#local-web-ui). This guide covers
terminal sessions, execution policy and headless automation.

## Start Mekugi

| Launch | Models | Authentication |
| --- | --- | --- |
| `mekugi -p NAME` | Custom Responses provider | [Profile credentials](configuration.md#codex-profile-imports) |
| `mekugi codex` | Native OpenAI models | `codex login` with ChatGPT |

Bare `mekugi` requires an explicit custom Responses profile.
Mekugi flags go **before** `codex` or the remaining Codex arguments.

OS-level sandboxing has been removed; Codex's approval policy (human approval
and auto-review) and Mekugi's [remote-write/sudo guard](approvals.md#approvals)
apply. Use `--yolo` to bypass Codex approvals while keeping the interactive
remote-write and `sudo` guard. To disable that guard and GPG
passphrase entry while retaining Codex policy, set `shell_guard = false`
under `[features]` in Codex `config.toml` or pass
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

Interactive launches start the local server when absent and attach the [UI](terminal-ui.md).
Closing the UI leaves its thread running.
Ctrl-C cancels the startup wait. Use headless execution for automation.
Mekugi does not support redirecting ordinary launches, stock CLI
subcommands or `--oss`. It requires JavaScript `exec` and, for custom
Responses endpoints, a [profile import](configuration.md#codex-profile-imports).
See [launch limits](../../mekugi-tui/apps/mekugi/internal/launch/SPEC.md) and
[request integration](../contracts/responses-transport.md); invocation overrides leave config unchanged.

## Headless execution

```sh
mekugi codex headless --yolo < prompt.txt
```

Headless requires `--yolo` and one nonempty stdin prompt up to 16 MiB.
It translates launch settings such as `-m` and passes app-server options
such as `--strict-config` through unchanged. Mekugi owns the stdio transport.
Resume and positional prompts are not supported. Interactive launches use
per-thread settings on the shared server, not server startup options.
Headless supports the same native collaboration and child preloads as the
interactive client. Main waits for required child outcomes. After Main
completes, shutdown joins its owned runtimes.
Questions/approvals fail; Ctrl-C stops the family. Stdout
JSONL contains private host messages and a completion event;
diagnostics go to stderr. Run/shutdown failure exits nonzero.

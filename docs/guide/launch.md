# Launch and automation

Start interactive sessions, choose their execution policy, and run headless automation.

## Start Mekugi

| Launch | Models | Authentication |
| --- | --- | --- |
| `mekugi -p NAME` | Models from the selected Responses provider | [Profile-defined credentials](configuration.md#codex-profile-imports) |
| `mekugi codex` | Native OpenAI models | `codex login` with ChatGPT authentication |

Bare `mekugi` requires an explicitly configured custom Responses provider profile.
Mekugi flags go **before** `codex` or the remaining Codex arguments.

OS-level sandboxing has been removed; Codex's approval policy (human approval
and auto-review) and Mekugi's [remote-write/sudo guard](approvals.md#approvals)
apply. Use `--yolo` to bypass Codex approvals while keeping the interactive
remote-write and `sudo` guard. To disable Mekugi's
remote-write/sudo guarding and GPG passphrase entry while retaining Codex policy, set
`shell_guard = false` under `[features]` in Codex `config.toml` or pass `-c features.shell_guard=false`.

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
Ctrl-C cancels the startup wait. Use explicit headless execution below for automation;
redirected ordinary launches and stock CLI subcommands are not supported through Mekugi.
Mekugi needs JavaScript `exec`. Custom Responses endpoints require a [profile import](configuration.md#codex-profile-imports).
`--oss` remains unsupported.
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
Headless supports the same native collaboration and child preloads as the interactive client. Main uses native
waits for required child outcomes; after Main completes, shutdown joins its owned
runtimes. Questions/approvals fail; Ctrl-C stops the family. Stdout
JSONL contains private host messages and a completion event;
diagnostics go to stderr. Run/shutdown failure exits nonzero.

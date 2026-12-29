# Configuration and metrics

## Which file to edit

For ChatGPT, [sign in with Codex](../../README.md#quick-start) and run
`mekugi codex`. You don't need to create any settings files.

| To change | Where |
| --- | --- |
| Terminal and headless defaults | [Mekugi settings](#mekugi-settings) |
| Codex defaults and shell guard | `$CODEX_HOME/config.toml` |
| A named provider such as `work` | `$CODEX_HOME/work.config.toml` |
| Browser connections and tokens | [Manage machines](remote.md#browser-ui) |

`CODEX_HOME` defaults to `~/.codex` on the machine running the agents.
For a one-time change, use [launch flags](launch.md#start-mekugi) instead.

## Codex profile imports

### Add a custom Responses provider

Create `~/.codex/work.config.toml` (or `$CODEX_HOME/work.config.toml`).
Replace the model ID and API base URL with your provider's values.
This example uses the Responses API over HTTP and a key from the
environment. It does not require a ChatGPT login.

```toml
model = "your-upstream-model"
model_provider = "custom"

[model_providers.custom]
name = "Custom Responses"
base_url = "https://provider.example/api/v1"
env_key = "CUSTOM_API_KEY"
```

`work` is the file's profile name. `custom` is the provider ID and must
match the suffix in `[model_providers.custom]`. The value of `env_key` is
the **variable name**, not the secret. Set `CUSTOM_API_KEY` privately:

- **Terminal:** export it in the shell that launches Mekugi, then run
  `mekugi -p work` in the project directory.
- **Browser:** set it in the environment that starts the **native server**,
  not just `mekugi web` or the connector. If the server is already running
  without it, [restart it](remote.md#server-and-remote-control) from that
  environment when ready to disconnect clients. In **New thread**, select
  the profile for `custom` before choosing the model.

[Verify a first turn](../../README.md#verify-your-first-turn) before tuning.
For the browser, the [model picker](../contracts/provider-routing.md#boundary-contract)
uses the provider's model catalog. It does not substitute OpenAI models.

### Optional profile settings

- Above `[model_providers.custom]`, set `model_reasoning_effort`,
  `model_context_window` or `model_auto_compact_token_limit` only if
  needed. Use values supported by the chosen model.
- In `[model_providers.custom]`, `wire_api` defaults to `"responses"`
  and `requires_openai_auth` defaults to `false`. Set
  `supports_websockets = true` only for providers that support Responses
  over WebSocket.

### Selection and resume

`mekugi codex -p work` and `mekugi --profile work` also load the file.
For [headless automation](launch.md#headless-execution), use
`mekugi headless --yolo -p work < prompt.txt` only when bypassing approvals
is appropriate. Profile names contain only ASCII letters, digits,
underscores and hyphens. Missing, malformed or non-regular files fail
before inference without printing their contents.

The app server reads the file when it starts a session. Profile values
override base and project settings. Explicit CLI settings take precedence,
subject to managed policy. Relative paths use the launch directory.
Mekugi does not rewrite the profile, credentials or model catalogs.
Settings saved through Codex still target its ordinary user settings.
Imported presets are protected against changes that would have no effect.

- **Running sessions:** the profile and caller environment stay fixed.
  Children, side threads and forks inherit them. Reattaching with the same
  profile keeps the running settings; a different profile is rejected.
- **Resuming a stopped session from the CLI:** Mekugi rereads the file.
  Imported fields override saved settings. Resume hints include the
  profile name, never its expanded values. For the browser, see
  [reopening after a server restart](remote.md#browser-ui).

Custom providers keep their model IDs and use the configured Responses
endpoint directly. Supply the provider ID and base URL in the profile or
explicit overrides. Other provider fields merge with Codex settings.
Codex manages authentication, caching and refresh for environment keys,
literal keys, auth commands and requested managed login. Unknown model
IDs need no built-in discovery or OpenAI login. Prices remain unknown
for custom routes.

Static and remote catalogs retain their metadata except for the required
stock JavaScript execution mode. AWS signing, gateway OAuth, incompatible
managed policy and built-in OpenAI remote catalog overrides are unsupported.
Without a profile, `mekugi codex` retains native OpenAI and stock tools,
including web search. See the [routing contract](../contracts/provider-routing.md).

## Mekugi settings

The terminal and headless launchers read this optional file at startup
and never rewrite it. Use `$XDG_CONFIG_HOME/mekugi/config.toml` on Linux
(default `~/.config/mekugi/config.toml`) or
`~/Library/Application Support/mekugi/config.toml` on macOS.

For example, to show excerpts instead of child summaries, set:

```toml
[features]
child_reply_summary = false
```

To enable summaries for just one launch, run:

```sh
mekugi --child-reply-summary codex
```

Feature flags override file values, which override the
[built-in defaults](#options). Missing files, sections and keys are fine.
Unknown keys or non-boolean feature values stop startup without printing
the file. Under `[features]`, use `debug` and `child_reply_summary`.

A bare boolean flag means true. Use `--debug=false` or
`--child-reply-summary=false` to disable a feature. The last value wins.
Put Mekugi flags before `codex` or `--`; arguments after the delimiter
belong to Codex. Overrides apply to that invocation and its children and
appear in the printed resume command. They don't change the file or saved
session settings. A fresh launch or resume reads the current file again.

Shell guarding is configured by Codex, not by Mekugi. If you previously set
`shell_guard` in Mekugi's settings, remove it from that file. The guard
defaults to on in interactive sessions. To turn it off, set
`shell_guard = false` under `[features]` in `$CODEX_HOME/config.toml`
(default `~/.codex/config.toml`), or run:

```sh
mekugi codex -c features.shell_guard=false
```

Child replies normally begin with a short authored summary followed by
supporting details in the same response. Main shows the full summary;
**Open reply** shows details without repeating it. Full-copy actions keep
the original response. Plain or malformed replies fall back to excerpts.
Disabling summaries also omits the child-authoring rule. Neither option
adds a summarization request or changes parent input or child transcripts.

To set a service tier for one model, add a separate section:

```toml
[service_tiers]
"gpt-6-astra" = "fast"
```

Use exact model IDs. Valid tiers are `auto`, `default`, `fast` (sent as
`priority`), `priority` and `flex`, subject to provider support. `/tier`
overrides the default for that thread and model during the invocation.
The composer shows the effective tier; `/session` shows the tier returned
by the provider.

## Options

| Flag | Default | Purpose |
| --- | --- | --- |
| `--ansi-faint` | `auto` | Detect mosh; `on` for faint, `off` for muted |
| `--child-reply-summary` | `true` | Show child summaries in Main |
| `--capture-output PATH` | Disabled | Append sanitized JSONL metrics |
| `--debug` | `false` | Record private [diagnostic evidence](../contributing/development.md#diagnostics) |

The boolean defaults above apply when no matching [feature setting](#mekugi-settings) exists.
Use `--ansi-faint=off` if a multiplexer hides mosh.

Native output deduplication is automatic. The `/session` Features tab shows net
saved bytes and estimated tokens across model requests; full results stay in
history and the UI. See the [projection contract](../../mekugi-tui/backends/codex/SPEC.md#output-deduplication).

## Metrics

For a local history report without starting a session or reading rollouts:

```sh
mekugi metrics features --since 72h
mekugi metrics features --since 7d --group-by model
```

The default window is 72 hours, by turn end time. Each row shows its total,
the number of session families using it and the largest single family's
contribution. Resumed turns and delegates count toward the original family.
Root and agent outcomes are per turn, not assessments of answer quality.
Grouping attributes operations to the turn's first responding model and
tokens to the model on each response. Zero rows are omitted. Cache rates
use only inputs with an explicit cached-token count, including zero.
Coverage counts those responses against all observed responses. MCP
outcomes separate approval decisions from tool and transport errors.
Script failure counts use runtime results. Their categories are estimates
based on diagnostics, not structured exception types.

Only new, settled, non-ephemeral turns are recorded, excluding internal
sessions and private reviewers. The server writes one private snapshot per
turn under `$CODEX_HOME/feature-use/v1` (default `~/.codex/feature-use/v1`).
These files contain timestamps, session and thread IDs, client, model and
server names, outcomes and counts. No message, command, file path, tool
argument or error body is saved here. History is best effort and independent
of rollout retention. Delete the directory to clear it.

`/session` shows launch-wide observed usage, coverage, and request timing.
Its Features tab compares the displayed thread's use of model-facing
features with the sum over all of its descendant agents. Each family lists
its total beside the uses and failed attempts within it: compactions,
spawns and their preloads, delegate final-answer edit ranges, `send_message`
and `btw`, `wait_agent` all mode and output deduplication.
Left/Right or Tab switches tabs; Up/Down/PgUp/PgDn scrolls, `r` refreshes,
and Esc closes. In the browser, open Features in **Session details**.
Launch totals do not restore; the roster retains thread
usage. Throughput divides reported output tokens by measured provider request
time, excluding tools and idle time. Missing measurements stay unavailable.
Costs are reference API estimates, not subscription charges or billing figures.

```sh
mekugi --capture-output capture.jsonl codex
```

Captures exclude prompts, patches, and credentials.

## Troubleshooting and integrations

- **Instructions:** wrapped sessions disable `/goal`.
  In a trusted local workspace with a project or global `skills-mgr` selection,
  the manager's catalog replaces Codex's stock skill catalog. Catalog conditions
  can run external commands, so trust only workspaces you control.
  You can disable the `skills-mgr` catalog injection hook for Mekugi and remove
  the old `skills.include_instructions = false` workaround. Set it to `false`
  only if you want to hide the automatic catalog.
  See [guidance](../reference/agent-guidance.md).
- **Recovery:** see [compaction](sessions.md#compaction-and-recovery).
- **Frontend commands:** native `mekugi-app-server` (`codex-arg0`) helpers run
  through stock execution. JavaScript plugin loading has been removed;
  existing plugin files are left untouched.
- **Environment:** Startup errors print before Codex;
  session failures show commentary/stderr. Finish sessions before replacing older
  installations; preserve unrelated settings/authentication.

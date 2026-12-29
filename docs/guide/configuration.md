# Configuration and metrics

## Which file to edit

If you use ChatGPT, [sign in with Mekugi](launch.md#account-commands) and
run `mekugi codex`; no settings file is required. When you do customize
Mekugi, each layer lives in its own place:

| To change | Where |
| --- | --- |
| Terminal and headless defaults | [Mekugi settings](#mekugi-settings) |
| Codex defaults and shell guard | `$CODEX_HOME/config.toml` |
| A named provider such as `work` | `$CODEX_HOME/work.config.toml` |
| Browser connections and tokens | [Manage machines](remote.md#browser-ui) |

`CODEX_HOME` defaults to `~/.codex` on the execution machine. For a one-off
change, pass [launch flags](launch.md#start-mekugi) instead of editing a
file.

## Codex profile imports

### Add a custom Responses provider

Create `$CODEX_HOME/work.config.toml` (typically `~/.codex/work.config.toml`)
with your provider's model ID and API base URL. This minimal profile uses
the Responses API over HTTP with a key from the environment, so no ChatGPT
login is needed:

```toml
model = "your-upstream-model"
model_provider = "custom"

[model_providers.custom]
name = "Custom Responses"
base_url = "https://provider.example/api/v1"
env_key = "CUSTOM_API_KEY"
```

Here `work` is the profile name (from the filename) and `custom` is the
provider ID, which must match the `[model_providers.custom]` table suffix.
`env_key` names the **environment variable**, never the secret itself.
Provide `CUSTOM_API_KEY` privately where the runtime will read it:

- **Terminal:** export `CUSTOM_API_KEY` in the shell that launches Mekugi,
  then run `mekugi -p work` from your project directory.
- **Browser:** export `CUSTOM_API_KEY` in the environment that starts the
  **native server**, not just `mekugi web` or `mekugi connector`. If the
  server is already running without it,
  [restart the server](remote.md#server-and-remote-control) from that
  environment once you are ready to disconnect clients. In **New thread**,
  select the `work` profile (shown by provider ID `custom` and base URL)
  before choosing a model.

[Verify a first turn](../../README.md#verify-your-first-turn) before tuning
further. In the browser, the
[model picker](../contracts/provider-routing.md#boundary-contract) uses the
selected provider's model catalog and never falls back to OpenAI models.

### Optional profile settings

- At the top level (above `[model_providers.custom]`), set
  `model_reasoning_effort`, `model_context_window`, or
  `model_auto_compact_token_limit` only when needed, using values your
  model supports.
- Inside `[model_providers.custom]`, `wire_api` defaults to `"responses"`
  and `requires_openai_auth` defaults to `false`. Set
  `supports_websockets = true` only if the provider supports Responses over
  WebSocket.

### Selection and resume

`mekugi codex -p work` and `mekugi --profile work` load the same file. For
[headless automation](launch.md#headless-execution), run
`mekugi headless --yolo -p work < prompt.txt` only where bypassing approvals
is safe. Profile names allow only ASCII letters, digits, underscores, and
hyphens; missing, malformed, or non-regular files fail before inference
without printing their contents.

The app server reads the profile when starting a session. Precedence runs
from managed host policy down through explicit CLI flags, the imported
profile, and finally base or project settings, with relative paths resolved
from the launch directory. Importing a profile never rewrites the file,
credentials, or model catalogs. Settings saved through Codex still target Codex's
ordinary user file, and imported presets are shielded from changes that
would have no effect.

- **Running sessions:** the profile and caller environment stay frozen for
  the session and are inherited by children, side threads, and forks.
  Reattaching with the same profile keeps the running settings; a different
  profile is rejected.
- **Resuming a stopped session from the CLI:** Mekugi rereads the profile
  file so imported fields override saved settings (explicit CLI flags still
  win). Resume hints print the profile name, never its expanded contents.
  For the browser, see
  [reopening after a server restart](remote.md#browser-ui).

Custom providers keep their own model IDs and hit the configured Responses
endpoint directly. Supply the provider ID and base URL in the profile or
explicit overrides; remaining provider fields merge with Codex settings.
Codex handles authentication, caching, and refresh for environment keys,
literal keys, auth commands, and requested managed login. Unknown model IDs
need neither built-in discovery nor an OpenAI login, and prices remain
unknown on custom routes.

Static and remote catalogs retain their metadata apart from the required
stock JavaScript execution mode. AWS signing, gateway OAuth, incompatible
managed policy, and built-in OpenAI remote catalog overrides are
unsupported. Without a profile, `mekugi codex` keeps native OpenAI and
stock tools, including web search. See the
[routing contract](../contracts/provider-routing.md).

## Mekugi settings

The terminal and headless launchers read this optional file at startup and
never rewrite it: `$XDG_CONFIG_HOME/mekugi/config.toml` on Linux (default
`~/.config/mekugi/config.toml`) or
`~/Library/Application Support/mekugi/config.toml` on macOS.

For example, to show excerpts instead of child summaries by default:

```toml
[features]
child_reply_summary = false
```

To turn summaries back on for a single launch:

```sh
mekugi --child-reply-summary codex
```

CLI flags override file settings, which in turn override the
[built-in defaults](#options). Missing files, sections, and keys are fine,
while unknown keys or non-boolean feature values stop startup without
printing the file. Valid `[features]` keys are `debug` and
`child_reply_summary`.

A bare boolean flag means `true`; pass `--debug=false` or
`--child-reply-summary=false` to disable a feature, with the last flag
winning. Put Mekugi flags before `codex` or `--`, since anything after the
delimiter goes to Codex. CLI overrides apply to that invocation and its
children and carry into the printed resume command without modifying the
config file or saved session settings; a fresh launch or resume rereads the
file.

Shell guarding is owned by Codex, not Mekugi. If an older Mekugi settings
file still sets `shell_guard`, remove it from there. The guard is on by
default in interactive sessions; to disable it, set `shell_guard = false`
under `[features]` in `$CODEX_HOME/config.toml` (default
`~/.codex/config.toml`), or pass:

```sh
mekugi codex -c features.shell_guard=false
```

Child replies normally open with a short authored summary followed by
supporting details in the same response. Main displays the full summary and
**Open reply** shows the details without repeating it, while full-copy
actions preserve the original response and plain or malformed replies fall
back to excerpts. Disabling summaries also drops the child-authoring rule.
Neither setting adds a separate summarization request or alters parent
input or child transcripts.

To set a default service tier for a specific model, add a `[service_tiers]`
table:

```toml
[service_tiers]
"gpt-6-astra" = "fast"
```

Keys must be exact model IDs. Valid tiers are `auto`, `default`, `fast`
(sent as `priority`), `priority`, and `flex`, subject to provider support.
`/tier` overrides the default for that thread and model during the current
launch; the composer shows the effective tier and `/session` shows the tier
returned by the provider.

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

Invocation rows appear when used:

- `helper.*` counts local [shell helpers](agent-tools.md#wrapped-session-helpers)
  at command exit. Two runs of `mcat` in a loop count twice. A quoted name
  or a skipped command doesn't count.
- `js.*` counts `fs` and `utils` methods, `ui` and `ui.help`.
- `tool.cd`, `tool.title`, `tool.repair` and `tool.schedule_wakeup` count
  attempts, not successes. Repair means an `exec` with a parsed `recover`
  directive. Resuming a scheduled turn does not count as another request.
- `ui.*` counts each component tag in a valid UI block, including answers,
  scripts, async messages and question previews. A mapped template counts
  once per authored tag, not once per data row or screen update.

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
  can run external commands only in the trusted directory. Changing
  directories keeps managed inventory without extending that trust.
  A trusted `CwdChanged` hook receives `previous_cwd` and `cwd` and can
  supply destination context before the next model request. A shell
  override or no-op doesn't trigger it. It doesn't rerun `SessionStart`.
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

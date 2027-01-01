# Providers

Use native OpenAI models through `mekugi codex` with
[ChatGPT sign-in](../../README.md#quick-start), or point Mekugi at another
Responses endpoint by
[adding a custom provider profile](configuration.md#codex-profile-imports).

## Custom Responses providers

Define the provider and default model in `$CODEX_HOME/NAME.config.toml`,
then launch with `mekugi -p NAME`. In the [browser UI](remote.md#browser-ui),
choose **Profile** before **Model** when starting a new thread so model
listing and startup stay scoped to that provider.

Supply the endpoint's client credential through a native authentication
command or its configured environment variable. For browser sessions, set
that variable in the environment of the **native server**, not the web
host. Model IDs and capabilities come directly from the provider; Mekugi
does not maintain a replacement multi-provider catalog or pricing table, so
unknown prices stay unknown.

A configured Responses endpoint is not a promise of support for every model,
reasoning format, image or auxiliary tool. Unsupported operations retain the
provider's error. CLIProxyAPI integration and release-specific validation are
not yet provided.

## Gemini Web session context

Mekugi defaults to Gemini’s **Task** (Work) mode for new threads, including
prompts with images, and also supports **Chat** mode when selected on a new
thread. Task has no thinking-level selector; Chat exposes **Low**, **Medium**,
and **High** thinking levels on non-Auto models (defaulting to Low). Resuming
a thread keeps the mode chosen when it was started.

The model picker reads the selected account's current catalog. Mekugi
checks which model answers before showing output. It cancels an unexpected
substitution instead of accepting a downgrade. An exhausted account waits
for the reported reset. Stop cancels a pending retry or the active remote
generation. Mekugi won't resubmit after a tool may have run or output
has appeared. If the stream stalls, Mekugi can recover a completed reply
that Google saved for the same request and model. Recovery needs the
reply IDs from the stream and skips turns with a confirmation prompt.
A stall error doesn't mean Google lost the reply. Quotas are percentages
**remaining**.

With **Mekugi context** on, Google receives the same workspace context
Codex prepares on the execution machine: applicable standing instructions,
trusted hook output, environment facts and the skill catalog. Which files
are read depends on your project and configuration, including the hooks in
`.codex`. Review these sources, including any private sections. This
does not include Codex model or permission instructions. Mekugi still
enforces permissions locally.

The full context goes with the first request and after a reset, not with
every follow-up. On resume, hooks run again, but Mekugi skips unchanged
guidance the current Google conversation already received.
A per-turn ticket routes [Mekugi Devbox](remote.md#gemini-web) calls
to this thread. Google can see the available tool namespaces and
the results returned to Gemini. One connection covers the MCP servers
enabled for the turn. They need no separate Google connection.
The transcript keeps your original message.

Gemini Web uses Codex’s `model_context_window` and
`model_auto_compact_token_limit` settings. The 1,000,000-token maximum
is not the default. For example, a 320,000-token window gives you 304,000
usable tokens and a default automatic reset threshold of 288,000 tokens.
A reset starts a new Google conversation in the same Mekugi thread.

Gemini Web does not report token counts. The context ring shows a local
estimate, not billed usage. Output tokens per second are unavailable.

To omit workspace context and disable local tools, turn off
**Mekugi context** before sending. That choice stays with the thread
on resume.
Google still receives your messages, explicit file and skill references,
selected reload sources and uploaded attachments. Google may retain what
you send.

# Providers

Use native OpenAI models with `mekugi codex`, or configure a custom Responses
provider through a [profile import](configuration.md#codex-profile-imports).

## Custom Responses providers

Run `mekugi -p NAME` with the provider definition and model in
`NAME.config.toml` under the admitted Codex home, or choose **Profile** before
starting a new thread in the [browser UI](remote.md#browser-ui) to scope model
listing and thread startup to that profile. Supply the endpoint's client
credential through its configured environment variable or native authentication
command. Model identities and available capabilities come from that provider;
Mekugi does not maintain a replacement multi-provider catalog or pricing table.
Unknown prices remain unknown.

A configured Responses endpoint is not a promise of support for every model,
reasoning format, image or auxiliary tool. Unsupported operations retain the
provider's error. CLIProxyAPI integration and release-specific validation are
not yet provided.

## Gemini Web session context

Mekugi uses Gemini’s **Task** (Work) mode for every model, including
prompts with images. It never switches to Chat. Task has no thinking-level
selector.

Mekugi checks the responding model before showing Gemini's reply. If
Gemini substitutes another chat model, Mekugi retries the requested one.
When usage runs out, the turn waits for the reported reset. Stop the turn
to cancel the retry. Mekugi won't resubmit after a tool may have run or
output has appeared. The sidebar shows the percentage **remaining**, not
the percentage used on Gemini's usage page.

In the Gemini ACP composer, turn off **Mekugi context** (`</>` icon)
before sending for a plain conversation. This skips the workspace path,
instruction files, Devbox request and turn ticket for the whole thread,
including when reopened. It does not change Google's Task mode.

Native Gemini threads do not have this opt-out. They send a turn ticket
for Devbox execution receipts. ACP with context enabled uses tickets for
wake-ups and messages. In both cases, the first prompt includes the
workspace path and sends the full contents of these files to Google,
including any private sections:

- `~/.agents/memories/CORE.md` and `~/.agents/memories/INDEX.md`
- `~/.codex/AGENTS.md`
- `AGENTS.md` in the selected workspace

ACP reads these files on the connector host and skips paths containing a
symlink. Native threads read them on the app-server host and skip symlinked
files, but follow symlinks in parent directories. Native threads also send
configured base instructions, the enabled skill catalog and `AGENTS.md` from
a custom Codex home, if present.

Review this context before using Gemini Web. Google can store it with the
message and show it in Gemini history. Mekugi shows only your prompt in the
live and reopened transcript.

# Providers

Use [ChatGPT sign-in](../../README.md#quick-start) with `mekugi codex` or
[add a custom Responses provider](configuration.md#codex-profile-imports).

## Custom Responses providers

Run `mekugi -p NAME` with the provider definition and model in
`$CODEX_HOME/NAME.config.toml`, or choose **Profile** before
starting a new thread in the [browser UI](remote.md#browser-ui) to scope model
listing and thread startup to that profile. Supply the endpoint's client
credential through a native authentication command or the configured
environment variable. For the browser, set that variable on the native
server, not the web host. Model IDs and capabilities come from the provider;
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

In the new Gemini composer, turn off **Mekugi context** (`</>` icon)
before sending for a plain conversation. This skips the workspace path,
instruction files, Devbox request and chat label for the whole thread,
including when reopened. It does not change Google's Task mode.

With context on (the default), each prompt asks Gemini to use Mekugi
Devbox and include a chat label in scripts. Google also receives a
one-turn ticket for [async delivery](remote.md#gemini-web).
Only the first prompt adds the workspace path and sends the full
contents of these files to Google, including any private sections:

- `~/.agents/memories/CORE.md` and `~/.agents/memories/INDEX.md`
- `~/.codex/AGENTS.md`
- `AGENTS.md` in the selected workspace

The paths refer to the connector host. Mekugi skips missing files and paths
that contain a symlink. Review the files before using Gemini Web. Google can
store them with the message and show them in Gemini history. Mekugi shows
only your prompt in the live and reopened transcript.

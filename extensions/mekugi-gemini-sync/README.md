# Mekugi Gemini Sync (Chrome Extension)

This Chrome extension reads Google session cookies (including `HttpOnly`)
to sync eligible accounts to the
[Mekugi connector](../../docs/guide/remote.md#gemini-web). Only sync
to a machine you trust. The sidebar shows each connected account's
remaining quota. New threads prefer available accounts with the most
five-hour quota left, then weekly quota.

**Prerequisite:** Before syncing, connect
[Mekugi Devbox](https://github.com/mekugi-harness/mekugi-mcp#3-connect-gemini-web)
on each paid Gemini account. Keep the existing app if connected.
Otherwise, in Gemini Web, open Settings → Connected Apps → Custom apps,
add your public MCP endpoint as **Mekugi Devbox**, and authorize it.
The extension cannot do this for you. One connection covers the tools
configured for an active Mekugi turn with workspace context enabled.

## Build & Install

```sh
just gemini-sync-extension
```

`just install` also builds and installs the unpacked extension to
`~/.local/share/mekugi/extensions/mekugi-gemini-sync` (or
`$XDG_DATA_HOME/mekugi/extensions/mekugi-gemini-sync`).

1. Open `chrome://extensions` in Chrome (or Chromium/Brave/Arc).
2. Enable **Developer mode**.
3. Click **Load unpacked** and select
   `~/.local/share/mekugi/extensions/mekugi-gemini-sync` (or
   `extensions/mekugi-gemini-sync/dist` from a source checkout).
4. Sign in to one or more Google accounts at `https://gemini.google.com`, open your Mekugi WebUI tab, click the **Mekugi Gemini Sync** icon, and click **Sync selected accounts**.
5. Once synced, **Auto-sync in background** keeps cookies fresh automatically on Google auth cookie rotations, when a Mekugi WebUI tab opens, and on a periodic fallback alarm (every 15, 30, or 60 minutes).

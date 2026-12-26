# Mekugi Gemini Sync (Chrome Extension)

Companion Manifest V3 extension that reads your signed-in Google session cookies (including `HttpOnly` cookies) and loads all eligible Gemini accounts (`/u/0`, `/u/1`, ...) into Mekugi WebUI in one click. Accounts with Mekugi Devbox MCP enabled are connected automatically, usage limits appear in the Mekugi sidebar, and new threads default to the account with the most combined 5-hour and weekly usage remaining.

**Prerequisite:** Before syncing, connect
[Mekugi Devbox](https://github.com/mekugi-harness/mekugi-mcp#4-connect-in-gemini-web)
on each paid Gemini account. In Gemini Web, open Settings → Connected
Apps → Custom apps, add your MCP endpoint as **Mekugi Devbox**, and
authorize it. The extension cannot set up that connection for you.

## Build & Install

```sh
bun run extensions/mekugi-gemini-sync/scripts/build.mjs
```

1. Open `chrome://extensions` in Chrome (or Chromium/Brave/Arc).
2. Enable **Developer mode**.
3. Click **Load unpacked** and select `extensions/mekugi-gemini-sync/dist`.
4. Sign in to one or more Google accounts at `https://gemini.google.com`, open your Mekugi WebUI tab, click the **Mekugi Gemini Sync** icon, and click **Sync selected accounts**.
5. Once synced, **Auto-sync in background** keeps cookies fresh automatically on Google auth cookie rotations, when a Mekugi WebUI tab opens, and on a periodic fallback alarm (every 15, 30, or 60 minutes).

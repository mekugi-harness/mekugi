# Server, connector and browser

Using the browser on the same machine? Start with the
[local Web UI quick start](../../README.md#local-web-ui). For remote access,
three roles split the work: the execution machine runs the native server and
connector, a trusted web host serves the UI and stores connector tokens, and
your browser connects to both.

## Server and remote control

The terminal UI starts the local server on demand, while a browser's first
connection expects the server to be running already. Run these commands on
the execution machine as the same OS user and with the same `CODEX_HOME` as
your [Mekugi login](launch.md#account-commands) or provider profile:

1. Run `mekugi server status` and check the **status line** (the command
   exits `0` even when it prints `status: stopped`).
2. Only if it is stopped, run `mekugi server restart` and check status
   again until you see `status: running (fresh)`. Leave a healthy server
   alone; a draining server cannot accept new turns.
3. After connecting,
   [verify a first turn](../../README.md#verify-your-first-turn). If an
   agent is driving setup, have it report the token file path without
   reading its contents, and enter the access token yourself.

The `revision` line identifies the running native server, not the CLI or
the binary currently on disk. A `-dirty` suffix indicates tracked changes
at build time. Unstamped builds report `dev`; older servers that omit the
field show `unknown`.

Restart waits for active turns to finish before starting the replacement.
Draining rejects new turns and disconnects clients when it finishes.
Restart also starts the daemon if it was stopped. Use `mekugi server stop` to
shut it down without a replacement. Attached clients do not relaunch a
server you explicitly stopped. Both commands accept `--timeout`
(default: 30s). If a turn is wedged, `--force` can interrupt it.

The default socket is `$CODEX_HOME/app-server-control/app-server-control.sock`,
with `CODEX_HOME` defaulting to `~/.codex`. Pass `--socket PATH` to manage
another private socket. Run stop and restart on the daemon’s machine: a
forwarded socket is not a local process target. Workspaces, models and
attachment paths also belong to the execution machine.

`just install` replaces the binaries and restarts a stale managed daemon
only if it is idle. If clients are connected or turns are active, use
`mekugi server restart` when ready.

For remote clients, run the connector on the execution machine with the
exact scheme, host, and port of the UI page (no path or trailing slash):

```sh
mekugi connector --origin https://ui.example.com
```

The connector listens on `127.0.0.1:7778` and prints the path to its token
file without printing the secret. By default that file is `connector/token`
beside the server socket; read it privately when configuring the browser and
keep the token out of URLs and logs. Pass `--token-file PATH` to use another
private file, `--socket PATH` to select another server, and repeat
`--origin` to admit additional UI origins. Origin checks supplement token
authentication; they never replace it.

Terminate WSS at a reverse proxy and keep the proxy-to-connector link on
loopback or a private network. Forward WebSocket upgrades and allow the
API's
[attachment request budget](../../mekugi-tui/apps/mekugi/internal/sessionapi/CONTRACT.md#attachment-input).
Browsers send control traffic directly to each connector rather than through
the web host, **but the web host still receives and saves connector
tokens**, so [protect the web host](#browser-ui) as carefully as the
connector.

Clients authenticate in the first control message, keeping credentials out
of URLs and upgrade headers. Send `SIGHUP` to the connector to rotate its
token; connections using the old credential drop immediately, and clients
update their saved token via **Replace token**. Closing the connector or a
browser leaves server-owned work running, whereas stopping the server ends
active work while leaving saved threads resumable.

If the server connection drops, the browser shows “Reconnecting…” and tries
to resume the selected thread. After an unexpected disconnect, the connector
can briefly relaunch a previously connected server, though it will not
override an explicit stop and a socket-only container relies on the host to
bring the server back. If recovery stops at “Disconnected”, check
`mekugi server status` on the execution machine, start the server if it is
stopped, then select the machine and choose **Retry now**. Restarting never
replays requests or restarts stopped work automatically. See the
[connector contract](../../internal/connector/SPEC.md)
for admission and deployment details.

## Browser UI

**Restrict access before sharing the UI.** Anyone who can reach the web host
can read its saved machine tokens. Keep the default loopback bind for local
use on a trusted machine; for remote access, require authentication at the
reverse proxy across the entire site (including its API) or limit network
access to trusted users. HTTPS encrypts traffic; it does not control who can
open the UI.

Start the web host locally or behind that proxy:

```sh
mekugi web --listen 127.0.0.1:7777
```

Open the UI at an origin allowed by the connector. No machine is
preconfigured: enter a machine name, the connector's **HTTP or HTTPS base
URL**, and its access token, then choose **Connect**. For example, if the UI
is at `https://ui.example.com` and the connector proxy is at
`https://agent.example.com`, enter `https://agent.example.com` as
**Connector URL**. The browser upgrades HTTPS to WSS automatically; do not
enter a `wss://` URL.

Add or remove machines from **Manage machines** (beside **Settings** at the
foot of the sidebar) or **Settings** → **Machines**. The web host stores
names, connector URLs, and tokens in a private file:

- Default: `$XDG_STATE_HOME/mekugi/web/machines.json` (`XDG_STATE_HOME`
  defaults to `~/.local/state`).
- Override: `mekugi web --machines-file PATH` inside a private, writable
  directory.

Reloading reconnects saved machines and restores the thread in the page
address. If saving fails, Mekugi warns you while keeping current connections
usable. Removing a machine deletes its token from the web host; to revoke
copies held elsewhere, rotate the connector token with `SIGHUP` as described
[above](#server-and-remote-control).

Install Mekugi using your browser's **Install app**, **Add to Dock** or
**Add to Home Screen** action, where supported. Installation requires HTTPS or
a localhost/loopback address. The installed app still needs the UI host and its
execution-machine connectors online.

With multiple machines, **All machines** shows threads from every machine.
In the sidebar and workbench, approvals come first and questions second.
The list adds up points for each thread. Higher scores come first, with
the most recently updated thread winning ties.

Active work scores more than waiting on a shell command, which scores
more than waiting for a retry or usage reset. Unread messages, scheduled
wake-ups and pins each add points, in that order. A due wake-up counts
until the server clears it. See the [Web UI spec](../../mekugi-webui/SPEC.md#current-approach-replaceable)
for the scoring rules.

For example, a pinned thread with a wake-up (35) ranks above an unread
thread (30). An unread thread with a wake-up (50) ties active work.

The first option in the sidebar’s machine menu shows the total number
configured. Opening a thread keeps the combined list.
Choose a machine when starting a new thread or use the footer to narrow
the list to one machine.

Open **Thread actions** beside the title or on a thread in either list
to pin or unpin, rename, fork, archive, close or delete it. You can rename
a listed thread without leaving the current one. Fork opens the new thread.

- **Mekugi:** Fork opens a new thread with the original history. Deleting
  a thread also deletes its spawned children.
- **Antigravity:** Fork opens a new session in the same workspace. Rename
  saves the name in Mekugi. Close ends the session, not its saved history.
- **Gemini:** Rename changes the Mekugi thread. Delete also requests
  deletion of the remote conversation. Fork, rewind and side threads
  are unavailable.

Archive and Delete ask for confirmation in the title menu. Archiving an
ACP thread hides it in Mekugi without closing the session. Other ACP
agents offer Fork and Close when supported. If an agent cannot rename
a thread, Mekugi stores the name instead.

**Ctrl+Shift+E** (**Cmd+Shift+E** on Mac) opens archive confirmation.
To change a shortcut, open **Settings > Shortcuts**, select the current
binding and press the new keys. Escape cancels. Changes apply in this
browser. Archiving keeps the transcript and sidebar open.

When a question or approval arrives, a notification shows the thread,
machine, and reason. Select the card to open the thread.
Dismissing a notification leaves the request and its sidebar bell intact.

For desktop alerts, select **Enable browser notifications** (the bell at
the top of the sidebar) and allow notifications for the site. Keep Mekugi
open on HTTPS or localhost. Select an alert to return to the thread.
In-app notifications work even if the browser blocks desktop alerts.

A dot marks unread activity. Open the thread from the list or switcher
to jump to the first unread message. Select **Latest** to follow new
output again. Opening the thread or interacting with its transcript or
composer clears the dot. The Web UI host saves pins and read
status in `thread-state.json` beside the machines file. Reserve that name
for thread state when choosing a custom machines file.

Select a workspace to include worktrees under `.worktrees/`,
`.claude/worktrees/`, `.codex/worktrees/`, and `.git/worktrees/`. Expand
the workspace to filter by one worktree. The new thread picker hides these
worktrees from suggestions. You can still enter a path directly.

Search for a title or path, or use **Working** and **Needs attention** to
find active work, pending approvals, questions and errors. The last known
list stays visible if a connection drops. **Retry now** reconnects without
replaying requests.
If the connector rejects a token, select **Replace token**.

Open a thread to continue it. Select the machine name above the conversation
to return to its thread list. On phones, the sidebar cards are the home
screen. Tap **Threads** to open the full workbench with search and filters.
A green spinner marks running threads in both lists.
**Ctrl+K** (**Cmd+K** on Mac) searches machines, threads and actions.
If a link names an unknown machine, choose a machine explicitly.

**New thread** opens a draft on the last selected machine, even if it is
offline. Change the machine above the composer before sending.
Workspaces, profiles, models and attachment paths belong to that machine.
Choose **Profile** before **Model** to use a
[profile import](configuration.md#codex-profile-imports) for the model list
and the new thread. The picker shows the provider key and base URL. When
profiles share a provider, their file names appear in parentheses without
`.config.toml`. The default matches the provider in `config.toml`, preferring
a matching file name. If no profile matches, the machine uses `config.toml`
with `openai` as the default provider.

The profile applies when starting a thread. After a server restart,
reopening it uses the saved provider key. If only the profile defines that
provider, reopening may fail. Profiles with the same key can also have
different settings that the key alone cannot restore.

Unsent drafts stay on their original machine and thread in this
tab until you reload or close it.
Use **+** beside the draft to attach files or host paths, open presets or
start a shell command. Attachments keep their order, with up to 32 MiB of
decoded uploads per message. In Codex threads, files such as archives and
movies are saved privately on the execution machine for session tools.
Audio-capable models receive supported recordings directly. With hosted
video support, Mekugi also uploads the video to the thread's provider so
the model can inspect it. ChatGPT-authenticated Codex threads and other
routes without hosted video support pass the local path to the model.
Tools can read the file, but the model does not receive native video.
Session files are temporary. Keep the originals.

As in the terminal, `/`, `@` and `$` complete
commands, files and skills. In New Thread and Main, `$` also finds presets
by label. Selecting one inserts its text without sending. New Thread uses
the selected workspace or machine defaults if none is selected.
A leading `!` runs shell input. Enter sends or steers, and Tab queues while
Main works. Presets saved on the execution machine
are shared with the terminal [composer](terminal-ui.md#composer).
Enter [sudo passwords and GPG passphrases](approvals.md#approvals) over
HTTPS or loopback, or use the terminal. Other secret questions stay
terminal-only. For questions asked while the agent works,
you can [answer a subset and return to the rest](terminal-ui.md#answering-questions).

Focus a new or existing draft and press **Ctrl+Shift+Space** or choose
**Dictate**. On Mac, use Control, not Command. Press the shortcut again
to stop and edit without sending.

Focusing a Codex draft can open a ChatGPT connection for up to 10 seconds.
This does not activate your microphone or start transcription. If the
connection expires, Dictate connects normally.

Allow microphone access on HTTPS or localhost. The composer shows your
words, microphone level and elapsed time as you speak. You can speak when
recording starts, even while the provider connects. Audio stays in memory
until the provider is ready. Canceling discards any unsent audio.

- **×** or Esc discards the preview and keeps the original draft.
- **□** or Enter stops recording. Edit the preview while the final words
  arrive. If the provider revises text you changed, Mekugi keeps your edits
  and shows the final transcript for comparison.
- **↑** stops recording and sends the draft once the final text arrives.
  Commands beginning with `!` or `/` stay in the editor for review.

Recording stops after 3 minutes and 20 seconds without sending the draft.
Canceling cannot recall audio already streamed to the provider.

- Codex uses ChatGPT sign-in on the OpenAI profile. The profile must
  allow `in_app_dictation`.
- Antigravity uses the signed-in default CLI account on the connector
  machine. Sign in there with `agy login`. When you dictate, the connector
  runs `agy server start` if the shared server is stopped. While you see
  “Starting AGY server…”, the browser buffers any recorded audio until
  transcription is ready. The shared server runs separately from
  the chat's ACP process and stays up after dictation.
- Gemini sends audio to Gemini Web speech recognition using the selected
  account for a new draft or the conversation's account when reopening.
  No other provider takes over if that account is unavailable.

Other ACP agents do not support dictation.

Allow WebSocket upgrades for `/api/dictation` through the connector proxy.

Type `@` to browse a listed workspace, then type to filter the files.
For a new workspace, enter the path after `@` and select **Attach path**.
Mekugi checks the path when the thread starts. Type `- `, `1. ` or `> `
to format a list or quote. Shift+Enter continues it. A blank item ends it.

Choose **Tool activity** in **Display settings** or **Settings → Conversation**.
**Auto** groups successful reads, searches, lists, inspections and skill
lookups. **Compact** groups all successful tool calls. **Expanded** shows
each call inline. Running work, failures and approvals stay visible.
Open a summary to see individual calls and their output. Groups stay within
one agent, turn and working directory. Your browser remembers the setting.

In **Auto**, successful MCP output starts collapsed, even for one line.
Errors stay visible. **Timestamps** defaults to **Always**. Choose
**On hover** or **Off** to show fewer timestamps.

Tool and thought icons appear without labels by default. Turn on
**Event labels** in either menu to show labels like **Ran** and **Thought**.
Select a tool row to expand its source, arguments and result, or output.
Hover over the row for a line count. If a row has both source and output,
use the output button to expand the output separately.

Select an event row to inspect it. Select an image to open it on the page.
Scroll over the image with two fingers or use the mouse wheel to zoom.
Drag or use the arrow keys to pan. Double-click to reset the view.
You can also use **+**, **-** and **0** to zoom in, zoom out and reset.
Press Escape or click outside the viewer to close it.
Select an attachment row to see the saved text or image, even
after reopening the thread. Agent messages and context resets can include
shorter previews. Unavailable attachments stay labeled with their source.

**Live Diff** previews filesystem edits while the agent writes them.
Turn it off in **Display settings** to hide drafts without hiding
**Saved Diff**. In **Changes**, **By turn** opens the latest turn with
edits. Expand earlier prompts to compare each turn with its own starting
point. **All changes** shows the cumulative result, including files outside
the workspace. Filter by caller in either view.

Use **Show changes** inside a file to see each original patch in order.
This also works if the edits cancel each other out within a turn.
Copy the ID beside a patch to refer to that edit. Completed edits and
commands also keep their own changes in Details. See
[what gets captured](agent-tools.md#captured-changes).

The line above the composer and each row in **Agents** show what the agent
is thinking about, taken from its latest reasoning summary. Agents without
summaries show the current action instead. While an agent waits, the line
shows its next action if supplied, for example “I'll compare SSD writes.”
Otherwise a command wait names the command, such as `Waiting for cargo test`.
Agent waits, retry notices and `Waiting for model response` also temporarily
replace the summary. The composer line adds elapsed time and connection
problems. After 30 seconds without activity it shows how long
the thread has been quiet. Hover over the ring beside the model or focus
it with Tab to see the percentage and token count. A dashed ring means
usage is unavailable.

Active processes stay above the composer, with **Stop** for each process.
`/ps` points you to that dock. Select the thread title (the info button on a
phone) to open **Session details**. It shows thread usage and a **Features**
breakdown for the selected thread and its descendants.
Web links open in a new tab, while
Markdown file and command output links open details from a connected live
thread on the selected execution machine.

Select text in the conversation or details and choose **Reference** to
insert it into the current answer or note. Focus the composer instead to
attach the selection to your message. In a native thread, **Ask in /btw**
sends the selection as a side question immediately, leaving drafts alone.

`/btw QUESTION` opens a separate answer dock. Repeat `/btw` for a follow-up.
`/oneoff TASK` opens a work-capable fork with Main's current model and
reasoning effort and a separate draft. Switch between **Main** and **One-off**
without submitting either draft. Closing either deletes its temporary
thread. Starting another One-off asks before deleting the previous fork.
Both forks use Main's conversation as reference without continuing its work.

The latest finished reply can offer optional next steps. For example,
select **Deploy to staging** to send that request in the same thread.
Your draft and attachments stay in the composer. If a Gemini suggestion
would send more than its label, review the full message and select
**Send**. Ignoring the suggestions does nothing. Once another turn
starts, the earlier actions are no longer available.

Use **Edit** on a queued message to move it into the composer. If the
composer already has a draft, confirm before replacing it. **Steer**
sends just that message into the current turn.

Rejected submissions offer **Retry intact**, **Edit**, and **Discard**.
Retry reuses the original attachment snapshots. Recovery belongs to the
originating thread. A refused first message leaves the opened thread
available with its draft.

Closing the page or disconnecting a machine leaves its work running. Use
**Thread actions > Archive** or type `/archive` to stop active native work and
archive the thread after confirmation. If a request loses its acknowledgement,
check that machine's state before resubmitting. The browser does not retry
mutations automatically.

Source checkouts need `just webui` before embedding browser assets. See
[development checks](../contributing/development.md#build-and-test) and the
[browser specification](../../mekugi-webui/SPEC.md).

## Gemini Web

Gemini Web is a native provider. You don't need a ChatGPT login, Codex
profile or ACP agent. Review
[what goes to Google](providers.md#gemini-web-session-context)
before starting.

1. Create a private token file (mode `0600`) containing a dedicated random
   secret of at least 32 printable, non-space ASCII characters (either the
   raw token or `MEKUGI_TURN_BRIDGE_TOKEN=<secret>`). Remove any Gemini
   entry from the ACP config and start the connector as the native server's
   OS user with `--gemini-web` and the private turn bridge flags, binding
   the bridge to the host's Tailscale IP (not a wildcard):

   ```sh
   mekugi connector --gemini-web \
     --turn-bridge-listen "$TAILSCALE_IP:8765" \
     --turn-bridge-token-file ~/.config/mekugi/turn-bridge.env \
     --origin https://ui.example.com
   ```

   The connector supervises the sibling `mekugi-app-server
   --turn-bridge-listen` process with isolated `CODEX_HOME` and passes
   `MEKUGI_TURN_BRIDGE_TOKEN` only to that child. Allow only the gateway
   to reach that port and never expose it to the internet. (You can still
   run `mekugi-app-server --turn-bridge-listen` standalone if you prefer a
   separate service.)
2. [Configure the MCP gateway](https://github.com/mekugi-harness/mekugi-mcp#setup)
   with the private bridge URL and token. In each paid Google account,
   authorize the **public** gateway endpoint once as **Mekugi Devbox**
   under **Settings → Connected Apps → Custom apps**. Keep existing
   connections. Do not enter the bridge URL or its token in Google.
   Keep Bun on the server and connector's `PATH`. Run both as the
   same user with the same Google cookie file. Treat it as a password.
3. [Sync the accounts](../../extensions/mekugi-gemini-sync/README.md)
   and open **New thread**. Choose the project, **Gemini** and a model
   from the selected account. The default account has the most remaining
   five-hour quota, then weekly quota. Threads stay on their account.

Local tools require an active Mekugi turn with **Mekugi context** on.
A chat opened directly in Gemini cannot run them. The selected project,
MCP servers, execution rules and approvals come from that turn. Configure
servers in Mekugi, not as additional Connected Apps. Commands, changes,
interactive answers and questions use the ordinary thread transcript.
A wake-up requires an accepted scheduling call and a running managed
daemon. A time in an answer doesn't set a timer.

Use `/autocompact TOKENS` (for example `500k`, `1m`, or `default`) in native Codex or Gemini Web threads to live-update the session context limit up to the active model's limit (1M for Gemini Web; unavailable on ACP/AGY threads). Use `/compact` to start a new remote conversation without losing
the local history. Mekugi reloads the selected sources and requests
deletion of the previous conversation. Reopen threads through Mekugi,
not by editing the conversation on Google.

## ACP agents and Antigravity (agy)

`mekugi connector` can also bridge local Agent Client Protocol (ACP) stdio
agents to the browser UI over `/api/acp` using the same origin allowlist and
bearer token as `/api/control` (no extra ports). ACP threads appear in the same
sidebar and quick switcher as native Codex threads, marked with their backend
icon and sharing pin and unread state.

### Antigravity (`agy`) and custom ACP agents

- **Automatic `agy` support**: when `agy` is on `PATH`, `mekugi connector`
  automatically enables Antigravity (`agy acp --process-per-session`) with
  Mekugi's built-in localhost Code Mode MCP (`mekugi-app-server --code-mode-mcp`),
  giving `agy` sessions structured JS edit/command receipts, inline figures,
  environment facts, and auto-review with human approvals. Pass
  `--acp-agy=false` to disable it.
- **Additional stdio ACP agents**: pass `--acp-config PATH` pointing to a JSON
  config file defining `agents` (each with `id`, `label`, `kind`, `command`,
  and optional `args`, `defaultCwd`, `mcpServers`, `autoReview`, and context
  window overrides).
- **External MCP and figures overrides**: pass `--acp-mcp-url URL` (with
  optional `--acp-mcp-token-file PATH`) to connect `agy` to an external
  ACP-compatible Code Mode helper instead of the built-in one. The
  turn-only Gemini gateway cannot serve ACP. Use `--acp-figure-dir PATH`
  to override the directory for receipts and historical figure files.

### Feature scope compared to native Codex

ACP support is browser-only and exposes a **subset** of Mekugi's native Codex
features:

- **Available for ACP sessions**: unified multi-machine thread list, backend
  selection in **New thread**, server-owned sessions across reconnects,
  paginated history loading, live approvals, message queueing and steering,
  turn cancellation, model/config pickers and usage display (when reported by
  the agent), and interactive answers. Antigravity supports structured
  execution receipts, async questions and messages through Code Mode.
  Agents that advertise audio input receive audio directly. Agents that
  accept embedded files can receive other binary uploads, including video,
  as resources. ACP's pending queue holds up to 5 MiB of encoded messages.
  Send larger files when the agent is idle.
- **Native Codex only**: terminal UI (`mekugi-tui`) and headless CLI,
  zero-summary compaction and `/context` visual breakdown, Live Diff / Saved
  Diff / captured-change short IDs (`mchanges`) and surgical undo or rewind,
  `/btw` side questions, `/oneoff` forks, composer predictions, Codex hook trust
  review, native preloaded subagent delegates, `/persistent` reasoning, and
  remote-write / `sudo` / masked-secret dialogs (ACP agents enforce their own
  permission model).

See [ADR 0003: WebUI ACP support via connector bridge](../adr/0003-webui-acp-connector-bridge.md)
and [ADR 0004: Antigravity (agy) ACP customization](../adr/0004-agy-acp-mekugi-codemode.md)
for architecture and protocol details.

### Docker deployment

The root `Dockerfile` builds browser assets with Bun and embeds them in a
CGO-enabled Go binary. `compose.yaml` runs the web UI and connector in
separate containers while keeping the execution server, Mekugi login,
provider credentials, and workspaces on the host.

Limit tailnet access to trusted users. The connector stores its token on the
host, while the web UI container runs read-only with no state mount and
therefore cannot persist saved machines across reloads. To enable saving,
mount a separate private directory writable by the web container user, point
`--machines-file` inside it, and protect that directory as a copy of your
connector credentials.

For Docker Engine with Tailscale on the execution machine, start
`mekugi-app-server --listen unix://` (which binds
`$CODEX_HOME/app-server-control/app-server-control.sock`), then:

```sh
cp .env.example .env
# Edit .env: set MEKUGI_SERVER_DIR to $CODEX_HOME/app-server-control,
# and MEKUGI_UID / MEKUGI_GID to the server user's numeric id -u / id -g.
# If /tmp is symlinked on the host, also set MEKUGI_DAEMON_DIR to the canonical
# directory containing the target of app-server-control.sock.
# Set TAILNET_IP from tailscale ip -4 and WEBUI_ORIGIN to
# http://TAILNET_IP:7777 (substitute the actual IP).
install -d -m 700 .docker/connector
docker compose up --build -d
```

Keep the socket directory private (`0700`) and run the connector with the
same host UID as the server, preserving that identity in any user-namespace
mappings. Host Unix-socket sharing requires a compatible Docker host; Docker
Desktop's VM cannot generally use a native macOS or Windows server socket.
Mounting the directory lets the connector follow socket replacement when the
server restarts.

From a permitted tailnet device, open `http://TAILNET_IP:7777` and add
`http://TAILNET_IP:7778` as a machine, substituting the configured IP.
Read `.docker/connector/token` privately for the access token. It is generated at
first startup and persists across container replacement. Keep `.env` and
`.docker/` private and out of version control. If changing `CONNECTOR_STATE_DIR`,
create that directory with the same ownership and permissions first.

Published ports bind only to the configured Tailscale IPv4 address, and
tailnet rules must let the browser reach both ports. Tailscale encrypts
traffic in transit while the listeners themselves speak HTTP and WebSocket.
For HTTPS/WSS, terminate TLS at a reverse proxy, set `WEBUI_ORIGIN` to the
exact page origin, and enter the proxy's connector URL in the browser.
Forward WebSocket upgrades and the attachment budget described above, and
update `WEBUI_ORIGIN` whenever the UI address or port changes. Rotate
credentials with `docker compose kill -s SIGHUP connector`, then enter the
new token in the browser. `docker compose down` stops both containers while
keeping the token directory and server-owned work intact.

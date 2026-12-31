# Web UI contract

Asset-host, connection, security, and browser-storage contract for
[Web UI requirements](SPEC.md#requirements). Transport/storage mechanics below are replaceable
across coordinated updates while preserving those requirements.

## Boundary contract

- **Assets & machine-registry host**: `mekugi web` serves `GET`/`HEAD` page and embedded static
  assets (503 naming `just webui` when unbuilt) plus server-side machine storage under
  `/api/machines` (`GET`, `PUT /api/machines/{id}`, `DELETE /api/machines/{id}`,
  `Cache-Control: no-store`). It never proxies machine APIs or runs sessions. Index and manifest
  revalidate; hashed assets cache indefinitely.
- **Thread cards** store pins, read status, ACP archive flags and
  names for ACP agents without native rename in private
  `thread-state.json` beside the machines file. `GET /api/threads/state`
  lists saved states. `PUT /api/threads/state/{machineId}/{threadId}`
  merges supplied fields and returns the saved state. Reads store the
  machine’s last update in `readUpdatedAt` separately from the browser’s
  `readAt`, both in Unix milliseconds. Background unread patches include
  `expectedReadAt` so a later read wins. The first accepted unread
  patch records `firstUnread` (turn and/or item ID, or the prior
  update time for a repeated native receipt). A read clears it.
  Pins merge independently. `DELETE` on the same path clears the state.
  Responses use `Cache-Control: no-store`.
- **CSP & untrusted content**: responses forbid framing, plugins, and base-URL changes, restrict
  scripts/styles to bundled assets (+ inline styles), and permit connections only to explicitly
  selected WS(S) connectors. Markdown raw HTML and unsafe schemes stay inert; remote Markdown
  images stay links rather than auto-loading. Bound user/tool images load via authenticated
  `/api/resources/*` HTTP requests as browser-owned blob URLs.
- **Direct authenticated connections**: each machine uses one JSON-RPC WebSocket control connection
  (first-message bearer auth), one lazy separately authenticated WS connection for
  attachment-bearing turns and queue additions, and concurrent HTTP requests for
  large content and images. Answers to server requests go back on the control connection,
  including images associated with individual question answers. Credentials never enter URLs,
  cookies, or UI-host requests.
- **ACP sessions**: reconnect by requesting fresh snapshots for open
  and active sessions, never by resending prompts. A dropped socket is
  not a turn end. Combine bridge activity, runtime and subagents.
- **Gemini Web**: use the native thread ID, capabilities and event
  stream, including on resume. The connector handles cookie sync at
  `/api/resources/gemini/accounts` and speech at `/api/dictation`.
  Use the native `model/list` response for the selected account's models
  and quota. No ACP session or secondary thread mapping is involved.
- **ACP attachments**: use advertised prompt capabilities for native audio
  and embedded resources. Queue editing restores bytes from prompt blocks.
- **Codex attachments**: non-text uploads use native `file` input with an
  inline data URL. Non-image binary paths use `localFile`; the execution
  machine captures the bytes before queueing or submitting. Native delivery
  selects audio and hosted video independently for the receiving model.
- **Dictation**: one authenticated WebSocket per recording, bound to
  the selected machine and draft. Only when launching AGY, the connector
  sends `agyStarting: true`. Show this status until `ready` or teardown.
  After `ready`, send base64 mono PCM16
  (little-endian, 16 kHz) in `audio` messages, then `stop: true`.
  Capture may start before `ready` with a bounded local buffer. Flush in
  order, including Stop. Each `text` replaces the live preview. Stop makes
  the preview editable separately from the draft. Reconcile edits only on
  `done: true`; never auto-send edits, a partial or a failure. Discard on
  target change.
- **Server-side machine storage**: machine identities, labels, connector URLs, and tokens save on
  the `mekugi web` host in a private `0600` JSON file (updated per machine ID so concurrent tabs
  do not clobber unrelated machines). Removing a machine deletes its token and closes/cancels its
  connections; rotating a token retires active connections and cancels in-flight resource reads.
  Unreadable or failed storage shows a persistent warning while keeping current-page connections
  usable.
- **Target selection**: `#machine=<id>` opens the machine workbench on
  wide screens and the sidebar cards on narrow screens. Selecting Threads
  opens the workbench without changing this URL. Add `&new=1` for the
  composer or `&thread=<id>` for a thread (or `&acp=<agent>&session=<id>` / `&acp=<agent>&new=1` for an ACP
  target). A thread takes precedence over `new`. Optional `&message=<text>` is read on scoped
  routes (ignored on bare `#machine=<id>`), and `&new=1` also accepts optional `&from=<threadId>`,
  `&model=<id>`, `&effort=<level>`, `&profile=<id>`, and `&cwd=<path>` to prefill editable
  composer settings (inheriting model, effort, and cwd from `from` via `thread/read`), prefills an empty composer without sending or
  overwriting a non-empty draft, and is stripped from the URL once consumed. Missing,
  removed and unknown machine IDs never route to another machine. Drafts and attachments
  stay in memory on their originating machine and thread. Offline lists are last-known data.
- **Delivery & navigation**: session state/snapshots always load fresh from the server (never
  restored from browser storage). Transport loss leaves unresolved mutations `unknown` with no
  automatic retry. A connector close with status 1012 means the previously
  attached server disconnected. The browser attempts a bounded reconnect and
  resumes the selected thread; ordinary network loss retains its backoff.
  Server-directed reattachment acquires the destination snapshot and settles
  originating-view effects before switching routes.
- **Composer presets**: Main reads and edits numbered slots through
  `thread/presets/list` and `thread/presets/write`. The server checks the
  previous slot value and active user configuration before saving. These
  methods grant no access to other configuration.

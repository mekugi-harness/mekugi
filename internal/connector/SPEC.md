# Connector

## Requirements

- Expose the reusable Session API to remote clients (including browsers) so the UI host can run
  separately from execution machines.
- Authenticate with a persistent, explicitly rotatable bearer token; TLS termination belongs to an
  external reverse proxy.
- Closing the connector must leave shared server-owned threads and active work running.

## Current approach (replaceable)

- Points directly at the restricted remote-human endpoint (`/api/control` and `/api/resources/*`)
  on the execution machine's private `mekugi-app-server` Unix socket; `mekugi-app-server` enforces
  remote-human authority, blocking native startup invocation and secret
  tool questions. Attached clients can answer pending shell guard requests
  for sudo passwords and GPG passphrases.
- `/api/dictation` negotiates `mekugi.dictation.v1` for one live recording.
  Authenticate as for control. Pass a native thread or new draft profile
  (omit for default) to the private socket, without the token. A native
  target inside `prewarm` waits for `{"start":true}` on the same socket
  before starting transcription. Plain targets start immediately. An AGY
  agent ID selects the local CLI language server. Gemini requires its
  agent ID and exactly one of `accountId` (draft) or `sessionId` (loaded
  chat). The signed-in adapter owns the Google speech stream. Never fall
  back to another provider. Closing the socket cancels the recording.
- Generates and locks one persistent random token in a private file (never printed or put in URLs,
  cookies, or diagnostics). WebSocket connections authenticate in the bounded first `initialize`
  message; HTTP resource endpoints use `Authorization: Bearer`. Configured `--origin` values are
  enforced alongside (never instead of) token auth.
- `SIGHUP` atomically rotates the token and closes connections using the old credential; failed
  rotation preserves the previous token.
- Listens on loopback by default, negotiates per-message WS compression without context takeover
  (limits enforced on decompressed payloads, supporting the 32 MiB upload budget), and never
  retries mutations after transport loss.
- When a previously attached server disconnects unexpectedly, reports
  WebSocket close status 1012. For a short period an authenticated control
  connection can restore the configured daemon if its socket is absent.
  Fresh attachments and browser disconnects do not start a server.

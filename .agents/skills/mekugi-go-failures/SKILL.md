---
name: mekugi-go-failures
description: >-
  Reproduces, fixes and hands off Go test failures in Mekugi. Use when
  just test fails or a report names only a symptom.
---

# Go test failures

1. Start with the failing package and top-level names from the log or
   handoff. Compact `just test` prints a focused command at the end.
   Restore the original tags, race flag, shuffle seed and environment
   as applicable. Use `-v` to confirm each named test ran. A skip or
   empty match cannot establish a fix.
2. If only the symptom is known, use the table before scanning the
   workspace. Batch independent guidance and fixture reads. Compare the
   failing assertion, fixture and live peer together. For a WebSocket
   close, check which side *reads* the oversized message.
3. Reproduce narrowly. If output is filtered, use `RTK= just test` with
   the same arguments. For build failures, start with the compiler's
   package and file. Keep required browser and host gates intact.
4. Fix the owner. Run the original scope once with the fix and check
   `just lint` for Go edits. See `CONTEXT-TESTS.md` for runner details.
   If asked to commit, isolate the fix and include before/after evidence.
   Hand off outstanding failures with the focused command, relevant
   flags, revision and first diagnostic. Omit secrets.

## Where to start

Paths below are relative to `mekugi-tui/apps/mekugi/`.

| Symptom | Owner and test seam |
| --- | --- |
| Recipe output | `cmd/workspace/main.go` · `compactTests` |
| Test output | `cmd/workspace/recipes_test.go` · `TestJustValidationOutput` |
| Startup | `internal/launch/direct_native_connection_test.go` |
| Reconnect | `internal/launch/direct_native_recovery_resume_test.go` |
| Client reads | `internal/launch/native_app_server_wire.go` |
| Forwarding | `internal/connector/connector.go` (repo root) · `ServeHTTP` |

Startup and reconnect share `startMockNativeAppServer` in the startup
fixture. Compare its request reads with `local_control_websocket_handler`
in `codex-rs/app-server-transport/src/transport/unix_socket.rs` at the
repository root. The Go client's `dialNativeAppServer` sets the limit
for the opposite direction.

For example, reproduce startup and settings recovery together from root.

```sh
startup=TestDirectNativeConnectionEndToEnd
recovery=TestNativeReconnectRestoresConfirmedSettingsInsteadOfLaunchOverrides
just test ./mekugi-tui/apps/mekugi/internal/launch \
  -run "^($startup|$recovery)$" -count=1 -v
```

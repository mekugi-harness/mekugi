# Browser control transport checks

Run connector tests from the repository root:

```sh
just test ./mekugi-tui/apps/mekugi/internal/connector
```

For affected transport behavior, verify through the real browser, connector,
and native server with disposable credentials. Cover affected paths for
initialization, publication, mutation, native method denial, machine isolation,
reconnection, and token rotation. Start with the
[native browser fixtures](development.md#build-and-test); check paths they do
not exercise separately. Connector tests alone do not prove browser behavior.

`just check-generated` checks the module index; `just generate` refreshes it.
Browser types come from `codex-rs/app-server-protocol/schema/typescript/`.

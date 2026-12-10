# codex-core

This crate implements the business logic for Codex. It is designed to be used by the various Codex UIs written in Rust.

## Command execution

Commands run on the host. Mekugi does not install a Linux, macOS, or
Windows sandbox or supply a managed network proxy. Approval rules
control whether a command can start; they do not limit its filesystem
or network access once it runs. Use an external isolation boundary
when running untrusted code. See [Approvals and guards](../../docs/guide/approvals.md).

## Runtime authentication (experimental)

Runtime authentication is off by default. To enable it in `config.toml`:

```toml
[features.runtime_agent_instances]
enabled = true
mode = "dual_header"
```

`dual_header` sends the existing actor credential and a fresh agent assertion.
`assertion_only` sends only the assertion. The latter requires backend support;
registration failures do not fall back to credential-only requests. Non-OpenAI
providers and third-party MCP authentication keep their existing behavior.

The same table in `requirements.toml` pins enablement and mode. A conflicting
explicit mode is rejected. The older boolean `runtime_agent_instances = true`
still works and uses the default mode (`dual_header`) unless requirements pin it.
Deliver typed requirements only to client versions that understand them.

The harness owns the runtime and its memory-only signing key. Ordinary token
refreshes reuse it; a different credential source or actor context requires a new
runtime. When runtime authentication is selected, legacy `AgentIdentity`
credentials migrate to saved OAuth credentials for the same actor and remove the
persisted signing key. If no matching actor credential exists, a supported
sign-in is required. Ordinary credential loading does not perform this migration.

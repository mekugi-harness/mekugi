# Provider routing and thread continuity

## Requirements

- Support native OpenAI (`mekugi codex`) and explicitly configured custom Responses providers
  (`mekugi -p NAME`) while preserving Codex execution, tools, permissions, batching, continuation,
  and per-thread usage.
- Native OpenAI must not depend on a proxy service; custom providers must use the profile's actual
  provider, model, endpoint, and auth settings rather than model-name prefix routing.

## Boundary contract

- **Pinning and isolation**: The app server binds each family to its admitted
  provider and endpoint. Requests go directly to that endpoint, preserving
  path prefixes, queries and configured HTTP/SSE or WebSocket transport.
  Custom routes do not redirect credentials, receive OpenAI-only headers,
  or fall back to OpenAI on failure.
- **Gemini Web**: `gemini-web` uses the native thread and turn pipeline
  with the account's Task (Work, default) or Chat transport instead of a
  Responses endpoint. Model IDs and quota come from the account. A remote
  binding ties one local thread to one account, conversation mode (`work`
  for existing threads via migration, or `chat` for new Chat threads),
  and remote cursor. Resume restores that binding; reset drops the cursor,
  not the thread or its retained history. Native
  `Thread.capabilities` restricts fork, side threads and rewind.
  A single authenticated gateway forwards tool calls only to a live
  context-enabled turn. Native admission, permissions and MCP discovery
  are unchanged. See [ADR 0005](../adr/0005-native-gemini-web-backend.md).
- **Authentication**: Codex acquires and refreshes credentials. Environment
  keys and auth commands use the admitted caller environment. A named custom
  route cannot use AWS signing, gateway OAuth, an incompatible managed
  policy or a built-in OpenAI remote-catalog override.
- **Catalogs, tiers, and errors**: Custom routes keep upstream model IDs
  unchanged and leave unknown prices unknown. The model picker uses the
  selected provider's catalog (an explicit catalog URL or the provider's
  `/models` endpoint) without substituting the bundled OpenAI catalog. A
  catalog listing only IDs requires an explicit model to start a session.
  Unknown model IDs need no OpenAI login. Service-tier choices scope by thread and
  exact model (`fast` maps to `priority`). Provider status and errors are
  preserved. Sanitized metrics exclude credentials and raw error text.
- **Codex account quotas**: Thread-scoped account and quota reads follow the
  thread's provider auth requirements without exposing default OpenAI
  credentials on routes where `requires_openai_auth = false`. Live quota
  updates apply only to the active Codex route; custom providers and overridden
  routes retain thread usage without displaying Codex account quotas.
- **Retries & rate-limit waits**: Codex owns retries. Recognized capacity
  errors honor `Retry-After` or exponential backoff (1s doubling to 30s). HTTP 429 with
  type `usage_limit_reached` and code `spend_limit_reached` fails the turn immediately
  with `gatewaySpendLimitExceeded` and the gateway's guidance, or a prompt to contact
  the administrator. Other `usage_limit_reached` errors during a user turn wait until
  reported reset/`Retry-After` (or pause for steer/interrupt) without consuming stream retries.

## Ownership

The app server admits the family, and the native model client sends requests
using its provider configuration. See
[configuration](../guide/configuration.md) for profile selection, precedence
and resume behavior.

use std::collections::BTreeMap;

pub const X_CODEX_INSTALLATION_ID_HEADER: &str = "x-codex-installation-id";
pub const X_CODEX_TURN_METADATA_HEADER: &str = "x-codex-turn-metadata";
pub const X_CODEX_PARENT_THREAD_ID_HEADER: &str = "x-codex-parent-thread-id";
pub const X_CODEX_WINDOW_ID_HEADER: &str = "x-codex-window-id";
pub const X_OPENAI_SUBAGENT_HEADER: &str = "x-openai-subagent";

pub const INSTALLATION_ID_KEY: &str = "installation_id";
pub const SESSION_ID_KEY: &str = "session_id";
pub const THREAD_ID_KEY: &str = "thread_id";
pub const AGENT_NAME_KEY: &str = "agent_name";
pub const TURN_ID_KEY: &str = "turn_id";
pub const WINDOW_ID_KEY: &str = "window_id";
pub const WINDOW_NUMBER_KEY: &str = "window_number";
pub const CONTEXT_WINDOW_ID_KEY: &str = "context_window_id";
pub const REQUEST_KIND_KEY: &str = "request_kind";
pub const COMPACTION_KEY: &str = "compaction";
// Keep the removed inventory reserved so callers cannot reintroduce oversized metadata.
pub const LEGACY_CODE_MODE_TOOL_NAMES_KEY: &str = "code_mode_tool_names";
pub const TOOL_NAMESPACES_INFO_KEY: &str = "tool_namespaces_info";
pub const TURN_STARTED_AT_UNIX_MS_KEY: &str = "turn_started_at_unix_ms";
pub const HISTORY_INGEST_REQUESTED_KEY: &str = "history_ingest_requested";
pub const ANALYTICS_ENABLED_KEY: &str = "analytics_enabled";
pub const HISTORY_INITIALIZATION_KEY: &str = "history_initialization";

pub const FORKED_FROM_THREAD_ID_KEY: &str = "forked_from_thread_id";
pub const FORKED_FROM_ORDINAL_EXCLUSIVE_KEY: &str = "forked_from_ordinal_exclusive";
pub const PARENT_THREAD_ID_KEY: &str = "parent_thread_id";
pub const PARENT_TURN_ID_KEY: &str = "parent_turn_id";
pub const ROOT_TURN_ID_KEY: &str = "root_turn_id";
pub const SUBAGENT_KIND_KEY: &str = "subagent_kind";
pub const THREAD_SOURCE_KEY: &str = "thread_source";
pub const TURN_TRIGGER_KEY: &str = "turn_trigger";
pub const SANDBOX_KEY: &str = "sandbox";
pub const SANDBOX_MODE_KEY: &str = "sandbox_mode";
pub const AUTO_REVIEW_ENABLED_KEY: &str = "auto_review_enabled";
pub const NODE_REPL_AUTO_REVIEW_REQUIRED_KEY: &str = "node_repl_auto_review_required";
pub const NODE_REPL_DISABLED_KEY: &str = "node_repl_disabled";
pub const WORKSPACES_KEY: &str = "workspaces";

// App-server clients can specify additional metadata in the `responsesapi_client_metadata` param
// when submitting a turn, but they must not override fields owned by core.
pub const RESERVED_METADATA_KEYS: &[&str] = &[
    "guardian_credits_requested",
    "guardian_recorded_items",
    INSTALLATION_ID_KEY,
    X_CODEX_INSTALLATION_ID_HEADER,
    SESSION_ID_KEY,
    THREAD_ID_KEY,
    AGENT_NAME_KEY,
    TURN_ID_KEY,
    WINDOW_ID_KEY,
    WINDOW_NUMBER_KEY,
    CONTEXT_WINDOW_ID_KEY,
    X_CODEX_WINDOW_ID_HEADER,
    X_CODEX_TURN_METADATA_HEADER,
    X_CODEX_PARENT_THREAD_ID_HEADER,
    X_OPENAI_SUBAGENT_HEADER,
    REQUEST_KIND_KEY,
    COMPACTION_KEY,
    LEGACY_CODE_MODE_TOOL_NAMES_KEY,
    TOOL_NAMESPACES_INFO_KEY,
    TURN_STARTED_AT_UNIX_MS_KEY,
    HISTORY_INGEST_REQUESTED_KEY,
    ANALYTICS_ENABLED_KEY,
    HISTORY_INITIALIZATION_KEY,
    FORKED_FROM_THREAD_ID_KEY,
    FORKED_FROM_ORDINAL_EXCLUSIVE_KEY,
    PARENT_THREAD_ID_KEY,
    PARENT_TURN_ID_KEY,
    ROOT_TURN_ID_KEY,
    SUBAGENT_KIND_KEY,
    THREAD_SOURCE_KEY,
    TURN_TRIGGER_KEY,
    SANDBOX_KEY,
    SANDBOX_MODE_KEY,
    AUTO_REVIEW_ENABLED_KEY,
    NODE_REPL_AUTO_REVIEW_REQUIRED_KEY,
    NODE_REPL_DISABLED_KEY,
    WORKSPACES_KEY,
];

// These keys were previously valid user configuration. Accept existing configs while filtering
// their values before constructing Core-owned request metadata.
pub const BACKWARD_COMPATIBLE_RESERVED_METADATA_KEYS: &[&str] = &[
    "guardian_recorded_items",
    WINDOW_NUMBER_KEY,
    FORKED_FROM_ORDINAL_EXCLUSIVE_KEY,
    ANALYTICS_ENABLED_KEY,
];

pub const MAX_EXTRA_METADATA_ENTRIES: usize = 16;
pub const MAX_EXTRA_METADATA_KEY_BYTES: usize = 64;
pub const MAX_EXTRA_METADATA_VALUE_BYTES: usize = 128;

pub fn validate_extra_metadata<'a>(
    extra: impl IntoIterator<Item = (&'a String, &'a String)>,
) -> Result<(), &'static str> {
    let mut count = 0;
    for (key, value) in extra {
        count += 1;
        if count > MAX_EXTRA_METADATA_ENTRIES {
            return Err("responses_api_metadata may contain at most 16 entries");
        }
        if key.len() > MAX_EXTRA_METADATA_KEY_BYTES || !valid_extra_metadata_key(key) {
            return Err("responses_api_metadata keys must be short ASCII identifiers");
        }
        if RESERVED_METADATA_KEYS.contains(&key.as_str())
            && !BACKWARD_COMPATIBLE_RESERVED_METADATA_KEYS.contains(&key.as_str())
        {
            return Err("responses_api_metadata contains a reserved key");
        }
        if value.len() > MAX_EXTRA_METADATA_VALUE_BYTES {
            return Err("responses_api_metadata values may contain at most 128 bytes");
        }
    }
    Ok(())
}

pub fn filter_extra_metadata(
    extra: impl IntoIterator<Item = (String, String)>,
) -> BTreeMap<String, String> {
    extra
        .into_iter()
        .filter(|(key, _)| !RESERVED_METADATA_KEYS.contains(&key.as_str()))
        .collect()
}

fn valid_extra_metadata_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

//! Resolves account identity before native Apps approvals. Required selectors
//! must be valid; optional catalog identities never block legacy calls.

use super::MCP_TOOL_LINK_ID_META_KEY;
use codex_mcp::ToolInfo;
use serde_json::Value as JsonValue;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum McpToolAccountError {
    #[error("This app tool requires a non-empty string link_id argument")]
    InvalidSelector,
}

pub(super) fn resolve_account(
    tool_info: &ToolInfo,
    _arguments: Option<&JsonValue>,
) -> Result<Option<String>, McpToolAccountError> {
    let link_id = tool_info
        .tool
        .meta
        .as_deref()
        .and_then(|meta| meta.get(MCP_TOOL_LINK_ID_META_KEY))
        .and_then(JsonValue::as_str)
        .filter(|link_id| !link_id.trim().is_empty())
        .map(str::to_owned);

    Ok(link_id)
}

use codex_mcp::MCP_TOOL_CODEX_APPS_META_KEY;
use codex_protocol::mcp::CallToolResult;
use serde_json::Value as JsonValue;
use tracing::Span;

// No CallToolResult was received. This includes request setup, transport, timeout, protocol, and
// JSON-RPC failures; it does not imply that the request never reached the MCP server.
const MCP_CALL_ERROR_TYPE_MCP_REQUEST: &str = "mcp_request";
// The MCP server returned a CallToolResult with isError=true.
const MCP_CALL_ERROR_TYPE_TOOL_RESULT: &str = "tool_result";
const MCP_CALL_ERROR_CODE_UNKNOWN: &str = "unknown";
const MCP_CALL_ERROR_CODE_MAX_CHARS: usize = 256;
const MCP_CALL_ERROR_TYPE_SPAN_ATTR: &str = "error.type";
const MCP_CALL_ERROR_CODE_SPAN_ATTR: &str = "codex.mcp.error.code";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct McpCallMetricOutcome {
    status: &'static str,
    error_type: Option<&'static str>,
    error_code: Option<String>,
}

impl McpCallMetricOutcome {
    pub(super) fn with_request_error_code(mut self, code: Option<&str>) -> Self {
        if self.error_type == Some(MCP_CALL_ERROR_TYPE_MCP_REQUEST)
            && let Some(code) = code
        {
            self.error_code = Some(code.to_string());
        }
        self
    }

    pub(super) fn from_status(status: &'static str) -> Self {
        Self {
            status,
            error_type: None,
            error_code: None,
        }
    }
}

pub(super) fn mcp_call_metric_outcome(
    result: &Result<CallToolResult, String>,
) -> McpCallMetricOutcome {
    match result {
        Ok(result) if result.is_error.unwrap_or(false) => {
            let error_code = result
                .structured_content
                .as_ref()
                .and_then(JsonValue::as_object)
                .and_then(|structured_content| structured_content.get("error_code"))
                .and_then(JsonValue::as_str)
                .filter(|error_code| !error_code.is_empty())
                .or_else(|| {
                    result
                        .meta
                        .as_ref()
                        .and_then(JsonValue::as_object)
                        .and_then(|meta| meta.get(MCP_TOOL_CODEX_APPS_META_KEY))
                        .and_then(JsonValue::as_object)
                        .and_then(|codex_apps| codex_apps.get("connector_auth_failure"))
                        .and_then(JsonValue::as_object)
                        .filter(|auth_failure| {
                            auth_failure
                                .get("is_auth_failure")
                                .and_then(JsonValue::as_bool)
                                == Some(true)
                        })
                        .and_then(|auth_failure| auth_failure.get("error_code"))
                        .and_then(JsonValue::as_str)
                        .filter(|error_code| !error_code.is_empty())
                })
                .or_else(|| {
                    result
                        .meta
                        .as_ref()
                        .and_then(|meta| meta.get(super::MCP_RESULT_TELEMETRY_META_KEY))
                        .and_then(|telemetry| telemetry.get("error_code"))
                        .and_then(JsonValue::as_str)
                        .and_then(allowlisted_codex_telemetry_error_code)
                });
            let error_code: String = error_code
                .unwrap_or(MCP_CALL_ERROR_CODE_UNKNOWN)
                .chars()
                .take(MCP_CALL_ERROR_CODE_MAX_CHARS)
                .collect();
            McpCallMetricOutcome {
                status: "error",
                error_type: Some(MCP_CALL_ERROR_TYPE_TOOL_RESULT),
                error_code: Some(error_code),
            }
        }
        Ok(_) => McpCallMetricOutcome::from_status("ok"),
        Err(_) => McpCallMetricOutcome {
            status: "error",
            error_type: Some(MCP_CALL_ERROR_TYPE_MCP_REQUEST),
            error_code: Some(MCP_CALL_ERROR_CODE_UNKNOWN.to_string()),
        },
    }
}

fn allowlisted_codex_telemetry_error_code(code: &str) -> Option<&str> {
    matches!(
        code,
        "kernel_start_failed"
            | "kernel_exited"
            | "kernel_io_error"
            | "execution_timeout"
            | "execution_cancelled"
            | "execution_error"
            | "execution_rejected"
            | "execution_reset"
            | "import_error"
            | "syntax_error"
            | "reference_error"
            | "type_error"
            | "uncaught_exception"
            | "unhandled_rejection"
            | "locator_timeout"
            | "guardian_denied"
    )
    .then_some(code)
}

pub(super) fn record_mcp_call_outcome_span_telemetry(span: &Span, outcome: &McpCallMetricOutcome) {
    span.record("codex.mcp.call.outcome", outcome.status);
    // A successful JSON-RPC exchange can still contain a failed tool result. Keep the
    // exported span status consistent with the outcome used by MCP error metrics.
    if outcome.status == "error" {
        span.record("otel.status_code", "ERROR");
    }
    let (Some(error_type), Some(error_code)) = (outcome.error_type, outcome.error_code.as_deref())
    else {
        return;
    };
    span.record(MCP_CALL_ERROR_TYPE_SPAN_ATTR, error_type);
    span.record(MCP_CALL_ERROR_CODE_SPAN_ATTR, error_code);
}

#[cfg(test)]
#[path = "telemetry_tests.rs"]
mod tests;

use codex_code_mode_protocol::CodeModeToolResult;
use codex_code_mode_protocol::grpc;
use codex_code_mode_protocol::host::MAX_FRAME_BYTES;
use prost::Message;

pub(super) fn encode(
    result: Result<CodeModeToolResult, String>,
) -> grpc::complete_tool_call_request::Outcome {
    let reply = result.and_then(|result| {
        let (value, format, shell_headers) = match result {
            CodeModeToolResult::Json(value) => {
                (value, grpc::ToolResultFormat::Json, Default::default())
            }
            CodeModeToolResult::Shell { value, headers } => {
                (value, grpc::ToolResultFormat::Json, headers)
            }
            CodeModeToolResult::McpCallToolResult(value) => (
                value,
                grpc::ToolResultFormat::McpCallToolResult,
                Default::default(),
            ),
        };
        let output_json = serde_json::to_vec(&value)
            .map_err(|error| format!("failed to encode code-mode tool result: {error}"))?;
        Ok(grpc::ToolCallSucceeded {
            output_json,
            result_format: format as i32,
            shell_headers,
        })
    });
    match reply {
        Ok(reply) => grpc::complete_tool_call_request::Outcome::Succeeded(reply),
        Err(message) => {
            grpc::complete_tool_call_request::Outcome::Failed(grpc::ToolCallFailed { message })
        }
    }
}

pub(super) fn requests(
    session_id: &str,
    invocation_id: &str,
    outcome: grpc::complete_tool_call_request::Outcome,
    read_file: bool,
) -> impl Iterator<Item = grpc::CompleteToolCallRequest> {
    requests_with_maximum(
        session_id,
        invocation_id,
        outcome,
        MAX_FRAME_BYTES,
        read_file,
    )
}

fn requests_with_maximum(
    session_id: &str,
    invocation_id: &str,
    outcome: grpc::complete_tool_call_request::Outcome,
    maximum_message_bytes: usize,
    read_file: bool,
) -> impl Iterator<Item = grpc::CompleteToolCallRequest> {
    let mut request = grpc::CompleteToolCallRequest {
        session_id: session_id.to_string(),
        invocation_id: invocation_id.to_string(),
        outcome: Some(outcome),
    };
    let encoded_bytes = request.encoded_len();
    let mut chunks = None;
    if encoded_bytes > maximum_message_bytes
        && read_file
        && let Some(grpc::complete_tool_call_request::Outcome::Succeeded(success)) =
            &mut request.outcome
    {
        chunks = Some(grpc::FsDataChunks::new(std::mem::take(
            &mut success.output_json,
        )));
    } else if encoded_bytes > maximum_message_bytes {
        request.outcome = Some(grpc::complete_tool_call_request::Outcome::Failed(
            grpc::ToolCallFailed {
                message: format!(
                    "code-mode tool result of {encoded_bytes} encoded bytes exceeds the gRPC message limit of {maximum_message_bytes} bytes"
                ),
            },
        ));
    }
    let single = chunks.is_none().then_some(request);
    single
        .into_iter()
        .chain(
            chunks
                .into_iter()
                .flatten()
                .map(move |chunk| grpc::CompleteToolCallRequest {
                    session_id: session_id.to_string(),
                    invocation_id: invocation_id.to_string(),
                    outcome: Some(
                        grpc::complete_tool_call_request::Outcome::ReadFileResultChunk(chunk),
                    ),
                }),
        )
}

#[cfg(test)]
#[path = "completion_tests.rs"]
mod tests;

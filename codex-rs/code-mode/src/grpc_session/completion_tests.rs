use codex_code_mode_protocol::CodeModeToolResult;
use codex_code_mode_protocol::grpc;
use pretty_assertions::assert_eq;
use prost::Message;

use super::encode;
use super::requests;
use super::requests_with_maximum;

#[test]
fn completion_size_includes_the_protobuf_envelope() {
    let output = serde_json::Value::String("a".repeat(100));
    let raw_json_bytes = serde_json::to_vec(&output).expect("valid JSON").len();
    let completion = requests_with_maximum(
        "session",
        "invocation",
        encode(Ok(CodeModeToolResult::from(output))),
        raw_json_bytes,
        /*read_file*/ false,
    )
    .next()
    .unwrap();

    assert!(matches!(
        completion.outcome,
        Some(grpc::complete_tool_call_request::Outcome::Failed(grpc::ToolCallFailed {
            message,
        })) if message.contains("encoded bytes exceeds the gRPC message limit")
    ));
}

#[test]
fn delegate_errors_larger_than_64_kib_are_preserved() {
    let error = "🦀".repeat(64 * 1024);
    let completion = requests(
        "session",
        "invocation",
        encode(Err(error.clone())),
        /*read_file*/ false,
    )
    .next()
    .unwrap();
    let Some(grpc::complete_tool_call_request::Outcome::Failed(failure)) = completion.outcome
    else {
        panic!("expected a failed tool completion");
    };

    assert_eq!(failure.message, error);
}

#[test]
fn completion_at_exact_message_limit_is_accepted() {
    let value = CodeModeToolResult::McpCallToolResult(serde_json::json!({ "content": [] }));
    let expected = requests(
        "session",
        "invocation",
        encode(Ok(value.clone())),
        /*read_file*/ false,
    )
    .next()
    .unwrap();
    let actual = requests_with_maximum(
        "session",
        "invocation",
        encode(Ok(value)),
        expected.encoded_len(),
        /*read_file*/ false,
    )
    .next()
    .unwrap();

    assert_eq!(actual, expected);
}

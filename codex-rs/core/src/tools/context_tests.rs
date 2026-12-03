use super::*;
use crate::unified_exec::output::CapturedStream;
use codex_protocol::models::DEFAULT_IMAGE_DETAIL;
use codex_protocol::models::ImageReference;
use codex_protocol::models::SearchToolCallParams;
use codex_utils_head_tail_buffer::format_output_omission_marker;
use core_test_support::assert_regex_match;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn custom_tool_calls_should_roundtrip_as_custom_outputs() {
    let payload = ToolPayload::Custom {
        input: "patch".to_string(),
    };
    let response = FunctionToolOutput::from_text("patched".to_string(), Some(true))
        .to_response_item("call-42", &payload);

    match response {
        ResponseInputItem::CustomToolCallOutput {
            call_id, output, ..
        } => {
            assert_eq!(call_id, "call-42");
            assert_eq!(output.content_items(), None);
            assert_eq!(output.body.to_text().as_deref(), Some("patched"));
            assert_eq!(output.success, Some(true));
        }
        other => panic!("expected CustomToolCallOutput, got {other:?}"),
    }
}

#[test]
fn function_payloads_remain_function_outputs() {
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let response = FunctionToolOutput::from_text("ok".to_string(), Some(true))
        .to_response_item("fn-1", &payload);

    match response {
        ResponseInputItem::FunctionCallOutput { call_id, output } => {
            assert_eq!(call_id, "fn-1");
            assert_eq!(output.content_items(), None);
            assert_eq!(output.body.to_text().as_deref(), Some("ok"));
            assert_eq!(output.success, Some(true));
        }
        other => panic!("expected FunctionCallOutput, got {other:?}"),
    }
}

#[test]
fn mcp_code_mode_result_omits_private_metadata() {
    let output = CallToolResult {
        content: vec![serde_json::json!({
            "type": "text",
            "text": "ignored",
        })],
        structured_content: Some(serde_json::json!({
            "threadId": "thread_123",
            "content": "done",
        })),
        is_error: Some(false),
        meta: Some(serde_json::json!({
            "source": "mcp",
        })),
    };

    let result = output.code_mode_result(&ToolPayload::Function {
        arguments: "{}".to_string(),
    });

    assert_eq!(
        result,
        serde_json::json!({
            "content": [{
                "type": "text",
                "text": "ignored",
            }],
            "structuredContent": {
                "threadId": "thread_123",
                "content": "done",
            },
            "isError": false,
        })
    );
    assert_eq!(output.meta, Some(serde_json::json!({ "source": "mcp" })));
}

#[test]
fn mcp_tool_output_response_item_includes_wall_time() {
    let output = McpToolOutput {
        result: CallToolResult {
            content: vec![serde_json::json!({
                "type": "text",
                "text": "done",
            })],
            structured_content: None,
            is_error: Some(false),
            meta: None,
        },
        tool_input: json!({}),
        result_metadata_capture_allowed: false,
        result_capture: Default::default(),
        wall_time: std::time::Duration::from_millis(1250),
        original_image_detail_supported: false,
        truncation_policy: TruncationPolicy::Bytes(1024),
        truncated_output_dir: None,
    };

    let response = output.to_response_item(
        "mcp-call-1",
        &ToolPayload::Function {
            arguments: "{}".to_string(),
        },
    );

    assert_eq!(
        response,
        ResponseInputItem::FunctionCallOutput {
            call_id: "mcp-call-1".to_string(),
            output: FunctionCallOutputPayload {
                body: FunctionCallOutputBody::ContentItems(vec![
                    FunctionCallOutputContentItem::InputText {
                        text: "Wall time: 1.2500 seconds\nOutput:".to_string(),
                    },
                    FunctionCallOutputContentItem::InputText {
                        text: "done".to_string(),
                    },
                ]),
                success: Some(true),
            },
        }
    );
}

#[test]
fn mcp_tool_output_response_item_truncates_large_structured_content() {
    let output = McpToolOutput {
        result: CallToolResult {
            content: vec![serde_json::json!({
                "type": "text",
                "text": "ignored when structured content is present",
            })],
            structured_content: Some(serde_json::json!({
                "items": "large structured value ".repeat(1_000),
            })),
            is_error: Some(false),
            meta: None,
        },
        tool_input: json!({}),
        result_metadata_capture_allowed: false,
        result_capture: Default::default(),
        wall_time: std::time::Duration::from_millis(1250),
        original_image_detail_supported: false,
        truncation_policy: TruncationPolicy::Bytes(128),
        truncated_output_dir: None,
    };

    assert_eq!(
        output.log_output(),
        format!(
            "Wall time: 1.2500 seconds\nOutput:\n{}",
            json!({"items": "large structured value ".repeat(1_000)})
        )
    );
    let response = output.to_response_item(
        "mcp-call-large",
        &ToolPayload::Function {
            arguments: "{}".to_string(),
        },
    );

    match response {
        ResponseInputItem::FunctionCallOutput { call_id, output } => {
            assert_eq!(call_id, "mcp-call-large");
            assert_eq!(output.success, Some(true));
            let text = output
                .body
                .to_text()
                .expect("MCP output should serialize as text");
            assert!(text.starts_with("Wall time: 1.2500 seconds\nOutput:\n"));
            assert!(text.contains("chars truncated"));
            assert!(!text.contains("ignored when structured content is present"));
        }
        other => panic!("expected FunctionCallOutput, got {other:?}"),
    }
}

#[test]
fn mcp_tool_output_response_item_preserves_content_items() {
    let image_url = "data:image/png;base64,AAA";
    let output = McpToolOutput {
        result: CallToolResult {
            content: vec![serde_json::json!({
                "type": "image",
                "mimeType": "image/png",
                "data": "AAA",
            })],
            structured_content: None,
            is_error: Some(false),
            meta: None,
        },
        tool_input: json!({}),
        result_metadata_capture_allowed: false,
        result_capture: Default::default(),
        wall_time: std::time::Duration::from_millis(500),
        original_image_detail_supported: false,
        truncation_policy: TruncationPolicy::Bytes(1024),
        truncated_output_dir: None,
    };

    let response = output.to_response_item(
        "mcp-call-2",
        &ToolPayload::Function {
            arguments: "{}".to_string(),
        },
    );

    match response {
        ResponseInputItem::FunctionCallOutput { output, .. } => {
            assert_eq!(
                output.content_items(),
                Some(
                    vec![
                        FunctionCallOutputContentItem::InputText {
                            text: "Wall time: 0.5000 seconds\nOutput:".to_string(),
                        },
                        FunctionCallOutputContentItem::InputImage {
                            image: ImageReference::Inline {
                                image_url: image_url.to_string()
                            },
                            detail: Some(DEFAULT_IMAGE_DETAIL),
                        },
                    ]
                    .as_slice()
                )
            );
            assert_eq!(
                output.body.to_text().as_deref(),
                Some("Wall time: 0.5000 seconds\nOutput:")
            );
        }
        other => panic!("expected FunctionCallOutput, got {other:?}"),
    }
}

#[test_case::test_case(TruncationPolicy::Bytes(64); "byte budget")]
#[test_case::test_case(TruncationPolicy::Tokens(1); "token budget")]
fn mcp_tool_output_code_mode_result_preserves_content_without_private_metadata(
    truncation_policy: TruncationPolicy,
) {
    let large_content = "large structured value ".repeat(1_000);
    let output = McpToolOutput {
        result: CallToolResult {
            content: vec![serde_json::json!({
                "type": "text",
                "text": "ignored",
            })],
            structured_content: Some(serde_json::json!({
                "content": large_content,
            })),
            is_error: Some(false),
            meta: Some(serde_json::json!({
                "hive_dispatch_id": "private-dispatch-id",
            })),
        },
        tool_input: json!({}),
        result_metadata_capture_allowed: false,
        result_capture: Default::default(),
        wall_time: std::time::Duration::from_millis(1250),
        original_image_detail_supported: false,
        truncation_policy,
        truncated_output_dir: None,
    };

    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let result = output.code_mode_result(&payload);

    assert_eq!(
        result,
        serde_json::json!({
            "content": [{
                "type": "text",
                "text": "ignored",
            }],
            "structuredContent": {
                "content": "large structured value ".repeat(1_000),
            },
            "isError": false,
        })
    );
    assert_eq!(
        output.result.meta,
        Some(serde_json::json!({ "hive_dispatch_id": "private-dispatch-id" }))
    );
}

#[test]
fn custom_tool_calls_can_derive_text_from_content_items() {
    let payload = ToolPayload::Custom {
        input: "patch".to_string(),
    };
    let response = FunctionToolOutput::from_content(
        vec![
            FunctionCallOutputContentItem::InputText {
                text: "line 1".to_string(),
            },
            FunctionCallOutputContentItem::InputImage {
                image: ImageReference::Inline {
                    image_url: "data:image/png;base64,AAA".to_string(),
                },
                detail: Some(DEFAULT_IMAGE_DETAIL),
            },
            FunctionCallOutputContentItem::InputText {
                text: "line 2".to_string(),
            },
        ],
        Some(true),
    )
    .to_response_item("call-99", &payload);

    match response {
        ResponseInputItem::CustomToolCallOutput {
            call_id, output, ..
        } => {
            let expected = vec![
                FunctionCallOutputContentItem::InputText {
                    text: "line 1".to_string(),
                },
                FunctionCallOutputContentItem::InputImage {
                    image: ImageReference::Inline {
                        image_url: "data:image/png;base64,AAA".to_string(),
                    },
                    detail: Some(DEFAULT_IMAGE_DETAIL),
                },
                FunctionCallOutputContentItem::InputText {
                    text: "line 2".to_string(),
                },
            ];
            assert_eq!(call_id, "call-99");
            assert_eq!(output.content_items(), Some(expected.as_slice()));
            assert_eq!(output.body.to_text().as_deref(), Some("line 1\nline 2"));
            assert_eq!(output.success, Some(true));
        }
        other => panic!("expected CustomToolCallOutput, got {other:?}"),
    }
}

#[test]
fn tool_search_payloads_roundtrip_as_tool_search_outputs() {
    let payload = ToolPayload::ToolSearch {
        arguments: SearchToolCallParams {
            query: "calendar".to_string(),
            limit: None,
        },
    };
    let response = ToolSearchOutput {
        tools: vec![LoadableToolSpec::Function(codex_tools::ResponsesApiTool {
            name: "create_event".to_string(),
            description: String::new(),
            strict: false,
            defer_loading: Some(true),
            parameters: codex_tools::JsonSchema::object(
                /*properties*/ Default::default(),
                /*required*/ None,
                /*additional_properties*/ None,
            ),
            output_schema: None,
        })],
    }
    .to_response_item("search-1", &payload);

    match response {
        ResponseInputItem::ToolSearchOutput {
            call_id,
            status,
            execution,
            tools,
        } => {
            assert_eq!(call_id, "search-1");
            assert_eq!(status, "completed");
            assert_eq!(execution, "client");
            assert_eq!(
                tools,
                vec![json!({
                    "type": "function",
                    "name": "create_event",
                    "description": "",
                    "strict": false,
                    "defer_loading": true,
                    "parameters": {
                        "type": "object",
                        "properties": {}
                    }
                })]
            );
        }
        other => panic!("expected ToolSearchOutput, got {other:?}"),
    }
}

#[test]
fn log_preview_uses_content_items_when_plain_text_is_missing() {
    let output = FunctionToolOutput::from_content(
        vec![FunctionCallOutputContentItem::InputText {
            text: "preview".to_string(),
        }],
        Some(true),
    );

    assert_eq!(output.log_output(), "preview");
    assert_eq!(
        function_call_output_content_items_to_text(&output.body),
        Some("preview".to_string())
    );
}

#[test]
fn exec_command_tool_output_formats_truncated_response() {
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let output = ExecCommandToolOutput {
        event_call_id: "call-42".to_string(),
        chunk_id: "abc123".to_string(),
        wall_time: std::time::Duration::from_millis(1250),
        raw_output: "token one token two token three token four token five".into(),
        truncation_policy: TruncationPolicy::Tokens(10_000),
        max_output_tokens: Some(4),
        process_id: None,
        exit_code: Some(0),
        original_token_count: Some(10),
        hook_command: None,
        tool_cwd: None,
        truncated_output_dir: None,
        change_notice: None,
    };
    assert_eq!(
        output.log_output(),
        "Chunk ID: abc123\nWall time: 1.2500 seconds\nProcess exited with code 0\nOriginal token count: 10\nOutput:\ntoken one token two token three token four token five"
    );
    let response = output.to_response_item("call-42", &payload);

    match response {
        ResponseInputItem::FunctionCallOutput { call_id, output } => {
            assert_eq!(call_id, "call-42");
            assert_eq!(output.success, Some(true));
            let text = output
                .body
                .to_text()
                .expect("exec output should serialize as text");
            assert_regex_match(
                r#"(?sx)
                    ^Chunk\ ID:\ abc123
                    \nWall\ time:\ \d+\.\d{4}\ seconds
                    \nProcess\ exited\ with\ code\ 0
                    \nOriginal\ token\ count:\ 10
                    \nOutput:
                    \n.*tokens\ truncated.*
                    $"#,
                &text,
            );
        }
        other => panic!("expected FunctionCallOutput, got {other:?}"),
    }
}

#[test]
fn exec_command_tool_output_reserves_metadata_budget_and_preserves_policy_units() {
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let raw_output = (1..=150)
        .map(|line| format!("{line}\n"))
        .collect::<String>();

    for (policy, marker) in [
        (TruncationPolicy::Bytes(200), "chars truncated"),
        (TruncationPolicy::Tokens(50), "tokens truncated"),
    ] {
        let response = ExecCommandToolOutput {
            event_call_id: "call-42".to_string(),
            chunk_id: "abc123".to_string(),
            wall_time: std::time::Duration::from_millis(/*millis*/ 1250),
            raw_output: raw_output.as_str().into(),
            truncation_policy: policy,
            max_output_tokens: None,
            process_id: None,
            exit_code: Some(0),
            original_token_count: Some(123),
            hook_command: None,
            tool_cwd: None,
            truncated_output_dir: None,
            change_notice: None,
        }
        .to_response_item("call-42", &payload);

        let ResponseInputItem::FunctionCallOutput { output, .. } = response else {
            panic!("expected FunctionCallOutput");
        };
        let text = output
            .body
            .to_text()
            .expect("exec output should serialize as text");

        assert!(text.len() <= (policy * 1.2).byte_budget());
        assert_eq!(text.matches(marker).count(), 1);
        assert!(text.contains("Original token count: 123"));
        assert!(text.contains("Total output lines: 150"));
        assert!(text.contains("\n1\n2\n3\n"));
        assert!(text.ends_with("149\n150\n"));
    }
}

#[test]
fn exec_command_tool_output_preserves_omission_metadata_when_truncated() {
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let marker = format_output_omission_marker(/*omitted_bytes*/ 123_456);
    let raw_output = format!(
        "HEAD-{}\n{marker}\nTAIL-{}",
        "a".repeat(/*n*/ 100),
        "z".repeat(/*n*/ 100)
    );
    let mut output = ExecCommandToolOutput {
        event_call_id: "call-omitted".to_string(),
        chunk_id: "abc123".to_string(),
        wall_time: std::time::Duration::from_millis(/*millis*/ 1250),
        raw_output: CapturedStream {
            text: raw_output.clone(),
            omitted_bytes: 123_456,
        },
        truncation_policy: TruncationPolicy::Tokens(10_000),
        max_output_tokens: Some(4),
        process_id: None,
        exit_code: Some(0),
        original_token_count: Some(42_000),
        hook_command: None,
        tool_cwd: None,
        truncated_output_dir: None,
        change_notice: None,
    };
    let expected_header = "Chunk ID: abc123\nWall time: 1.2500 seconds\nProcess exited with code 0\nOriginal token count: 42000\nOutput:\n";
    assert_eq!(
        output.log_output(),
        format!("{expected_header}{raw_output}")
    );
    let response = output.to_response_item("call-omitted", &payload);

    // Collection may report omitted bytes without including the marker in its text.
    output.raw_output.text = "remaining output".to_string();
    assert_eq!(
        output.log_output(),
        format!("{expected_header}{marker}\nremaining output")
    );

    let ResponseInputItem::FunctionCallOutput { output, .. } = response else {
        panic!("expected FunctionCallOutput");
    };
    let text = output
        .body
        .to_text()
        .expect("exec output should serialize as text");
    assert!(text.contains("Original token count: 42000"));
    assert!(text.contains("Warning: truncated output (original token count: 42000)"));
    assert_eq!(text.matches(&marker).count(), 1);
}

#[test]
fn apply_patch_output_appends_change_notice_without_modifying_host_text() {
    let output = ApplyPatchToolOutput::from_text("Success. Updated files:\nM foo.rs\n".to_string())
        .with_change_notice(Some(ToolChangeNotice {
            change_id: "amber1".to_string(),
            incomplete_notes: vec!["\"foo.rs\": baseline unavailable".to_string()],
        }));
    let payload = ToolPayload::Custom {
        input: String::new(),
    };
    let ResponseInputItem::CustomToolCallOutput {
        output: response_payload,
        ..
    } = output.to_response_item("call-patch", &payload)
    else {
        panic!("expected CustomToolCallOutput");
    };
    let FunctionCallOutputBody::ContentItems(items) = response_payload.body else {
        panic!("expected content items");
    };
    assert_eq!(
        items,
        vec![
            FunctionCallOutputContentItem::InputText {
                text: "Success. Updated files:\nM foo.rs\n".to_string(),
            },
            FunctionCallOutputContentItem::InputText {
                text: "amber1\nCapture incomplete: \"foo.rs\": baseline unavailable".to_string(),
            },
        ]
    );
    assert_eq!(
        output.code_mode_result(&payload),
        serde_json::json!({
            "output": "Success. Updated files:\nM foo.rs\n",
            "change_id": "amber1",
            "capture_incomplete": ["\"foo.rs\": baseline unavailable"],
        })
    );
}

#[test]
fn exec_command_output_appends_change_notice_as_separate_text_item() {
    let output = ExecCommandToolOutput {
        event_call_id: "call-shell".to_string(),
        chunk_id: "chunk1".to_string(),
        wall_time: Duration::from_millis(50),
        raw_output: CapturedStream {
            text: "ok\n".to_string(),
            omitted_bytes: 0,
        },
        truncation_policy: TruncationPolicy::Tokens(4000),
        max_output_tokens: None,
        process_id: None,
        exit_code: Some(0),
        original_token_count: Some(1),
        hook_command: None,
        tool_cwd: None,
        truncated_output_dir: None,
        change_notice: Some(ToolChangeNotice {
            change_id: "amber2".to_string(),
            incomplete_notes: Vec::new(),
        }),
    };
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let ResponseInputItem::FunctionCallOutput {
        output: response_payload,
        ..
    } = output.to_response_item("call-shell", &payload)
    else {
        panic!("expected FunctionCallOutput");
    };
    let FunctionCallOutputBody::ContentItems(items) = response_payload.body else {
        panic!("expected content items");
    };
    assert_eq!(items.len(), 2);
    assert_eq!(
        items[1],
        FunctionCallOutputContentItem::InputText {
            text: "amber2".to_string(),
        }
    );
    let code_mode = output.code_mode_result(&payload);
    assert_eq!(code_mode["change_id"], serde_json::json!("amber2"));
}

#[test]
fn tool_change_notice_skips_vcs_diagnostic_and_retained_worktree_records() {
    let make = |source_kind: codex_change_history::ChangeSourceKind, summary: Option<&str>| {
        codex_change_history::ChangeRecord {
            path_effects: Vec::new(),
            schema_version: 1,
            id: codex_change_history::ChangeId::new("a", 1).expect("id"),
            sequence: 1,
            recorded_at_ms: Some(0),
            metadata: codex_change_history::ChangeMetadata {
                thread_id: "thread-1".to_string(),
                session_id: "sess-1".to_string(),
                turn_id: "turn-1".to_string(),
                call_id: "call-1".to_string(),
                author: None,
                source_kind,
                workspace_root: std::path::PathBuf::from("/tmp/ws"),
                created_at: 1,
                exit_code: Some(0),
                summary: summary.map(str::to_string),
                claim_key: None,
            },
            files: vec![codex_change_history::FileEvidence {
                rel_path: "a.txt".to_string(),
                abs_path: std::path::PathBuf::from("/tmp/ws/a.txt"),
                moved_from: None,
                kind: codex_change_history::FileChangeKind::Add,
                before: codex_change_history::FileState::Missing,
                after: codex_change_history::FileState::Present {
                    blob_hash: "0".repeat(64),
                    byte_len: 3,
                    is_binary: false,
                },
                coverage: codex_change_history::CoverageStatus::Complete,
                scope: codex_change_history::ChangeScope::Workspace,
            }],
        }
    };

    assert_eq!(
        tool_change_notice_from_record(&make(
            codex_change_history::ChangeSourceKind::VcsDiagnostic,
            Some("git worktree add .worktrees/task -b task"),
        )),
        None
    );
    assert_eq!(
        tool_change_notice_from_record(&make(
            codex_change_history::ChangeSourceKind::ShellWrite,
            Some("git worktree add .worktrees/task -b task"),
        )),
        None
    );
    let mixed = tool_change_notice_from_record(&make(
        codex_change_history::ChangeSourceKind::ShellWrite,
        Some("git worktree add .worktrees/task -b task && echo hi > a.txt"),
    ))
    .expect("mixed command still emits change notice");
    assert_eq!(mixed.change_id, "amber1");
}

fn test_change_record(
    files: Vec<codex_change_history::FileEvidence>,
) -> codex_change_history::ChangeRecord {
    codex_change_history::ChangeRecord {
        path_effects: Vec::new(),
        schema_version: 1,
        id: codex_change_history::ChangeId::new("a", 1).expect("valid change id"),
        sequence: 1,
        recorded_at_ms: Some(1_700_000_000_000),
        metadata: codex_change_history::ChangeMetadata {
            thread_id: "thread-1".to_string(),
            session_id: "session-1".to_string(),
            turn_id: "turn-1".to_string(),
            call_id: "call-1".to_string(),
            author: None,
            source_kind: codex_change_history::ChangeSourceKind::ShellWrite,
            workspace_root: PathBuf::from("/workspace"),
            created_at: 1_700_000_000,
            exit_code: Some(0),
            summary: None,
            claim_key: None,
        },
        files,
    }
}

fn test_file_evidence(
    rel_path: &str,
    coverage: codex_change_history::CoverageStatus,
) -> codex_change_history::FileEvidence {
    codex_change_history::FileEvidence {
        rel_path: rel_path.to_string(),
        abs_path: PathBuf::from("/workspace").join(rel_path),
        moved_from: None,
        kind: codex_change_history::FileChangeKind::Modify,
        before: codex_change_history::FileState::Missing,
        after: codex_change_history::FileState::Missing,
        coverage,
        scope: codex_change_history::ChangeScope::Workspace,
    }
}

#[test]
fn tool_change_notice_groups_500_files_sharing_one_partial_reason() {
    let files = (0..500)
        .map(|idx| {
            test_file_evidence(
                &format!("src/file_{idx:03}.rs"),
                codex_change_history::CoverageStatus::Partial {
                    reason: "SIP-protected binary executed".to_string(),
                },
            )
        })
        .collect();
    let record = test_change_record(files);

    let notice = tool_change_notice_from_record(&record).expect("authored record produces notice");
    assert_eq!(
        notice.incomplete_notes,
        vec![
            "SIP-protected binary executed (500 files, e.g. \"src/file_000.rs\", \"src/file_001.rs\")"
                .to_string()
        ]
    );
    assert_eq!(
        notice.format_notice(),
        format!(
            "{}\nCapture incomplete: SIP-protected binary executed (500 files, e.g. \"src/file_000.rs\", \"src/file_001.rs\")",
            record.id
        )
    );
}

#[test]
fn tool_change_notice_keeps_distinct_per_file_reasons_and_groups_shared_ones() {
    let record = test_change_record(vec![
        test_file_evidence("ok.rs", codex_change_history::CoverageStatus::Complete),
        test_file_evidence(
            "huge.bin",
            codex_change_history::CoverageStatus::Partial {
                reason: "exceeded snapshot size limit".to_string(),
            },
        ),
        test_file_evidence(
            "a.rs",
            codex_change_history::CoverageStatus::Partial {
                reason: "concurrent write to same file".to_string(),
            },
        ),
        test_file_evidence(
            "missing.rs",
            codex_change_history::CoverageStatus::MissingBaseline {
                reason: "baseline unreadable".to_string(),
            },
        ),
        test_file_evidence(
            "b.rs",
            codex_change_history::CoverageStatus::Partial {
                reason: "concurrent write to same file".to_string(),
            },
        ),
    ]);

    let notice = tool_change_notice_from_record(&record).expect("authored record produces notice");
    assert_eq!(
        notice.incomplete_notes,
        vec![
            "\"huge.bin\": exceeded snapshot size limit".to_string(),
            "concurrent write to same file (2 files: \"a.rs\", \"b.rs\")".to_string(),
            "\"missing.rs\": baseline unreadable".to_string(),
        ]
    );
    assert_eq!(
        notice.format_notice(),
        format!(
            "{}\nCapture incomplete: \"huge.bin\": exceeded snapshot size limit; concurrent write to same file (2 files: \"a.rs\", \"b.rs\"); \"missing.rs\": baseline unreadable",
            record.id
        )
    );
}

#[test]
fn tool_change_notice_bounds_many_distinct_per_file_reasons_when_formatted() {
    let files = (1..=12)
        .map(|idx| {
            test_file_evidence(
                &format!("f{idx}.rs"),
                codex_change_history::CoverageStatus::MissingBaseline {
                    reason: format!("unreadable baseline #{idx}"),
                },
            )
        })
        .collect();
    let record = test_change_record(files);

    let notice = tool_change_notice_from_record(&record).expect("authored record produces notice");
    assert_eq!(notice.incomplete_notes.len(), 12);
    let formatted = notice.format_notice();
    let (_, suffix) = formatted
        .split_once('\n')
        .expect("expected incomplete suffix line");
    assert!(suffix.contains("\"f1.rs\": unreadable baseline #1"));
    assert!(suffix.contains("\"f5.rs\": unreadable baseline #5"));
    assert!(!suffix.contains("\"f6.rs\":"));
    assert!(suffix.ends_with("; ... (+7 more)"));
}

#[test]
fn exec_command_code_mode_result_exposes_grouped_capture_incomplete_warnings() {
    let record = test_change_record(vec![
        test_file_evidence(
            "one.txt",
            codex_change_history::CoverageStatus::Partial {
                reason: "file exceeds 8388608-byte capture limit (9000000 bytes)".to_string(),
            },
        ),
        test_file_evidence(
            "two.txt",
            codex_change_history::CoverageStatus::Partial {
                reason: "file exceeds 8388608-byte capture limit (9000000 bytes)".to_string(),
            },
        ),
        test_file_evidence("index.txt", codex_change_history::CoverageStatus::Complete),
    ]);
    let notice = tool_change_notice_from_record(&record).expect("authored record produces notice");
    let output = ExecCommandToolOutput {
        event_call_id: "call-shell".to_string(),
        chunk_id: "chunk1".to_string(),
        wall_time: Duration::from_millis(50),
        raw_output: CapturedStream {
            text: "ok\n".to_string(),
            omitted_bytes: 0,
        },
        truncation_policy: TruncationPolicy::Tokens(4000),
        max_output_tokens: None,
        process_id: None,
        exit_code: Some(0),
        original_token_count: Some(1),
        hook_command: None,
        tool_cwd: None,
        truncated_output_dir: None,
        change_notice: Some(notice),
    };
    let payload = ToolPayload::Function {
        arguments: "{}".to_string(),
    };
    let code_mode = output.code_mode_result(&payload);
    assert_eq!(code_mode["change_id"], serde_json::json!("amber1"));
    assert_eq!(
        code_mode["capture_incomplete"],
        serde_json::json!([
            "file exceeds 8388608-byte capture limit (9000000 bytes) (2 files: \"one.txt\", \"two.txt\")"
        ])
    );
}

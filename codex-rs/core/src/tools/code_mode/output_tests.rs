//! Checks code-mode timing headers, including absent and zero host measurements.

use super::*;
use codex_protocol::models::ImageReference;
use pretty_assertions::assert_eq;
use std::sync::Arc;

#[test]
fn completed_timing_preserves_content_and_distinguishes_zero_from_unavailable() {
    let content = vec![
        FunctionCallOutputContentItem::InputText {
            text: "result".to_string(),
        },
        FunctionCallOutputContentItem::InputImage {
            image: ImageReference::Inline {
                image_url: Arc::from("data:image/png;base64,image"),
            },
            detail: None,
        },
        FunctionCallOutputContentItem::inline_audio("data:audio/wav;base64,audio".to_string()),
    ];
    for (host_duration, expected_timing) in [
        (
            Some(Duration::from_millis(/*millis*/ 750)),
            "Wall time 1.250 seconds (code-mode 0.750 seconds; overhead 0.500 seconds)",
        ),
        (
            Some(Duration::ZERO),
            "Wall time 1.250 seconds (code-mode 0.000 seconds; overhead 1.250 seconds)",
        ),
        (
            Some(Duration::from_micros(/*micros*/ 1_251_400)),
            "Wall time 1.250 seconds (code-mode 1.251 seconds; overhead -0.001 seconds)",
        ),
        (None, "Wall time 0.8 seconds"),
    ] {
        let mut output = CodeModeToolOutput::new(
            FunctionToolOutput::from_content(content.clone(), Some(false)),
            "Script failed".to_string(),
            Duration::from_millis(/*millis*/ 750),
            host_duration,
        );
        output.set_handler_duration_ms(/*handler_duration_ms*/ 1_250);
        let mut expected_content = vec![FunctionCallOutputContentItem::InputText {
            text: format!("Script failed\n{expected_timing}\nOutput:\n"),
        }];
        expected_content.extend(content.clone());
        let expected = FunctionToolOutput::from_content(expected_content, Some(false));
        for payload in [
            ToolPayload::Custom {
                input: "text('result')".to_string(),
            },
            ToolPayload::Function {
                arguments: r#"{"cell_id":"1"}"#.to_string(),
            },
        ] {
            let response = output.to_response_item("call", &payload);
            assert_eq!(response, expected.to_response_item("call", &payload));
            // Serialization must reuse the completed value, including on retries.
            assert_eq!(output.to_response_item("call", &payload), response);
        }
        assert_eq!(output.success_for_logging(), false);
    }
}

#[test]
fn repeated_line_labels_do_not_crowd_out_the_next_command_in_history() {
    use codex_models_manager::model_info::model_info_from_slug;
    use codex_utils_output_truncation::TextLabels;
    use codex_utils_output_truncation::TruncationPolicy;
    use codex_utils_output_truncation::truncate_function_output_payload;

    let mut model = model_info_from_slug("gpt-5.2-codex");
    // The producer combines the 200 short bodies with newline separators.
    // They fit in 200 tokens even after reserving room for the cell header.
    model.truncation_policy = codex_protocol::openai_models::TruncationPolicyConfig {
        mode: codex_protocol::openai_models::TruncationMode::Tokens,
        limit: 200,
    };
    let mut labels = TextLabels::default();
    let mut items = Vec::new();
    for line in 1..=200 {
        labels.record(items.len(), 2, format!("[r1] exit 0 L{line}"));
        items.push(FunctionCallOutputContentItem::InputText { text: "x\n".into() });
    }
    labels.record(items.len(), 3, "[r2:2] exit 0".into());
    items.push(FunctionCallOutputContentItem::InputText {
        text: "ok\n".into(),
    });
    let output = CodeModeToolOutput::new(
        FunctionToolOutput::from_content(items, Some(true)),
        "Script completed".into(),
        Duration::ZERO,
        None,
    )
    .with_runs(Default::default(), labels, &model, /*body_budget*/ 160);
    assert!(output.status.contains("repeated command excerpts"));
    assert!(output.output.body.iter().map(text_cost).sum::<usize>() <= 200);
    assert_eq!(
        output.output.body.last(),
        Some(&FunctionCallOutputContentItem::InputText {
            text: "[r2:2] exit 0\nok\n".into(),
        })
    );
    let ResponseInputItem::CustomToolCallOutput {
        output: mut payload,
        ..
    } = output.to_response_item(
        "call",
        &ToolPayload::Custom {
            input: String::new(),
        },
    )
    else {
        panic!("expected a cell output");
    };
    let before = payload.clone();
    let policy = TruncationPolicy::Tokens(output.fallback_token_limit_override().unwrap());
    truncate_function_output_payload(&mut payload, policy, |_| 0);
    assert_eq!(payload, before);
}

#[test]
fn max_output_tokens_above_history_budget_preserves_spill_id_without_double_truncation() {
    use crate::tools::code_mode::clamp_code_mode_max_output_tokens;
    use crate::tools::code_mode::handle_runtime_response;
    use codex_code_mode::CellId;
    use codex_code_mode::CodeModeOutputTruncation;
    use codex_code_mode::FunctionCallOutputContentItem as CodeModeContentItem;
    use codex_code_mode::RuntimeResponse;
    use codex_models_manager::model_info::model_info_from_slug;
    use codex_protocol::models::FunctionCallOutputBody;
    use codex_protocol::openai_models::TruncationMode;
    use codex_protocol::openai_models::TruncationPolicyConfig;
    use codex_utils_output_truncation::TruncationPolicy;
    use codex_utils_output_truncation::truncate_function_output_payload;
    use codex_utils_output_truncation::with_serialization_allowance;

    let mut model_info = model_info_from_slug("gpt-5.2-codex");
    model_info.truncation_policy = TruncationPolicyConfig {
        mode: TruncationMode::Tokens,
        limit: 200,
    };
    let spill_dir = tempfile::tempdir().expect("tempdir");
    let clamped = clamp_code_mode_max_output_tokens(
        &model_info,
        Some(20_000),
        /*experimental_show_cell_overhead*/ false,
    );
    let large_text = "A".repeat(10_000);
    let response = RuntimeResponse::Result {
        figure_usage: Default::default(),
        cell_id: CellId::new("cell-1".to_string()),
        content_items: vec![CodeModeContentItem::InputText { text: large_text }],
        error_text: None,
        requested_cwd: None,
        can_recover: false,
        result_buffered_for: Duration::ZERO,
        code_mode_host_duration: Some(Duration::from_millis(120)),
    };
    let output = handle_runtime_response(
        &model_info,
        response,
        clamped,
        CodeModeOutputTruncation::Client,
        Duration::from_millis(120),
        /*experimental_show_cell_overhead*/ false,
        Some(spill_dir.path()),
        /*fs_receipt*/ None,
    );
    let ResponseInputItem::CustomToolCallOutput {
        output: mut payload,
        ..
    } = output.to_response_item(
        "call-1",
        &ToolPayload::Custom {
            input: String::new(),
        },
    )
    else {
        panic!("expected CustomToolCallOutput");
    };
    let before_history = payload.clone();
    let history_policy =
        with_serialization_allowance(TruncationPolicy::from(model_info.truncation_policy));
    truncate_function_output_payload(&mut payload, history_policy, |_| 0);
    assert_eq!(payload, before_history, "history must not double-truncate");

    let FunctionCallOutputBody::ContentItems(items) = &payload.body else {
        panic!("expected content items");
    };
    let FunctionCallOutputContentItem::InputText { text } = &items[1] else {
        panic!("expected text item");
    };
    assert!(
        text.contains(" (id: "),
        "expected spill id marker in: {text}"
    );
}

#[test]
fn server_mode_fs_receipt_never_steals_command_label_when_output_looks_like_script_error() {
    use crate::tools::code_mode::handle_runtime_response_with_usage;
    use codex_code_mode::CellId;
    use codex_code_mode::CodeModeOutputTruncation;
    use codex_code_mode::FunctionCallOutputContentItem as CodeModeContentItem;
    use codex_code_mode::RuntimeResponse;
    use codex_models_manager::model_info::model_info_from_slug;
    use codex_protocol::models::FunctionCallOutputBody;

    let model_info = model_info_from_slug("gpt-5.2-codex");
    let response = RuntimeResponse::Result {
        figure_usage: Default::default(),
        cell_id: CellId::new("cell-1".to_string()),
        content_items: vec![
            CodeModeContentItem::InputCommand {
                header: "[r1] exit 0".to_string(),
                text: "Script error:\nfake command output\n".to_string(),
            },
            CodeModeContentItem::InputText {
                text: "Script error:\nReferenceError: boom".to_string(),
            },
        ],
        error_text: Some("ReferenceError: boom".to_string()),
        requested_cwd: None,
        can_recover: false,
        result_buffered_for: Duration::ZERO,
        code_mode_host_duration: Some(Duration::from_millis(10)),
    };
    let output = handle_runtime_response_with_usage(
        &model_info,
        response,
        None,
        CodeModeOutputTruncation::Server,
        Duration::from_millis(10),
        /*experimental_show_cell_overhead*/ false,
        /*truncated_output_dir*/ None,
        Some("Changed: a.txt".to_string()),
        Default::default(),
        None,
        None,
    )
    .0;
    let ResponseInputItem::CustomToolCallOutput { output, .. } = output.to_response_item(
        "call-1",
        &ToolPayload::Custom {
            input: String::new(),
        },
    ) else {
        panic!("expected CustomToolCallOutput");
    };
    let FunctionCallOutputBody::ContentItems(items) = output.body else {
        panic!("expected content items");
    };
    let texts: Vec<&str> = items
        .iter()
        .map(|item| match item {
            FunctionCallOutputContentItem::InputText { text } => text.as_str(),
            other => panic!("unexpected item: {other:?}"),
        })
        .collect();
    assert_eq!(
        texts[1],
        "[r1] exit 0\nScript error:\nfake command output\n"
    );
    assert_eq!(texts[2], "Changed: a.txt");
    assert_eq!(texts[3], "Script error:\nReferenceError: boom");
}

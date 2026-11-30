use codex_protocol::models::AudioReference;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ImageReference;
use codex_protocol::models::ResponseInputItem;
use pretty_assertions::assert_eq;

use super::MAX_INCOMPLETE_NOTES;
use super::MAX_INCOMPLETE_SUFFIX_BYTES;
use super::ToolChangeNotice;
use super::response_input_to_code_mode_result;

#[test]
fn code_mode_text_preserves_message_content() {
    let response = ResponseInputItem::Message {
        role: "user".to_string(),
        content: vec![
            ContentItem::InputText {
                text: "Input text".to_string(),
            },
            ContentItem::OutputText {
                text: "Output text".to_string(),
                annotations: Some(vec![serde_json::json!({"type": "citation"})]),
                logprobs: Some(vec![serde_json::json!({"token": "Output"})]),
            },
            ContentItem::InputImage {
                image: ImageReference::File {
                    file_id: "file_123".to_string(),
                },
                detail: None,
            },
            ContentItem::InputImage {
                image: ImageReference::Inline {
                    image_url: "data:image/png;base64,abc".to_string(),
                },
                detail: None,
            },
            ContentItem::InputAudio {
                audio: AudioReference::Inline {
                    audio_url: "data:audio/wav;base64,def".to_string(),
                },
            },
            ContentItem::InputAudio {
                audio: AudioReference::File {
                    file_id: "file_audio".to_string(),
                },
            },
        ],
        phase: None,
    };

    assert_eq!(
        response_input_to_code_mode_result(response),
        serde_json::json!(
            "Input text\nOutput text\nfile_123\ndata:image/png;base64,abc\ndata:audio/wav;base64,def\nfile_audio"
        )
    );
}

#[test]
fn format_many_deduplicates_ids_and_short_incomplete_notes() {
    let notices = vec![
        ToolChangeNotice {
            change_id: "amber1".to_string(),
            incomplete_notes: vec![
                "SIP-protected binary (500 files)".to_string(),
                String::new(),
            ],
        },
        ToolChangeNotice {
            change_id: "amber1".to_string(),
            incomplete_notes: vec![
                "SIP-protected binary (500 files)".to_string(),
                "\"b.rs\": baseline unavailable".to_string(),
            ],
        },
    ];

    assert_eq!(
        ToolChangeNotice::format_many(&notices),
        "amber1\nCapture incomplete: SIP-protected binary (500 files); \"b.rs\": baseline unavailable"
    );
}

#[test]
fn format_many_caps_distinct_incomplete_notes_with_overflow_count() {
    let notice = ToolChangeNotice {
        change_id: "amber1".to_string(),
        incomplete_notes: (1..=8)
            .map(|idx| format!("\"f{idx}.rs\": reason {idx}"))
            .collect(),
    };

    let formatted = notice.format_notice();
    let expected_omitted = 8 - MAX_INCOMPLETE_NOTES;
    assert_eq!(
        formatted,
        format!(
            "amber1\nCapture incomplete: \"f1.rs\": reason 1; \"f2.rs\": reason 2; \"f3.rs\": reason 3; \"f4.rs\": reason 4; \"f5.rs\": reason 5; ... (+{expected_omitted} more)"
        )
    );
}

#[test]
fn format_many_bounds_incomplete_suffix_by_byte_budget() {
    let long_reason = "x".repeat(180);
    let notice = ToolChangeNotice {
        change_id: "amber1".to_string(),
        incomplete_notes: (1..=4)
            .map(|idx| format!("\"file_{idx}.rs\": {long_reason}"))
            .collect(),
    };

    let formatted = notice.format_notice();
    let (_, suffix) = formatted
        .split_once('\n')
        .expect("expected change id and incomplete suffix lines");
    assert!(
        suffix.len() <= MAX_INCOMPLETE_SUFFIX_BYTES,
        "suffix len {} exceeded budget {MAX_INCOMPLETE_SUFFIX_BYTES}: {suffix}",
        suffix.len()
    );
    assert!(suffix.contains("\"file_1.rs\":"));
    assert!(suffix.contains("\"file_2.rs\":"));
    assert!(!suffix.contains("\"file_3.rs\":"));
    assert!(suffix.ends_with("; ... (+2 more)"));
}

#[test]
fn format_many_truncates_oversized_first_note_on_utf8_boundary() {
    let multibyte = "é".repeat(400);
    let single = ToolChangeNotice {
        change_id: "amber1".to_string(),
        incomplete_notes: vec![multibyte.clone()],
    };
    let single_formatted = single.format_notice();
    let (_, single_suffix) = single_formatted
        .split_once('\n')
        .expect("expected incomplete suffix line");
    assert!(single_suffix.len() <= MAX_INCOMPLETE_SUFFIX_BYTES);
    assert!(single_suffix.ends_with("..."));

    let multi = ToolChangeNotice {
        change_id: "amber2".to_string(),
        incomplete_notes: vec![
            multibyte,
            "\"b.rs\": baseline unavailable".to_string(),
            "\"c.rs\": size limit".to_string(),
        ],
    };
    let multi_formatted = multi.format_notice();
    let (_, multi_suffix) = multi_formatted
        .split_once('\n')
        .expect("expected incomplete suffix line");
    assert!(multi_suffix.len() <= MAX_INCOMPLETE_SUFFIX_BYTES);
    assert!(multi_suffix.ends_with("... (+2 more)"));
}

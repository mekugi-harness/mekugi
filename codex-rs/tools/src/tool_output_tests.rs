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

#[test]
fn format_many_keeps_all_notes_fitting_exact_byte_budget_without_false_overflow() {
    let two_notes = ToolChangeNotice {
        change_id: "amber1".to_string(),
        incomplete_notes: vec!["a".repeat(480), "b".repeat(10)],
    };
    let formatted_two = two_notes.format_notice();
    let (_, two_suffix) = formatted_two
        .split_once('\n')
        .expect("expected incomplete suffix line");
    let expected_two = format!(
        "Capture incomplete: {}; {}",
        "a".repeat(480),
        "b".repeat(10)
    );
    assert_eq!(expected_two.len(), MAX_INCOMPLETE_SUFFIX_BYTES);
    assert_eq!(two_suffix, expected_two);

    let three_notes = ToolChangeNotice {
        change_id: "amber2".to_string(),
        incomplete_notes: vec!["x".repeat(240), "y".repeat(240), "z".repeat(8)],
    };
    let formatted_three = three_notes.format_notice();
    let (_, three_suffix) = formatted_three
        .split_once('\n')
        .expect("expected incomplete suffix line");
    let expected_three = format!(
        "Capture incomplete: {}; {}; {}",
        "x".repeat(240),
        "y".repeat(240),
        "z".repeat(8)
    );
    assert_eq!(expected_three.len(), MAX_INCOMPLETE_SUFFIX_BYTES);
    assert_eq!(three_suffix, expected_three);

    let exact_max_notes = ToolChangeNotice {
        change_id: "amber3".to_string(),
        incomplete_notes: (1..=MAX_INCOMPLETE_NOTES)
            .map(|idx| format!("\"f{idx}.rs\": reason {idx}"))
            .collect(),
    };
    let formatted_max = exact_max_notes.format_notice();
    assert!(!formatted_max.contains("more)"));
    assert!(formatted_max.contains("\"f5.rs\": reason 5"));
}

#[test]
fn format_many_truncates_first_note_at_overflow_reserve_boundary() {
    let second = "b".repeat(100);

    // 20 (prefix) + 477 (note0) + 15 ("; ... (+1 more)") == 512 -> note0 fits intact.
    let fits_intact = ToolChangeNotice {
        change_id: "amber1".to_string(),
        incomplete_notes: vec!["a".repeat(477), second.clone()],
    };
    let formatted_intact = fits_intact.format_notice();
    let (_, suffix_intact) = formatted_intact
        .split_once('\n')
        .expect("expected incomplete suffix line");
    assert_eq!(suffix_intact.len(), MAX_INCOMPLETE_SUFFIX_BYTES);
    assert_eq!(
        suffix_intact,
        format!("Capture incomplete: {}; ... (+1 more)", "a".repeat(477))
    );

    // 478 and 479 bytes exceed 512 with "; ... (+1 more)" reserved; note0 must actually be
    // truncated rather than gluing "... (+1 more)" onto an untruncated note without "; ".
    for len in [478usize, 479] {
        let note0 = "a".repeat(len);
        let notice = ToolChangeNotice {
            change_id: "amber2".to_string(),
            incomplete_notes: vec![note0.clone(), second.clone()],
        };
        let formatted = notice.format_notice();
        let (_, suffix) = formatted
            .split_once('\n')
            .expect("expected incomplete suffix line");
        assert!(suffix.len() <= MAX_INCOMPLETE_SUFFIX_BYTES);
        assert!(suffix.ends_with("... (+1 more)"));
        let rendered_prefix = suffix
            .strip_prefix("Capture incomplete: ")
            .and_then(|s| s.strip_suffix("... (+1 more)"))
            .expect("expected truncated prefix with overflow tail");
        assert!(
            rendered_prefix.len() < note0.len(),
            "expected first note of len {len} to be truncated, got {rendered_prefix:?}"
        );
    }
}

#[cfg(test)]
mod bug_properties {
    use super::*;

    struct SplitMix64(u64);
    impl SplitMix64 {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn usize(&mut self, max: usize) -> usize {
            if max == 0 {
                0
            } else {
                (self.next_u64() as usize) % max
            }
        }
        fn note(&mut self, max_len: usize) -> String {
            let alphabet = ["a", "b", "x", " ", "/", ".", "é", "日", "🚀"];
            let len = self.usize(max_len) + 1;
            let mut out = String::new();
            for _ in 0..len {
                out.push_str(alphabet[self.usize(alphabet.len())]);
            }
            out
        }
    }

    /// Property test for b19b7e7cf8: ToolChangeNotice::format_many always bounds the
    /// Capture incomplete suffix to <= 512 bytes, deduplicates IDs and notes, and
    /// never falsely truncates when <= 5 unique notes fit within 512 bytes.
    #[test]
    fn prop_format_many_bounds_and_no_false_truncation() {
        let mut rng = SplitMix64(0xb19b_7e7c_f800_0001);
        for case in 0..256 {
            let notice_count = rng.usize(12) + 1;
            let mut notices = Vec::with_capacity(notice_count);
            for _ in 0..notice_count {
                let id_num = rng.usize(5);
                let note_count = rng.usize(4);
                let mut notes = Vec::with_capacity(note_count);
                for _ in 0..note_count {
                    notes.push(rng.note(120));
                }
                notices.push(ToolChangeNotice {
                    change_id: if id_num == 0 {
                        String::new()
                    } else {
                        format!("amber{id_num}")
                    },
                    incomplete_notes: notes,
                });
            }

            let formatted = ToolChangeNotice::format_many(&notices);
            if let Some(incomplete_line) = formatted
                .lines()
                .find(|l| l.starts_with("Capture incomplete: "))
            {
                assert!(
                    incomplete_line.len() <= 512,
                    "case {case}: incomplete suffix exceeded 512 bytes ({}): {incomplete_line:?}",
                    incomplete_line.len()
                );
            }

            let mut unique_notes: Vec<&str> = Vec::new();
            for n in &notices {
                for note in &n.incomplete_notes {
                    if !note.is_empty() && !unique_notes.contains(&note.as_str()) {
                        unique_notes.push(note.as_str());
                    }
                }
            }
            if !unique_notes.is_empty() && unique_notes.len() <= 5 {
                let full_len = "Capture incomplete: ".len()
                    + unique_notes.iter().map(|s| s.len()).sum::<usize>()
                    + 2 * (unique_notes.len() - 1);
                if full_len <= 512 {
                    let expected = format!("Capture incomplete: {}", unique_notes.join("; "));
                    assert!(
                        formatted.lines().any(|l| l == expected),
                        "case {case}: falsely truncated <=5 notes fitting 512 bytes: got {formatted:?}, want {expected:?}"
                    );
                }
            }
        }
    }
}

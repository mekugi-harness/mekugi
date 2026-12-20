use super::*;
use codex_protocol::models::ImageReference;
use codex_protocol::user_input::TextElement;
use pretty_assertions::assert_eq;

fn record(id: &str, content: Vec<UserInput>) -> QueuedUserSubmissionRecord {
    let payload = serde_json::to_string(&TurnInput::UserInput {
        content,
        client_id: Some(format!("client-{id}")),
    })
    .expect("serialize queued user input");
    QueuedUserSubmissionRecord {
        id: id.to_string(),
        thread_id: ThreadId::new(),
        payload,
    }
}

#[test]
fn coalesce_merges_text_and_shifts_text_elements() {
    let first = QueuedItem::try_from(record(
        "1",
        vec![UserInput::Text {
            text: "check @a.rs".to_string(),
            text_elements: vec![TextElement::new(
                ByteRange { start: 6, end: 11 },
                Some("@a.rs".to_string()),
            )],
        }],
    ))
    .expect("first item");
    let second = record(
        "2",
        vec![UserInput::Text {
            text: "and @b.rs".to_string(),
            text_elements: vec![TextElement::new(
                ByteRange { start: 4, end: 9 },
                Some("@b.rs".to_string()),
            )],
        }],
    );

    let (merged, consumed) = coalesce_leading_messages(first, std::iter::once(second));
    assert_eq!(consumed, vec!["1".to_string(), "2".to_string()]);
    assert_eq!(
        merged.input,
        QueuedInput::Message(TurnInput::UserInput {
            content: vec![UserInput::Text {
                text: "check @a.rs\nand @b.rs".to_string(),
                text_elements: vec![
                    TextElement::new(ByteRange { start: 6, end: 11 }, Some("@a.rs".to_string())),
                    TextElement::new(ByteRange { start: 16, end: 21 }, Some("@b.rs".to_string())),
                ],
            }],
            client_id: Some("client-1".to_string()),
        })
    );
}

#[test]
fn coalesce_preserves_image_boundaries_without_extra_newlines() {
    let img = UserInput::Image {
        image: ImageReference::Inline {
            image_url: "data:image/png;base64,AA==".to_string(),
        },
        detail: None,
    };
    let first = QueuedItem::try_from(record("1", vec![img.clone()])).expect("first item");
    let second = record(
        "2",
        vec![UserInput::Text {
            text: "caption".to_string(),
            text_elements: Vec::new(),
        }],
    );

    let (merged, consumed) = coalesce_leading_messages(first, std::iter::once(second));
    assert_eq!(consumed, vec!["1".to_string(), "2".to_string()]);
    assert_eq!(
        merged.input,
        QueuedInput::Message(TurnInput::UserInput {
            content: vec![
                img,
                UserInput::Text {
                    text: "caption".to_string(),
                    text_elements: Vec::new(),
                },
            ],
            client_id: Some("client-1".to_string()),
        })
    );
}

#[test]
fn coalesce_stops_before_exceeding_max_text_chars() {
    let first = QueuedItem::try_from(record(
        "1",
        vec![UserInput::Text {
            text: "a".repeat(MAX_USER_INPUT_TEXT_CHARS),
            text_elements: Vec::new(),
        }],
    ))
    .expect("first item");
    let second = record(
        "2",
        vec![UserInput::Text {
            text: "b".to_string(),
            text_elements: Vec::new(),
        }],
    );

    let (_merged, consumed) = coalesce_leading_messages(first, std::iter::once(second));
    assert_eq!(consumed, vec!["1".to_string()]);
}

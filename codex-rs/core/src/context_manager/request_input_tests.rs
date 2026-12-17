use super::message;
use super::project;
use codex_history::CodexHarnessMetadata;
use codex_history::ResponseItemEnvelope;
use codex_protocol::ResponseItemId;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ContentItemKind;
use codex_protocol::models::InternalChatMessageMetadataPassthrough;
use codex_protocol::models::ResponseItem;
use codex_protocol::models::input_text;
use pretty_assertions::assert_eq;
use std::path::PathBuf;

fn user_message_envelope(
    content: Vec<ContentItem>,
    spilled_path: Option<PathBuf>,
    passthrough: Option<InternalChatMessageMetadataPassthrough>,
) -> ResponseItemEnvelope {
    ResponseItemEnvelope {
        item: ResponseItem::Message {
            role: "user".to_owned(),
            content,
            id: Some(ResponseItemId::Text("user-item-1".to_owned())),
            status: None,
            encrypted_content: None,
            phase: None,
            internal_chat_message_metadata_passthrough: passthrough,
        },
        metadata: Some(CodexHarnessMetadata {
            spilled_user_message_path: spilled_path,
            ..Default::default()
        }),
    }
}

#[test]
fn projects_spilled_path_note_without_replacing_user_text_or_reading_disk() {
    let original_text = "x".repeat(300);
    // Intentionally nonexistent on disk: request projection must not perform filesystem I/O.
    let missing_path = PathBuf::from("/nonexistent/dir with spaces/user_messages/msg-deadbeef");
    let passthrough = InternalChatMessageMetadataPassthrough {
        content_item_kinds: Some(vec![ContentItemKind("user.text".to_owned())]),
        ..Default::default()
    };

    let projected = project(vec![user_message_envelope(
        vec![input_text(original_text.clone())],
        Some(missing_path),
        Some(passthrough.clone()),
    )]);

    assert_eq!(
        projected,
        vec![
            ResponseItem::Message {
                role: "user".to_owned(),
                content: vec![input_text(original_text)],
                id: Some(ResponseItemId::Text("user-item-1".to_owned())),
                status: None,
                encrypted_content: None,
                phase: None,
                internal_chat_message_metadata_passthrough: Some(passthrough),
            },
            ResponseItem::Message {
                role: "user".to_owned(),
                content: vec![input_text(
                    "[Verbatim user message saved at @'/nonexistent/dir with spaces/user_messages/msg-deadbeef']"
                        .to_owned(),
                )],
                id: None,
                status: None,
                encrypted_content: None,
                phase: None,
                internal_chat_message_metadata_passthrough: None,
            },
        ]
    );
}

#[test]
fn projects_spilled_path_alongside_file_attachment_frames() {
    let prompt = "Inspect these attached files carefully.".repeat(10);
    let upload = "<mekugi-file-attachments-v2>\n{\"id\":\"att-1\",\"frames\":[\"Attached file a.txt: hello\"]}\n</mekugi-file-attachments-v2>";
    let spilled_path = PathBuf::from("/tmp/mekugi-session-s1/user_messages/msg-01234567");
    let passthrough = InternalChatMessageMetadataPassthrough {
        content_item_kinds: Some(vec![
            ContentItemKind("user.text".to_owned()),
            ContentItemKind("user.text".to_owned()),
        ]),
        ..Default::default()
    };

    let projected = project(vec![user_message_envelope(
        vec![input_text(prompt.clone()), input_text(upload.to_owned())],
        Some(spilled_path),
        Some(passthrough),
    )]);

    assert_eq!(
        projected,
        vec![
            ResponseItem::Message {
                role: "user".to_owned(),
                content: vec![input_text(prompt)],
                id: Some(ResponseItemId::Text("user-item-1".to_owned())),
                status: None,
                encrypted_content: None,
                phase: None,
                internal_chat_message_metadata_passthrough: None,
            },
            ResponseItem::Message {
                role: "user".to_owned(),
                content: vec![input_text(
                    "[Verbatim user message saved at @/tmp/mekugi-session-s1/user_messages/msg-01234567]"
                        .to_owned(),
                )],
                id: None,
                status: None,
                encrypted_content: None,
                phase: None,
                internal_chat_message_metadata_passthrough: None,
            },
            ResponseItem::Message {
                role: "user".to_owned(),
                content: vec![input_text("Attached file a.txt: hello".to_owned())],
                id: None,
                status: None,
                encrypted_content: None,
                phase: None,
                internal_chat_message_metadata_passthrough: None,
            },
        ]
    );
}

#[test]
fn leaves_unspilled_user_message_and_passthrough_intact() {
    let passthrough = InternalChatMessageMetadataPassthrough {
        content_item_kinds: Some(vec![ContentItemKind("user.text".to_owned())]),
        ..Default::default()
    };

    let projected = project(vec![user_message_envelope(
        vec![input_text("short message".to_owned())],
        None,
        Some(passthrough.clone()),
    )]);

    assert_eq!(
        projected,
        vec![ResponseItem::Message {
            role: "user".to_owned(),
            content: vec![input_text("short message".to_owned())],
            id: Some(ResponseItemId::Text("user-item-1".to_owned())),
            status: None,
            encrypted_content: None,
            phase: None,
            internal_chat_message_metadata_passthrough: Some(passthrough),
        }]
    );
}

#[test]
fn projects_one_transcript_guide_without_losing_neighboring_fragment_kind() {
    let guide = |path| input_text(format!("## Mekugi transcript authoring (Main)\nUse {path}"));
    let envelope = |item| ResponseItemEnvelope {
        item,
        metadata: None,
    };
    let only_legacy_guide = message("developer", vec![guide("oldest.json")], None);
    let mixed = message(
        "developer",
        vec![
            guide("older.json"),
            input_text("Keep neighboring guidance".to_owned()),
        ],
        Some(InternalChatMessageMetadataPassthrough {
            content_item_kinds: Some(vec![
                ContentItemKind("legacy".to_owned()),
                ContentItemKind("neighbor".to_owned()),
            ]),
            ..Default::default()
        }),
    );
    let latest_guide = message("developer", vec![guide("current.json")], None);
    let neighbor = message(
        "developer",
        vec![input_text("Keep neighboring guidance".to_owned())],
        Some(InternalChatMessageMetadataPassthrough {
            content_item_kinds: Some(vec![ContentItemKind("neighbor".to_owned())]),
            ..Default::default()
        }),
    );
    assert_eq!(
        project(vec![
            envelope(only_legacy_guide),
            envelope(mixed),
            envelope(latest_guide.clone())
        ]),
        vec![neighbor, latest_guide]
    );
}

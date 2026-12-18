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

    let projected = project(
        vec![user_message_envelope(
            vec![input_text(original_text.clone())],
            Some(missing_path),
            Some(passthrough.clone()),
        )],
        /*owns_task_ledger*/ false,
    );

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

    let projected = project(
        vec![user_message_envelope(
            vec![input_text(prompt.clone()), input_text(upload.to_owned())],
            Some(spilled_path),
            Some(passthrough),
        )],
        /*owns_task_ledger*/ false,
    );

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

    let projected = project(
        vec![user_message_envelope(
            vec![input_text("short message".to_owned())],
            None,
            Some(passthrough.clone()),
        )],
        /*owns_task_ledger*/ false,
    );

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
fn only_main_keeps_its_latest_ledger_declaration() {
    let message = |role: &str, content| ResponseItemEnvelope {
        item: super::message(role, content, None),
        metadata: None,
    };
    let declaration = |path| input_text(format!("## Mekugi task ledger (Main)\nUse {path}"));
    let original = message(
        "developer",
        vec![
            declaration("source.json"),
            input_text("Other instructions".to_owned()),
        ],
    );
    let current = message("developer", vec![declaration("current.json")]);
    let user = message("user", vec![declaration("quoted.json")]);
    let inputs = vec![original, user.clone(), current.clone()];
    let main = project(inputs.clone(), /*owns_task_ledger*/ true);
    let child = project(inputs, /*owns_task_ledger*/ false);
    assert_eq!(child.len(), 2);
    assert_eq!(main[0], child[0]);
    assert_eq!(main[1], user.item);
    assert_eq!(child[1], user.item);
    assert_eq!(main[2], current.item);
}

use codex_extension_items::ExtensionItem;
use codex_extension_items::image_generation::GeneratedImageRef;
use codex_extension_items::image_generation::ImageGenerationItem;
use codex_protocol::ThreadId;
use codex_protocol::items::McpToolCallItem;
use codex_protocol::items::TurnItem;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::ImageGenerationEndEvent;
use codex_protocol::protocol::ItemCompletedEvent;
use codex_protocol::protocol::ThreadHistoryMode;
use pretty_assertions::assert_eq;
use serde_json::json;

use super::PERSISTED_MCP_ARGUMENTS_MAX_BYTES;
use super::persisted_event_msg;
use super::persisted_rollout_item;
use crate::RolloutItem;

fn image_item(image: GeneratedImageRef) -> ImageGenerationItem {
    ImageGenerationItem {
        id: "image-1".to_string(),
        status: "completed".to_string(),
        revised_prompt: Some("paint a blue whale".to_string()),
        image,
        transparent_background: Some(false),
        failure: None,
        saved_path: None,
        input_images: Vec::new(),
        imagegen_request_id: None,
        generation_id: None,
    }
}

#[test]
fn paginated_image_generation_preserves_file_reference() {
    let event = EventMsg::ItemCompleted(ItemCompletedEvent {
        content_token_count: None,
        thread_id: ThreadId::new(),
        turn_id: "turn-1".to_string(),
        item: TurnItem::Extension(ExtensionItem::ImageGeneration(image_item(
            GeneratedImageRef::File {
                file_id: "file-1".to_string(),
            },
        ))),
        started_at_ms: Some(1),
        completed_at_ms: 2,
    });

    let persisted = persisted_event_msg(&event, ThreadHistoryMode::Paginated)
        .expect("expected persisted image-generation item");
    let EventMsg::ItemCompleted(persisted) = persisted.as_ref() else {
        panic!("expected persisted image-generation item");
    };
    let TurnItem::Extension(ExtensionItem::ImageGeneration(image)) = &persisted.item else {
        panic!("expected image-generation extension item");
    };

    assert_eq!(
        image,
        &image_item(GeneratedImageRef::File {
            file_id: "file-1".to_string(),
        })
    );
}

#[test]
fn legacy_image_generation_preserves_file_reference() {
    let event = EventMsg::ImageGenerationEnd(ImageGenerationEndEvent {
        call_id: "image-1".to_string(),
        status: "completed".to_string(),
        revised_prompt: Some("paint a blue whale".to_string()),
        image: GeneratedImageRef::File {
            file_id: "file-1".to_string(),
        },
        transparent_background: Some(false),
        failure: None,
        saved_path: None,
        input_images: Vec::new(),
        generation_id: None,
    });

    let persisted = persisted_event_msg(&event, ThreadHistoryMode::Legacy)
        .expect("expected persisted legacy image-generation event");
    let EventMsg::ImageGenerationEnd(persisted) = persisted.as_ref() else {
        panic!("expected persisted legacy image-generation event");
    };

    assert_eq!(
        persisted.image,
        GeneratedImageRef::File {
            file_id: "file-1".to_string(),
        }
    );
}

#[test]
fn inline_image_generation_result_is_preserved() {
    let event = EventMsg::ItemCompleted(ItemCompletedEvent {
        content_token_count: None,
        thread_id: ThreadId::new(),
        turn_id: "turn-1".to_string(),
        item: TurnItem::Extension(ExtensionItem::ImageGeneration(image_item(
            GeneratedImageRef::Inline {
                result: "base64-image".to_string(),
            },
        ))),
        started_at_ms: Some(1),
        completed_at_ms: 2,
    });

    let persisted = persisted_event_msg(&event, ThreadHistoryMode::Paginated)
        .expect("expected persisted inline image-generation item");
    let EventMsg::ItemCompleted(persisted) = persisted.as_ref() else {
        panic!("expected persisted inline image-generation item");
    };
    let TurnItem::Extension(ExtensionItem::ImageGeneration(image)) = &persisted.item else {
        panic!("expected inline image-generation extension item");
    };

    assert_eq!(
        image,
        &image_item(GeneratedImageRef::Inline {
            result: "base64-image".to_string(),
        })
    );
}

fn persisted_mcp_call(call: McpToolCallItem) -> McpToolCallItem {
    let thread_id = ThreadId::new();
    let record = RolloutItem::EventMsg(EventMsg::ItemCompleted(ItemCompletedEvent {
        thread_id,
        turn_id: "turn-1".to_string(),
        item: TurnItem::McpToolCall(call),
        content_token_count: None,
        started_at_ms: Some(1),
        completed_at_ms: 2,
    }));
    assert!(persisted_rollout_item(&record, ThreadHistoryMode::Legacy).is_none());
    let RolloutItem::EventMsg(EventMsg::ItemCompleted(ItemCompletedEvent {
        thread_id: saved_thread,
        turn_id,
        item: TurnItem::McpToolCall(call),
        started_at_ms: Some(1),
        completed_at_ms: 2,
        ..
    })) = persisted_rollout_item(&record, ThreadHistoryMode::Paginated)
        .unwrap()
        .into_owned()
    else {
        panic!("expected MCP completion with original timing");
    };
    assert_eq!(saved_thread, thread_id);
    assert_eq!(turn_id, "turn-1");
    call
}

#[test]
fn paginated_mcp_arguments_use_encoded_bytes_and_preserve_widget_account_checks() {
    let mut call: McpToolCallItem = serde_json::from_value(json!({
        "id": "call", "server": "codex_apps", "tool": "show", "status": "completed",
        "mcpAppResourceUri": "ui://widget", "linkId": "requested", "connectorId": "app",
        "mcpAppUi": {"resourceUri": "ui://widget", "preferredModelDisplayMode": "inline"},
        "arguments": {"link_id": "requested", "q": ""},
        "result": {"content": [{"type": "text", "text": "ok"}]}
    }))
    .unwrap();
    let prefix = "\n🌊";
    call.arguments["q"] = json!(prefix);
    let padding =
        PERSISTED_MCP_ARGUMENTS_MAX_BYTES - serde_json::to_vec(&call.arguments).unwrap().len();
    let query = format!("{prefix}{}", "x".repeat(padding));
    call.arguments["q"] = json!(query);
    assert_eq!(
        serde_json::to_vec(&call.arguments).unwrap().len(),
        256 * 1024
    );
    assert_eq!(persisted_mcp_call(call.clone()), call);

    call.arguments["q"] = json!(format!("{query}x"));
    let mut expected = call.clone();
    expected.arguments = json!(null);
    assert_eq!(persisted_mcp_call(call.clone()), expected);

    let mut blank = call.clone();
    blank.arguments["link_id"] = json!(" ".repeat("requested".len()));
    assert_eq!(persisted_mcp_call(blank), expected);

    call.link_id = Some("other".to_string());
    let projected = persisted_mcp_call(call.clone());
    call.arguments = json!(null);
    call.mcp_app_resource_uri = None;
    call.mcp_app_ui = None;
    assert_eq!(projected, call);
}

#[test]
fn paginated_mcp_caps_arguments_and_results_independently() {
    let call = persisted_mcp_call(
        serde_json::from_value(json!({
            "id": "call", "server": "test", "tool": "update", "status": "completed",
            "arguments": {"rows": ["x".repeat(256 * 1024)]},
            "result": {"content": [{"type": "text", "text": "y".repeat(128 * 1024)}]}
        }))
        .unwrap(),
    );
    assert_eq!(call.arguments, json!(null));
    assert!(
        serde_json::to_vec(call.result.as_ref().unwrap())
            .unwrap()
            .len()
            <= 64 * 1024
    );
    assert_eq!(persisted_mcp_call(call.clone()), call);
}

#[test]
fn paginated_mcp_bounds_errors_without_a_result() {
    let call = persisted_mcp_call(
        serde_json::from_value(json!({
            "id": "call", "server": "test", "tool": "update", "status": "failed",
            "arguments": {}, "error": {"message": format!("head{}tail", "🌊".repeat(20_000))}
        }))
        .unwrap(),
    );
    let message = call.error.unwrap().message;
    assert!(message.len() <= 64 * 1024);
    assert!(message.starts_with("head"));
    assert!(message.contains("truncated for persistence"));
    assert!(message.ends_with("tail"));
}

#[test]
fn paginated_mcp_preserves_exact_error_limit_and_bounds_arguments_without_result() {
    let mut call: McpToolCallItem = serde_json::from_value(json!({
        "id": "call", "server": "test", "tool": "update", "status": "failed",
        "environmentId": "fixture",
        "arguments": {"rows": ["🌊".repeat(64 * 1024)]},
        "error": {"message": "🌊".repeat(16 * 1024)}
    }))
    .unwrap();
    let saved = persisted_mcp_call(call.clone());
    call.arguments = json!(null);
    assert_eq!(saved, call);
}

#[test]
fn turn_delivery_updated_is_not_persisted() {
    for status in [
        codex_protocol::protocol::TurnDeliveryStatus::Delivered,
        codex_protocol::protocol::TurnDeliveryStatus::Read,
    ] {
        let event =
            EventMsg::TurnDeliveryUpdated(codex_protocol::protocol::TurnDeliveryUpdatedEvent {
                status,
            });
        assert!(persisted_event_msg(&event, ThreadHistoryMode::Legacy).is_none());
        assert!(persisted_event_msg(&event, ThreadHistoryMode::Paginated).is_none());
    }
}

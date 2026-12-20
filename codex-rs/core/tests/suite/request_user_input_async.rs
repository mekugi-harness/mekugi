use anyhow::Result;
use codex_core::RestrictRootCapabilities;
use codex_core::StartThreadOptions;
use codex_core::TurnInputRequest;
use codex_features::Feature;
use codex_protocol::items::AgentMessageContent;
use codex_protocol::items::AgentMessageDelivery;
use codex_protocol::items::AgentMessageItem;
use codex_protocol::items::AsyncUserInputQuestion;
use codex_protocol::items::TurnItem;
use codex_protocol::models::MessagePhase;
use codex_protocol::openai_models::ReasoningEffort;
use codex_protocol::openai_models::ReasoningEffortPreset;
use codex_protocol::openai_models::ToolMessage;
use codex_protocol::openai_models::ToolMessages;
use codex_protocol::openai_models::ToolMode;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::SubAgentSource;
use codex_protocol::user_input::UserInput;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_function_call_with_namespace;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::mount_sse_once;
use core_test_support::responses::mount_sse_sequence;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event;
use core_test_support::wait_for_event_match;
use pretty_assertions::assert_eq;
use serde_json::json;
use test_case::test_case;

enum ThreadKind {
    Root,
    NativeChild,
    HostRestricted,
}

#[test_case(ThreadKind::Root, None, true, true; "root_without_capability_enabled")]
#[test_case(ThreadKind::Root, None, false, false; "root_without_capability_disabled")]
#[test_case(ThreadKind::Root, Some("send_user_message_async"), true, true; "legacy_capability_enabled")]
#[test_case(ThreadKind::Root, Some("send_user_message_async"), false, false; "legacy_capability_disabled")]
#[test_case(ThreadKind::Root, Some("request_user_input_async"), true, true; "current_capability_enabled")]
#[test_case(ThreadKind::Root, Some("request_user_input_async"), false, false; "current_capability_disabled")]
#[test_case(ThreadKind::NativeChild, Some("request_user_input_async"), true, false; "subagent")]
#[test_case(ThreadKind::HostRestricted, Some("request_user_input_async"), true, false; "host_restricted")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn async_question_registration_respects_user_input_setting(
    thread_kind: ThreadKind,
    catalog_tool: Option<&'static str>,
    enabled: bool,
    expect_question_tool: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_once(
        &server,
        sse(vec![ev_response_created("resp-1"), ev_completed("resp-1")]),
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.2", move |model| {
            model.tool_mode = Some(ToolMode::CodeModeOnly);
            model.experimental_supported_tools =
                catalog_tool.into_iter().map(str::to_string).collect();
        })
        .with_config(move |config| {
            config.experimental_request_user_input_enabled = enabled;
        })
        .build_with_auto_env(&server)
        .await?;
    let session_source = match thread_kind {
        ThreadKind::Root => SessionSource::Exec,
        ThreadKind::NativeChild => SessionSource::SubAgent(SubAgentSource::Other("test".into())),
        ThreadKind::HostRestricted => SessionSource::Custom("host".into()),
    };
    let mut options = StartThreadOptions {
        session_source: Some(session_source),
        ..StartThreadOptions::new(test.config.clone())
    };
    if matches!(thread_kind, ThreadKind::HostRestricted) {
        options
            .thread_extension_init
            .insert(RestrictRootCapabilities);
    }
    let thread = test.thread_manager.start_thread(options).await?.thread;
    thread
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "Report progress.".to_string(),
            text_elements: Vec::new(),
        }]))
        .await?;
    wait_for_event(&thread, |event| matches!(event, EventMsg::TurnComplete(_))).await;

    let body = responses.single_request().body_json();
    let tools = body["tools"].as_array().expect("request tools");
    assert_eq!(
        tools
            .iter()
            .filter(|tool| tool["name"] == "request_user_input_async")
            .count(),
        usize::from(expect_question_tool),
    );
    Ok(())
}

#[test_case(SessionSource::Exec, false, false; "root_without_tool")]
#[test_case(SessionSource::Exec, true, true; "root_with_tool")]
#[test_case(SessionSource::SubAgent(SubAgentSource::Other("test".to_string())), true, false; "subagent")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persistent_async_message_guidance_follows_tool_availability(
    session_source: SessionSource,
    model_supports_tool: bool,
    expect_tool_guidance: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_once(
        &server,
        sse(vec![ev_response_created("resp-1"), ev_completed("resp-1")]),
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.2", move |model| {
            model.tool_mode = Some(ToolMode::CodeModeOnly);
            model
                .experimental_supported_tools
                .retain(|tool| tool != "send_user_message_async");
            if model_supports_tool {
                model
                    .experimental_supported_tools
                    .push("send_user_message_async".to_string());
            }
            model
                .supported_reasoning_levels
                .push(ReasoningEffortPreset {
                    effort: ReasoningEffort::Persistent,
                    description: ReasoningEffort::Persistent.to_string(),
                });
            let messages = model
                .model_messages
                .as_mut()
                .expect("model instruction metadata");
            messages.persistent_instructions = None;
            messages.tools = Some(ToolMessages {
                send_user_message_async: Some(ToolMessage {
                    description: Some("Catalog async message description.".to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            });
        })
        .with_config(|config| {
            config.model_reasoning_effort = Some(ReasoningEffort::Persistent);
        })
        .build_with_auto_env(&server)
        .await?;
    let is_non_root = session_source.is_non_root_agent();
    let thread = test
        .thread_manager
        .start_thread(StartThreadOptions {
            session_source: Some(session_source),
            ..StartThreadOptions::new(test.config.clone())
        })
        .await?
        .thread;
    thread
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "Report progress.".to_string(),
            text_elements: Vec::new(),
        }]))
        .await?;
    wait_for_event(&thread, |event| matches!(event, EventMsg::TurnComplete(_))).await;

    let request = responses.single_request();
    let persistent_instructions = request
        .message_input_texts("developer")
        .into_iter()
        .find(|text| text.starts_with("<persistent_mode>"))
        .expect("persistent guidance should remain available to every agent");
    assert_eq!(
        persistent_instructions.contains("via functions.send_user_message_async"),
        expect_tool_guidance,
    );
    assert_eq!(
        request.body_json()["tools"]
            .as_array()
            .expect("request tools")
            .iter()
            .any(|tool| tool["name"] == "request_user_input_async"),
        !is_non_root,
    );

    Ok(())
}

#[test_case("gpt-6.2-sol", ThreadKind::Root, None, false; "bundled_gpt_default")]
#[test_case("gpt-6.2-sol", ThreadKind::Root, Some(Feature::SendMessageToUserAsync), false; "bundled_gpt_ignores_feature_flag")]
#[test_case("non-gpt-model", ThreadKind::Root, None, true; "non_gpt_root")]
#[test_case("non-gpt-model", ThreadKind::NativeChild, None, false; "non_gpt_subagent")]
#[test_case("non-gpt-model", ThreadKind::HostRestricted, None, false; "non_gpt_host_restricted")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_message_to_user_async_respects_model_capability_and_root_gate(
    model: &'static str,
    thread_kind: ThreadKind,
    feature: Option<Feature>,
    expect_tool: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_once(
        &server,
        sse(vec![ev_response_created("resp-1"), ev_completed("resp-1")]),
    )
    .await;
    let model_catalog = codex_models_manager::bundled_models_response()?;
    let test = test_codex()
        .with_model(model)
        .with_config(move |config| {
            config.model_catalog = Some(model_catalog);
            if let Some(feature) = feature {
                config
                    .features
                    .enable(feature)
                    .expect("accept the stock feature flag");
            }
        })
        .build_with_auto_env(&server)
        .await?;
    assert!(
        !test
            .config
            .features
            .enabled(Feature::SendMessageToUserAsync)
    );
    let session_source = match thread_kind {
        ThreadKind::Root => SessionSource::Exec,
        ThreadKind::NativeChild => SessionSource::SubAgent(SubAgentSource::Other("test".into())),
        ThreadKind::HostRestricted => SessionSource::Custom("host".into()),
    };
    let mut options = StartThreadOptions {
        session_source: Some(session_source),
        ..StartThreadOptions::new(test.config.clone())
    };
    if matches!(thread_kind, ThreadKind::HostRestricted) {
        options
            .thread_extension_init
            .insert(RestrictRootCapabilities);
    }
    let thread = test.thread_manager.start_thread(options).await?.thread;
    thread
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "Report progress.".to_string(),
            text_elements: Vec::new(),
        }]))
        .await?;
    wait_for_event(&thread, |event| matches!(event, EventMsg::TurnComplete(_))).await;

    let request = responses.single_request();
    let body = request.body_json();
    let mut matching = body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|tool| tool["name"] == "send_message_to_user_async")
        .cloned()
        .collect::<Vec<_>>();
    matching.extend(
        request
            .inputs_of_type("additional_tools")
            .iter()
            .filter_map(|item| {
                core_test_support::responses::namespace_child_tool(
                    item,
                    "functions",
                    "send_message_to_user_async",
                )
            })
            .cloned(),
    );
    assert_eq!(matching.len(), usize::from(expect_tool));
    if !expect_tool {
        let additional_tools = serde_json::Value::Array(request.inputs_of_type("additional_tools"));
        assert!(
            !body["tools"]
                .to_string()
                .contains("send_message_to_user_async")
                && !additional_tools
                    .to_string()
                    .contains("send_message_to_user_async"),
            "unexpected send_message_to_user_async tool in request: {body}"
        );
    }
    if let Some(tool) = matching.first() {
        let description = tool["description"]
            .as_str()
            .expect("send_message_to_user_async description");
        assert!(
            !description.to_ascii_lowercase().contains("commentary"),
            "non-GPT tool description must omit commentary: {description}"
        );
    }
    if model == "non-gpt-model" {
        assert!(
            !request
                .instructions_text()
                .to_ascii_lowercase()
                .contains("commentary"),
            "non-GPT base instructions must omit commentary"
        );
        for dev_text in request.message_input_texts("developer") {
            assert!(
                !dev_text.to_ascii_lowercase().contains("commentary"),
                "non-GPT developer instructions must omit commentary: {dev_text}"
            );
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_message_to_user_async_emits_async_message_and_returns_accepted() -> Result<()> {
    skip_if_no_network!(Ok(()));

    const CALL_ID: &str = "send-msg-async-call";
    const MESSAGE: &str = "Blocked on missing staging credentials.";
    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_function_call_with_namespace(
                    CALL_ID,
                    "functions",
                    "send_message_to_user_async",
                    &json!({ "message": MESSAGE }).to_string(),
                ),
                ev_completed("resp-1"),
            ]),
            sse(vec![
                ev_response_created("resp-2"),
                ev_assistant_message("final-message", "Done."),
                ev_completed("resp-2"),
            ]),
        ],
    )
    .await;
    let test = test_codex()
        .with_model("non-gpt-model")
        .build_with_auto_env(&server)
        .await?;

    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "Keep me updated.".to_string(),
            text_elements: Vec::new(),
        }]))
        .await?;

    let started = wait_for_event_match(test.codex.as_ref(), |event| {
        if let EventMsg::ItemStarted(item_started) = event
            && let TurnItem::AgentMessage(message) = &item_started.item
            && message.id == CALL_ID
        {
            Some(message.clone())
        } else {
            None
        }
    })
    .await;
    let completed = wait_for_event_match(test.codex.as_ref(), |event| {
        if let EventMsg::ItemCompleted(item_completed) = event
            && let TurnItem::AgentMessage(message) = &item_completed.item
            && message.id == CALL_ID
        {
            Some(message.clone())
        } else {
            None
        }
    })
    .await;
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;

    let expected = serde_json::to_value(AgentMessageItem {
        moderation: None,
        id: CALL_ID.to_string(),
        content: vec![AgentMessageContent::Text {
            text: MESSAGE.to_string(),
        }],
        phase: Some(MessagePhase::FinalAnswer),
        memory_citation: None,
        delivery: Some(AgentMessageDelivery::Async),
        questions: None,
    })?;
    assert_eq!(serde_json::to_value(started)?, expected);
    assert_eq!(serde_json::to_value(completed)?, expected);

    let requests = responses.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].function_call_output_text(CALL_ID),
        Some(r#"{"accepted":true}"#.to_string())
    );
    Ok(())
}

const CATALOG_ASYNC_PARAMETERS: &str = r#"{
    "type": "object",
    "properties": {
        "questions": {
            "type": "array",
            "description": "Catalog questions for the user.",
            "items": {
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "options": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["title"]
            }
        }
    },
    "required": ["questions"],
    "additionalProperties": false
}"#;

#[test_case(None, "send_user_message_async", None; "fallback_description")]
#[test_case(None, "request_user_input_async", None; "current_catalog_name")]
#[test_case(Some(ToolMessages::default()), "send_user_message_async", None; "missing_tool")]
#[test_case(Some(ToolMessages { send_user_message_async: Some(ToolMessage::default()), ..Default::default() }), "send_user_message_async", None; "missing_description")]
#[test_case(Some(ToolMessages { send_user_message_async: Some(ToolMessage { description: Some("Catalog async message description.".to_string()), ..Default::default() }), ..Default::default() }), "send_user_message_async", None; "catalog_description")]
#[test_case(Some(ToolMessages { send_user_message_async: Some(ToolMessage { description: Some(String::new()), ..Default::default() }), ..Default::default() }), "send_user_message_async", None; "empty_description")]
#[test_case(Some(ToolMessages { send_user_message_async: Some(ToolMessage { parameters: Some(CATALOG_ASYNC_PARAMETERS.to_string()), ..Default::default() }), ..Default::default() }), "send_user_message_async", Some(CATALOG_ASYNC_PARAMETERS); "catalog_parameters")]
#[test_case(Some(ToolMessages { send_user_message_async: Some(ToolMessage { description: Some("Catalog async message description.".to_string()), parameters: Some(CATALOG_ASYNC_PARAMETERS.to_string()) }), ..Default::default() }), "request_user_input_async", Some(CATALOG_ASYNC_PARAMETERS); "catalog_description_and_parameters")]
#[test_case(Some(ToolMessages { send_user_message_async: Some(ToolMessage { parameters: Some(String::new()), ..Default::default() }), ..Default::default() }), "send_user_message_async", None; "empty_parameters_fallback")]
#[test_case(Some(ToolMessages { send_user_message_async: Some(ToolMessage { description: Some("Catalog async message description.".to_string()), parameters: Some(r#"{"type":"object","properties":{"questions":{"type":"unsupported"}}}"#.to_string()) }), ..Default::default() }), "send_user_message_async", None; "invalid_parameters_preserve_description")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn request_user_input_async_emits_item_and_does_not_end_the_turn(
    tool_messages: Option<ToolMessages>,
    catalog_tool_name: &'static str,
    expected_parameters: Option<&'static str>,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    const CALL_ID: &str = "async-message-call";
    const TITLE: &str = "Which environment should I use?";
    const MESSAGE: &str =
        "Which environment should I use?\n- Staging\n- Production\n\nWhat deadline should I use?";
    let questions = vec![
        AsyncUserInputQuestion {
            options: Some(
                (vec!["Staging".to_string(), "Production".to_string()])
                    .into_iter()
                    .map(|label: String| {
                        codex_protocol::request_user_input::RequestUserInputQuestionOption {
                            label,
                            preview: None,
                            recommended: false,
                            ..Default::default()
                        }
                    })
                    .collect(),
            ),
            question: TITLE.to_string(),
            id: "q1".to_string(),
            header: None,
        },
        AsyncUserInputQuestion {
            options: None,
            question: "What deadline should I use?".to_string(),
            id: "q2".to_string(),
            header: None,
        },
    ];

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_function_call_with_namespace(
                    CALL_ID,
                    "functions",
                    "request_user_input_async",
                    &json!({ "questions": [
                        {"question": TITLE, "options": [{"label": "Staging"}, {"label": "Production"}]},
                        {"question": "What deadline should I use?"}
                    ] })
                    .to_string(),
                ),
                ev_completed("resp-1"),
            ]),
            sse(vec![
                ev_response_created("resp-2"),
                ev_assistant_message("final-message", "Finished."),
                ev_completed("resp-2"),
            ]),
        ],
    )
    .await;
    let expected_description = tool_messages
        .as_ref()
        .and_then(|tools| tools.send_user_message_async.as_ref())
        .and_then(|tool| tool.description.as_deref())
        .map(|description| {
            let trimmed = description.trim();
            if trimmed.is_empty() {
                codex_prompts::REQUEST_USER_INPUT_ASYNC_SEQUENCING_GUIDANCE.to_string()
            } else {
                format!(
                    "{trimmed} {}",
                    codex_prompts::REQUEST_USER_INPUT_ASYNC_SEQUENCING_GUIDANCE
                )
            }
        })
        .unwrap_or_else(|| {
            format!(
                "Ask the user questions without waiting or ending the turn. Returns runtime IDs. Replies arrive as user messages <question_answers>[answers]</question_answers> containing only newly answered objects: {{id,choice,note?}} (1-based choice), {{id,other}}, or {{id,skipped:true}}. Mark at most one option recommended: true; preserve option order. Omit options for free text only. A preselected option is not submitted automatically. {}",
                codex_prompts::REQUEST_USER_INPUT_ASYNC_SEQUENCING_GUIDANCE,
            )
        });
    let test = test_codex()
        .with_model_info_override("gpt-5.2", move |model| {
            model.tool_mode = Some(ToolMode::CodeModeOnly);
            model.experimental_supported_tools.retain(|tool| {
                tool != "send_user_message_async" && tool != "request_user_input_async"
            });
            model
                .experimental_supported_tools
                .push(catalog_tool_name.to_string());
            model
                .model_messages
                .as_mut()
                .expect("model instruction metadata")
                .tools = tool_messages;
        })
        .build_with_auto_env(&server)
        .await?;

    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "Keep me updated.".to_string(),
            text_elements: Vec::new(),
        }]))
        .await?;

    let started = wait_for_event_match(test.codex.as_ref(), |event| {
        let EventMsg::ItemStarted(event) = event else {
            return None;
        };
        let TurnItem::AgentMessage(message) = &event.item else {
            return None;
        };
        if message.delivery != Some(AgentMessageDelivery::Async) {
            return None;
        }
        Some(message.clone())
    })
    .await;
    assert_eq!(
        serde_json::to_value(&started)?,
        serde_json::to_value(AgentMessageItem {
            moderation: None,
            id: CALL_ID.to_string(),
            content: vec![AgentMessageContent::Text {
                text: MESSAGE.to_string(),
            }],
            phase: Some(MessagePhase::FinalAnswer),
            memory_citation: None,
            delivery: Some(AgentMessageDelivery::Async),
            questions: Some(questions),
        })?
    );

    let completed = wait_for_event_match(test.codex.as_ref(), |event| {
        let EventMsg::ItemCompleted(event) = event else {
            return None;
        };
        let TurnItem::AgentMessage(message) = &event.item else {
            return None;
        };
        if message.delivery != Some(AgentMessageDelivery::Async) {
            return None;
        }
        Some(message.clone())
    })
    .await;
    assert_eq!(
        serde_json::to_value(completed)?,
        serde_json::to_value(started)?
    );

    wait_for_event(test.codex.as_ref(), |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;

    let requests = responses.requests();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        let body = request.body_json();
        let tools = body["tools"].as_array().expect("request tools");
        let tool = tools
            .iter()
            .find(|tool| tool["type"] == "function" && tool["name"] == "request_user_input_async")
            .expect("the async message tool should be directly visible to the model");
        assert_eq!(tool["description"], expected_description);
        assert_eq!(tool["strict"], false);
        if let Some(legacy_parameters) = expected_parameters {
            assert_ne!(
                tool["parameters"],
                serde_json::from_str::<serde_json::Value>(legacy_parameters)?
            );
        }
        {
            assert_eq!(tool["parameters"]["required"], json!(["questions"]));
            assert_eq!(tool["parameters"]["additionalProperties"], false);
            let schema = &tool["parameters"]["properties"]["questions"];
            assert_eq!(schema["minItems"], 1);
            assert_eq!(schema["items"]["required"], json!(["question"]));
            assert_eq!(schema["items"]["additionalProperties"], false);
            assert_eq!(schema["items"]["properties"]["options"]["minItems"], 1);
            assert_eq!(
                schema["items"]["properties"]["options"]["items"]["type"],
                "object"
            );
            let preview_description = schema["items"]["properties"]["options"]["items"]
                ["properties"]["preview"]["description"]
                .as_str()
                .expect("preview description");
            assert!(preview_description.contains("picker"));
            assert!(preview_description.contains("appearance or interaction choices"));
            assert!(preview_description.contains("same concrete example under each option"));
        }
        assert!(
            tools
                .iter()
                .all(|tool| tool["name"] != "send_user_message_async")
        );
    }
    assert_eq!(
        requests[1].function_call_output_text(CALL_ID),
        Some(r#"{"ids":["q1","q2"]}"#.to_string())
    );
    let has_synthetic_assistant_message = requests[1].input().into_iter().any(|item| {
        item["type"] == "message" && item["role"] == "assistant" && item.to_string().contains(TITLE)
    });
    assert!(
        !has_synthetic_assistant_message,
        "the user-visible item should not inject a synthetic assistant message into model context"
    );

    Ok(())
}

#[test_case(json!({"questions": []}), "questions must not be empty"; "no_questions")]
#[test_case(json!({"questions": [{"question": " "}]}), "questions must contain non-empty question text"; "blank_question")]
#[test_case(json!({"questions": [{"question": "Which?", "options": []}]}), "options must contain at least one non-empty label"; "empty_options")]
#[test_case(json!({"questions": [{"question": "Which?", "options": [{"label": "A", "preview": "x", "preview_figure": {"type": "bar", "title": "T", "items": [{"label": "a", "value": 1}]}}]}]}), "option preview and preview_figure are mutually exclusive"; "both_preview_and_preview_figure")]
#[test_case(json!({"questions": [{"question": "Which?", "options": [{"label": "A", "preview_figure": {"type": "report", "title": "R", "sections": [{"type": "bar", "title": "B", "items": [{"label": "a", "value": 1}]}]}}]}]}), "preview_figure does not support report; use a leaf figure type. Use text(figure.help())."; "report_preview_figure")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_async_questions_do_not_emit_an_item(
    arguments: serde_json::Value,
    expected_error: &str,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_function_call_with_namespace(
                    "invalid",
                    "functions",
                    "request_user_input_async",
                    &arguments.to_string(),
                ),
                ev_completed("resp-1"),
            ]),
            sse(vec![ev_response_created("resp-2"), ev_completed("resp-2")]),
        ],
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.2", |model| {
            model.tool_mode = Some(ToolMode::CodeModeOnly);
            model
                .experimental_supported_tools
                .push("request_user_input_async".to_string());
        })
        .build_with_auto_env(&server)
        .await?;
    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "Get clarification.".to_string(),
            text_elements: Vec::new(),
        }]))
        .await?;
    wait_for_event(test.codex.as_ref(), |event| {
        let item = match event {
            EventMsg::ItemStarted(event) => Some(&event.item),
            EventMsg::ItemCompleted(event) => Some(&event.item),
            _ => None,
        };
        assert!(!matches!(item, Some(TurnItem::AgentMessage(message)) if message.delivery == Some(AgentMessageDelivery::Async)));
        matches!(event, EventMsg::TurnComplete(_))
    }).await;
    assert_eq!(
        responses.requests()[1].function_call_output_text("invalid"),
        Some(expected_error.to_string())
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn async_question_preview_figure_emits_frozen_figure_preview() -> Result<()> {
    skip_if_no_network!(Ok(()));

    const CALL_ID: &str = "async-figure-preview";
    let figure = json!({
        "type": "bar",
        "title": "Latency (ms)",
        "items": [
            {"label": "Direct", "value": 42},
            {"label": "Queued", "value": 120}
        ]
    });
    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_function_call_with_namespace(
                    CALL_ID,
                    "functions",
                    "request_user_input_async",
                    &json!({
                        "questions": [{
                            "question": "Which delivery path?",
                            "options": [
                                {"label": "Direct", "preview_figure": figure, "recommended": true},
                                {"label": "Text", "preview": "Plain text preview"}
                            ]
                        }]
                    })
                    .to_string(),
                ),
                ev_completed("resp-1"),
            ]),
            sse(vec![
                ev_response_created("resp-2"),
                ev_assistant_message("final-message", "Done."),
                ev_completed("resp-2"),
            ]),
        ],
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.2", |model| {
            model.tool_mode = Some(ToolMode::CodeModeOnly);
            model
                .experimental_supported_tools
                .push("request_user_input_async".to_string());
        })
        .build_with_auto_env(&server)
        .await?;
    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "Compare delivery paths.".to_string(),
            text_elements: Vec::new(),
        }]))
        .await?;
    let started = wait_for_event_match(test.codex.as_ref(), |event| {
        let EventMsg::ItemStarted(event) = event else {
            return None;
        };
        let TurnItem::AgentMessage(message) = &event.item else {
            return None;
        };
        (message.delivery == Some(AgentMessageDelivery::Async)).then(|| message.clone())
    })
    .await;
    wait_for_event(test.codex.as_ref(), |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;

    let questions = started.questions.expect("questions");
    let options = questions[0].options.as_ref().expect("options");
    let Some(codex_protocol::request_user_input::QuestionOptionPreview::Figure { figure: frozen }) =
        options[0].preview.as_ref()
    else {
        panic!(
            "expected frozen figure preview, got {:?}",
            options[0].preview
        );
    };
    let parsed: serde_json::Value = serde_json::from_str(frozen)?;
    assert_eq!(parsed["type"], "bar");
    assert_eq!(parsed["version"], 1);
    assert_eq!(parsed["title"], "Latency (ms)");
    assert_eq!(parsed["items"][0]["label"], "Direct");
    assert_eq!(parsed["items"][0]["value"], 42.0);
    assert_eq!(
        options[1].preview,
        Some(
            codex_protocol::request_user_input::QuestionOptionPreview::Text {
                text: "Plain text preview".to_string(),
            }
        )
    );
    assert_eq!(
        responses.requests()[1].function_call_output_text(CALL_ID),
        Some(r#"{"ids":["q1"]}"#.to_string())
    );
    Ok(())
}

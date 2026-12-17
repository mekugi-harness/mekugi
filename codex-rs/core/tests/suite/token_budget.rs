use super::code_mode::custom_tool_output_last_non_empty_text;
use anyhow::Result;
use codex_config::types::McpServerConfig;
use codex_config::types::McpServerTransportConfig;
use codex_core::StartThreadOptions;
use codex_core::TurnInputRequest;
use codex_core::config::Config;
use codex_core::config::TokenBudgetConfig;
use codex_extension_api::ExtensionRegistryBuilder;
use codex_features::Feature;
use codex_mcp::McpServerKey;
use codex_model_provider_info::built_in_model_providers;
use codex_protocol::config_types::AutoCompactTokenLimitScope;
use codex_protocol::items::TurnItem;
use codex_protocol::mcp::McpServerConnectionStatus;
use codex_protocol::openai_models::ModelTokenBudgetConfig;
use codex_protocol::protocol::CONTEXT_WINDOW_CLOSE_TAG;
use codex_protocol::protocol::CONTEXT_WINDOW_GUIDANCE_OPEN_TAG;
use codex_protocol::protocol::CONTEXT_WINDOW_OPEN_TAG;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::HookEventName;
use codex_protocol::protocol::HookRunStatus;
use codex_protocol::protocol::ItemCompletedEvent;
use codex_protocol::protocol::ItemStartedEvent;
use codex_protocol::protocol::Op;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::SubAgentSource;
use codex_protocol::protocol::ThreadSettingsOverrides;
use codex_protocol::user_input::UserInput;
use codex_skills_extension::SkillsExtensionConfig;
use codex_skills_extension::install;
use core_test_support::PathBufExt;
use core_test_support::assert_regex_match;
use core_test_support::context_snapshot;
use core_test_support::context_snapshot::ContextSnapshotOptions;
use core_test_support::hooks::trust_discovered_hooks;
use core_test_support::responses::ResponsesRequest;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_completed_with_tokens;
use core_test_support::responses::ev_custom_tool_call;
use core_test_support::responses::ev_exec_command_call;
use core_test_support::responses::ev_function_call;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::mount_sse_once;
use core_test_support::responses::mount_sse_sequence;
use core_test_support::responses::namespace_child_tool;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use core_test_support::skip_if_no_network;
use core_test_support::stdio_server_bin;
use core_test_support::test_codex::local;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event;
use core_test_support::wait_for_event_match;
use core_test_support::wait_for_mcp_server;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use test_case::test_case;

const GET_CONTEXT_REMAINING: &str = "text(JSON.stringify(await tools.get_context_remaining({})));";

const CONFIGURED_CONTEXT_WINDOW: i64 = 128_000;
const AUTO_COMPACT_FALLBACK_PROMPT: &str = "Save the important state before rollover.";

fn model_token_budget_config() -> ModelTokenBudgetConfig {
    ModelTokenBudgetConfig {
        enabled: false,
        use_history_notes_extension: false,
        reminder_threshold_tokens: 6_144,
        reminder_message_template: "Model reminder: {n_remaining} tokens remain.".to_string(),
        guidance_message: "Use the model-owned context-window guidance.".to_string(),
        auto_compact_fallback_prompt: AUTO_COMPACT_FALLBACK_PROMPT.to_string(),
        auto_compact_fallback_buffer_tokens: 16_384,
    }
}

fn token_budget_contexts(request: &ResponsesRequest) -> Vec<String> {
    let context_window_prefix = format!("{CONTEXT_WINDOW_OPEN_TAG}\n");
    request
        .message_input_text_groups("developer")
        .into_iter()
        .map(|parts| parts.concat())
        .filter(|text| text.starts_with(&context_window_prefix))
        .collect()
}

fn token_budget_window_ids(text: &str, agent_name: &str) -> (String, Option<String>, String) {
    let captures = assert_regex_match(
        &format!(
            r"^{CONTEXT_WINDOW_OPEN_TAG}\nAgent name: {agent_name}\nFirst context window id: ([0-9a-f-]{{36}})\nCurrent context window id: ([0-9a-f-]{{36}})(?:\nPrevious context window id: ([0-9a-f-]{{36}}))?\n{CONTEXT_WINDOW_CLOSE_TAG}$"
        ),
        text,
    );
    let first_window_id = captures
        .get(1)
        .expect("first window id capture")
        .as_str()
        .to_string();
    let window_id = captures
        .get(2)
        .expect("window id capture")
        .as_str()
        .to_string();
    let previous_window_id = captures.get(3).map(|capture| capture.as_str().to_string());
    (first_window_id, previous_window_id, window_id)
}

fn tool_names(request: &ResponsesRequest) -> Vec<String> {
    request
        .body_json()
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str).map(str::to_string))
        .collect()
}

fn ev_completed_with_usage(id: &str, input_tokens: i64, output_tokens: i64) -> Value {
    json!({
        "type": "response.completed",
        "response": {
            "id": id,
            "usage": {
                "input_tokens": input_tokens,
                "input_tokens_details": null,
                "output_tokens": output_tokens,
                "output_tokens_details": null,
                "total_tokens": input_tokens + output_tokens
            }
        }
    })
}

fn python_hook_command(script_path: &Path) -> String {
    format!("python3 \"{}\"", script_path.display())
}

fn write_token_budget_compact_hooks(home: &Path) {
    let script_path = home.join("token_budget_compact_hook.py");
    std::fs::write(
        &script_path,
        "import json\nimport sys\njson.load(sys.stdin)\n",
    )
    .expect("write compact hook script");
    let hooks = json!({
        "hooks": {
            "PreCompact": [{
                "matcher": "manual",
                "hooks": [{
                    "type": "command",
                    "command": python_hook_command(&script_path),
                }]
            }],
            "PostCompact": [{
                "matcher": "manual",
                "hooks": [{
                    "type": "command",
                    "command": python_hook_command(&script_path),
                }]
            }]
        }
    });
    std::fs::write(home.join("hooks.json"), hooks.to_string()).expect("write hooks.json");
}

async fn assert_context_compaction_item_lifecycle(codex: &std::sync::Arc<codex_core::CodexThread>) {
    let mut saw_compaction_started = false;
    let mut saw_compaction_completed = false;

    loop {
        let event = codex.next_event().await.expect("next event");
        match event.msg {
            EventMsg::ItemStarted(ItemStartedEvent {
                item: TurnItem::ContextCompaction(_),
                ..
            }) => saw_compaction_started = true,
            EventMsg::ItemCompleted(ItemCompletedEvent {
                item: TurnItem::ContextCompaction(_),
                ..
            }) => saw_compaction_completed = true,
            EventMsg::TurnComplete(_) => break,
            _ => {}
        }
    }

    assert!(saw_compaction_started, "compaction item should start");
    assert!(saw_compaction_completed, "compaction item should complete");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_budget_context_is_only_emitted_with_full_context() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![ev_response_created("resp-1"), ev_completed("resp-1")]),
            sse(vec![ev_response_created("resp-2"), ev_completed("resp-2")]),
        ],
    )
    .await;
    let test = test_codex()
        .with_config(|config| {
            config.model_context_window = Some(CONFIGURED_CONTEXT_WINDOW);
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server)
        .await?;

    test.submit_turn("first turn").await?;

    let second_cwd = test.workspace_path("second-cwd");
    std::fs::create_dir_all(&second_cwd)?;
    test.submit_turn_with_environments("second turn", Some(vec![local(second_cwd.abs())]))
        .await?;

    let requests = responses.requests();
    assert_eq!(requests.len(), 2);

    let initial_token_budget = token_budget_contexts(&requests[0]);
    assert_eq!(initial_token_budget.len(), 1);
    let (first_window_id, previous_window_id, window_id) =
        token_budget_window_ids(&initial_token_budget[0], "/root");
    assert_eq!(previous_window_id, None);
    assert_eq!(first_window_id, window_id);
    assert_eq!(
        token_budget_contexts(&requests[1]),
        initial_token_budget,
        "steady-state context update should not advance the context window"
    );

    Ok(())
}

#[test_case(false; "root")]
#[test_case(true; "cached_subagent")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_budget_context_does_not_request_automatic_thread_hint(
    cached_subagent: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let rmcp_test_server_bin = stdio_server_bin()?;
    let test = test_codex()
        .with_model_info_override("gpt-5.5", |model| model.use_responses_lite = true)
        .with_config(move |config| {
            config
                .features
                .set_enabled(Feature::McpConnectionSharing, !cached_subagent)
                .expect("use a cacheable legacy catalog for the subagent");
            config.model_context_window = Some(CONFIGURED_CONTEXT_WINDOW);
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
            let mut servers = config.mcp_servers.get().clone();
            servers.insert(
                "notes".to_string(),
                McpServerConfig {
                    auth: Default::default(),
                    transport: McpServerTransportConfig::Stdio {
                        command: rmcp_test_server_bin,
                        args: Vec::new(),
                        env: None,
                        env_vars: Vec::new(),
                        cwd: None,
                    },
                    environment_id: "local".to_string(),
                    enabled: true,
                    required: false,
                    startup_readiness: Default::default(),
                    supports_parallel_tool_calls: false,
                    tool_input_schema_max_bytes: None,
                    omit_tools_from: None,
                    disabled_reason: None,
                    startup_timeout_sec: Some(Duration::from_secs(10)),
                    tool_timeout_sec: None,
                    default_tools_approval_mode: None,
                    enabled_tools: Some(vec!["thread_hint".to_string()]),
                    disabled_tools: None,
                    scopes: None,
                    oauth: None,
                    oauth_resource: None,
                    tools: HashMap::new(),
                },
            );
            config
                .mcp_servers
                .set(servers)
                .expect("test mcp servers should accept any configuration");
        })
        .build(&server)
        .await?;
    wait_for_mcp_server(&test.codex, "notes").await?;
    let (thread, _thread_id) = if cached_subagent {
        let subagent = test
            .thread_manager
            .start_thread(StartThreadOptions {
                session_source: Some(SessionSource::SubAgent(SubAgentSource::ThreadSpawn {
                    parent_thread_id: test.session_configured.thread_id,
                    depth: 1,
                    agent_path: None,
                    agent_nickname: None,
                    agent_role: None,
                })),
                ..test.start_thread_options().await
            })
            .await?;
        wait_for_event(&subagent.thread, |event| {
            matches!(event, EventMsg::McpStartupComplete(_))
        })
        .await;
        let (mcp_config, _) = subagent
            .thread
            .current_mcp_config_and_runtime_context()
            .await;
        assert_eq!(
            subagent
                .thread
                .mcp_connection_statuses(&mcp_config)
                .await
                .get(&McpServerKey::unscoped("notes")),
            Some(&McpServerConnectionStatus::NotStarted),
        );
        (subagent.thread, subagent.thread_id)
    } else {
        (Arc::clone(&test.codex), test.session_configured.thread_id)
    };
    let responses = mount_sse_once(
        &server,
        sse(vec![ev_response_created("resp-1"), ev_completed("resp-1")]),
    )
    .await;

    thread
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "inject the history hint".to_string(),
            text_elements: Vec::new(),
        }]))
        .await?;
    wait_for_event(&thread, |event| matches!(event, EventMsg::TurnComplete(_))).await;

    let request = responses.single_request();
    let token_budgets = token_budget_contexts(&request);
    assert_eq!(token_budgets.len(), 1);
    let captures = assert_regex_match(
        &format!(
            r"^{CONTEXT_WINDOW_OPEN_TAG}\nAgent name: /root\nFirst context window id: ([0-9a-f-]{{36}})\nCurrent context window id: ([0-9a-f-]{{36}})\n{CONTEXT_WINDOW_CLOSE_TAG}$"
        ),
        &token_budgets[0],
    );
    assert_eq!(
        captures.get(1).expect("first window id capture").as_str(),
        captures.get(2).expect("current window id capture").as_str()
    );
    let tools = request.inputs_of_type("additional_tools");
    assert_eq!(tools.len(), 1);
    assert!(
        namespace_child_tool(&tools[0], "mcp__notes", "thread_hint").is_none(),
        "thread_hint should be hidden from model tool exposure"
    );
    let metadata = request.input().into_iter().find_map(|item| {
        let index = item["content"].as_array()?.iter().position(|content| {
            content["text"]
                .as_str()
                .is_some_and(|text| text.starts_with("manual history hint for thread "))
        })?;
        Some(
            item["internal_chat_message_metadata_passthrough"]["content_item_metadata"][index]
                .clone(),
        )
    });
    assert_eq!(metadata, None, "automatic Notes hints must not be produced");
    thread.shutdown_and_wait().await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_budget_reminder_emits_after_crossing_compaction_threshold() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_completed_with_tokens("resp-1", /*total_tokens*/ 8_000),
            ]),
            sse(vec![ev_response_created("resp-2"), ev_completed("resp-2")]),
        ],
    )
    .await;
    let test = test_codex()
        .with_pre_build_hook(|home| {
            std::fs::write(
                home.join("config.toml"),
                r#"
[features.token_budget]
enabled = false
reminder_threshold_tokens = 2000
reminder_message_template = "Custom reminder: {n_remaining}"
guidance_message = "Custom context guidance."
use_history_notes_extension = true
"#,
            )
            .expect("write legacy token budget preferences");
        })
        .with_model_info_override("destination", |model| {
            let mut budget = model_token_budget_config();
            budget.use_history_notes_extension = true;
            model
                .model_messages
                .as_mut()
                .expect("model messages")
                .token_budget = Some(budget);
        })
        .with_model("gpt-5.5")
        .with_config(|config| {
            config.model_context_window = Some(10_000);
            config.model_auto_compact_token_limit = Some(9_000);
            config.model_post_turn_compact_threshold_percent = 0;
        })
        .build(&server)
        .await?;

    test.submit_turn("cross threshold").await?;
    core_test_support::submit_thread_settings(
        &test.codex,
        ThreadSettingsOverrides {
            model: Some("destination".to_string()),
            ..Default::default()
        },
    )
    .await?;
    test.submit_text_turn("observe reminder").await?;

    let requests = responses.requests();
    assert_eq!(requests.len(), 2);
    let initial_context = token_budget_contexts(&requests[0]);
    assert_eq!(initial_context.len(), 1);
    assert_eq!(requests[1].body_json()["model"], "destination");
    for request in &requests {
        assert!(!request.body_contains_text(CONTEXT_WINDOW_GUIDANCE_OPEN_TAG));
        let metadata: Value = serde_json::from_str(
            &request
                .header("x-codex-turn-metadata")
                .expect("turn metadata"),
        )?;
        assert_eq!(metadata.get("history_ingest_requested"), None);
    }
    let reminder = codex_prompts::ResolvedModelMessages::bundled()
        .token_budget_reminder_template()
        .replace("{n_remaining}", "1000");
    assert_eq!(
        requests[1]
            .message_input_texts("developer")
            .into_iter()
            .filter(|text| *text == reminder)
            .count(),
        1
    );
    assert_eq!(token_budget_contexts(&requests[1]), initial_context);

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_budget_reminder_uses_body_after_prefix_window() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_completed_with_tokens("resp-1", /*total_tokens*/ 8_000),
            ]),
            sse(vec![
                ev_response_created("resp-2"),
                ev_completed_with_tokens("resp-2", /*total_tokens*/ 8_600),
            ]),
            sse(vec![ev_response_created("resp-3"), ev_completed("resp-3")]),
        ],
    )
    .await;
    let test = test_codex()
        .with_config(|config| {
            config.model_context_window = Some(10_000);
            config.model_auto_compact_token_limit = Some(1_000);
            config.model_auto_compact_token_limit_scope =
                AutoCompactTokenLimitScope::BodyAfterPrefix;
            config.token_budget = Some(TokenBudgetConfig {
                reminder_threshold_tokens: Some(600),
                ..TokenBudgetConfig::default()
            });
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server)
        .await?;

    test.submit_turn("establish prefix").await?;
    test.submit_turn("grow body").await?;
    test.submit_turn("observe reminder").await?;

    let requests = responses.requests();
    assert_eq!(requests.len(), 3);
    let reminder = codex_prompts::ResolvedModelMessages::bundled()
        .token_budget_reminder_template()
        .replace("{n_remaining}", "400");
    assert!(
        requests[1]
            .message_input_texts("developer")
            .into_iter()
            .all(|text| text != reminder),
        "first-window prefix should not count against the body-after-prefix reminder threshold"
    );
    assert_eq!(
        requests[2]
            .message_input_texts("developer")
            .into_iter()
            .filter(|text| *text == reminder)
            .count(),
        1
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn get_context_remaining_returns_token_budget_remaining_fragment() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let call_id = "remaining-call";
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_assistant_message("msg-1", "noted"),
                ev_completed_with_tokens("resp-1", /*total_tokens*/ 2_500),
            ]),
            sse(vec![
                ev_response_created("resp-2"),
                ev_custom_tool_call(call_id, "exec", GET_CONTEXT_REMAINING),
                ev_completed_with_tokens("resp-2", /*total_tokens*/ 2_500),
            ]),
            sse(vec![
                ev_response_created("resp-3"),
                ev_assistant_message("msg-3", "done"),
                ev_completed("resp-3"),
            ]),
        ],
    )
    .await;
    let test = test_codex()
        .with_config(|config| {
            config.model_context_window = Some(10_000);
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server)
        .await?;

    test.submit_turn("spend some tokens").await?;
    test.submit_turn("check remaining context").await?;

    let requests = responses.requests();
    assert_eq!(requests.len(), 3);
    assert!(
        tool_names(&requests[1]).iter().any(|name| name == "exec"),
        "exec should expose the stock Code Mode tool surface"
    );

    let token_budgets = token_budget_contexts(&requests[1]);
    assert_eq!(token_budgets.len(), 1);
    token_budget_window_ids(&token_budgets[0], "/root");
    assert_eq!(
        custom_tool_output_last_non_empty_text(&requests[2], call_id).as_deref(),
        Some(r#"{"tokens_left":6500}"#)
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn get_context_remaining_uses_body_after_prefix_window() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let call_id = "remaining-call";
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_assistant_message("msg-1", "noted"),
                ev_completed_with_usage(
                    "resp-1", /*input_tokens*/ 2_000, /*output_tokens*/ 500,
                ),
            ]),
            sse(vec![
                ev_response_created("resp-2"),
                ev_custom_tool_call(call_id, "exec", GET_CONTEXT_REMAINING),
                ev_completed_with_tokens("resp-2", /*total_tokens*/ 2_500),
            ]),
            sse(vec![
                ev_response_created("resp-3"),
                ev_assistant_message("msg-3", "done"),
                ev_completed("resp-3"),
            ]),
        ],
    )
    .await;
    let test = test_codex()
        .with_config(|config| {
            config.model_context_window = Some(10_000);
            config.model_auto_compact_token_limit = Some(7_000);
            config.model_auto_compact_token_limit_scope =
                AutoCompactTokenLimitScope::BodyAfterPrefix;
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server)
        .await?;

    test.submit_turn("spend some tokens").await?;
    test.submit_turn("check remaining context").await?;

    let requests = responses.requests();
    assert_eq!(requests.len(), 3);
    assert!(
        tool_names(&requests[1]).iter().any(|name| name == "exec"),
        "exec should expose the stock Code Mode tool surface"
    );

    assert_eq!(
        custom_tool_output_last_non_empty_text(&requests[2], call_id).as_deref(),
        Some(r#"{"tokens_left":6500}"#)
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn get_context_remaining_returns_unknown_when_threshold_is_unbounded() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let call_id = "remaining-call";
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_custom_tool_call(call_id, "exec", GET_CONTEXT_REMAINING),
                ev_completed("resp-1"),
            ]),
            sse(vec![
                ev_response_created("resp-2"),
                ev_assistant_message("msg-2", "done"),
                ev_completed("resp-2"),
            ]),
        ],
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.2", |model_info| {
            model_info.context_window = None;
            model_info.max_context_window = None;
        })
        .with_config(|config| {
            config.model_context_window = None;
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server)
        .await?;

    test.submit_turn("check remaining context").await?;

    let requests = responses.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        tool_names(&requests[0]).iter().any(|name| name == "exec"),
        "exec should expose the stock Code Mode tool surface"
    );

    assert_eq!(token_budget_contexts(&requests[0]), Vec::<String>::new());
    assert_eq!(
        custom_tool_output_last_non_empty_text(&requests[1], call_id).as_deref(),
        Some(r#"{"tokens_left":null}"#)
    );

    Ok(())
}

#[test_case(false; "token_budget_only")]
#[test_case(true; "with_client_developer_retention")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_budget_context_uses_new_window_after_compaction(
    retain_client_developer_messages: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_assistant_message("msg-1", "assistant before compact"),
                ev_completed("resp-1"),
            ]),
            sse(vec![ev_response_created("resp-2"), ev_completed("resp-2")]),
        ],
    )
    .await;
    let mut model_provider = built_in_model_providers(/*openai_base_url*/ None)["openai"].clone();
    model_provider.base_url = Some(format!("{}/v1", server.uri()));
    model_provider.supports_websockets = false;

    let test = test_codex()
        .with_config(move |config| {
            config.model_provider = model_provider;
            config.model_context_window = Some(CONFIGURED_CONTEXT_WINDOW);
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
            if retain_client_developer_messages {
                config
                    .features
                    .enable(Feature::RetainClientDeveloperMessages)
                    .expect("test config should allow client developer retention");
            }
        })
        .build(&server)
        .await?;

    if retain_client_developer_messages {
        test.codex
            .inject_response_items(vec![serde_json::from_value(json!({
                "type": "message",
                "role": "developer",
                "content": [{"type": "input_text", "text": "CLIENT_DEVELOPER_INSTRUCTIONS"}]
            }))?])
            .await?;
    }
    test.submit_turn("before compact").await?;
    test.codex.submit(Op::Compact { reload: None }).await?;
    assert_context_compaction_item_lifecycle(&test.codex).await;
    test.submit_turn("after compact").await?;

    let requests = responses.requests();
    assert_eq!(requests.len(), 2);

    let initial_token_budget = token_budget_contexts(&requests[0]);
    assert_eq!(initial_token_budget.len(), 1);
    let (initial_first_window_id, initial_previous_window_id, initial_window_id) =
        token_budget_window_ids(&initial_token_budget[0], "/root");
    let initial_turn_metadata: Value = serde_json::from_str(
        &requests[0]
            .header("x-codex-turn-metadata")
            .expect("initial context window metadata"),
    )?;
    assert_eq!(
        initial_turn_metadata["context_window_id"].as_str(),
        Some(initial_window_id.as_str())
    );
    let post_compaction_token_budget = token_budget_contexts(&requests[1]);
    assert_eq!(post_compaction_token_budget.len(), 1);
    let (
        post_compaction_first_window_id,
        post_compaction_previous_window_id,
        post_compaction_window_id,
    ) = token_budget_window_ids(&post_compaction_token_budget[0], "/root");
    let post_compaction_turn_metadata: Value = serde_json::from_str(
        &requests[1]
            .header("x-codex-turn-metadata")
            .expect("post-compaction context window metadata"),
    )?;
    assert_eq!(
        post_compaction_turn_metadata["context_window_id"].as_str(),
        Some(post_compaction_window_id.as_str())
    );
    assert_eq!(initial_previous_window_id, None);
    assert_eq!(initial_first_window_id, initial_window_id);
    assert_eq!(post_compaction_first_window_id, initial_first_window_id);
    assert_eq!(
        post_compaction_previous_window_id.as_deref(),
        Some(initial_window_id.as_str())
    );
    assert_ne!(post_compaction_window_id, initial_window_id);
    assert!(
        !requests[1]
            .message_input_texts("user")
            .iter()
            .any(|text| text == "before compact"),
        "token budget compaction should drop standalone prior user turns from conversation history"
    );
    assert!(
        requests[1]
            .message_input_texts("user")
            .iter()
            .any(|text| text.contains("<prior_user_turns>")
                && text.contains("Prior user message:\nbefore compact")),
        "token budget compaction should retain verbatim prior user turns in a user-role fragment"
    );
    assert!(
        !requests[1]
            .message_input_texts("developer")
            .iter()
            .any(|text| text.contains("before compact")),
        "prior user turns must not be promoted into developer-role messages"
    );
    assert!(
        !requests[1].body_contains_text("assistant before compact"),
        "token budget compaction should drop prior assistant messages"
    );
    assert_eq!(
        requests[1].body_contains_text("CLIENT_DEVELOPER_INSTRUCTIONS"),
        retain_client_developer_messages,
        "token budget compaction should retain client-authored developer messages when enabled"
    );
    assert!(
        requests[1].body_contains_text("after compact"),
        "follow-up should still include the new turn input"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_budget_compaction_runs_compact_hooks() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let test = test_codex()
        .with_pre_build_hook(write_token_budget_compact_hooks)
        .with_config(|config| {
            config.model_context_window = Some(CONFIGURED_CONTEXT_WINDOW);
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
            trust_discovered_hooks(config);
        })
        .build(&server)
        .await?;

    test.codex.submit(Op::Compact { reload: None }).await?;

    let pre_compact = wait_for_event_match(&test.codex, |event| match event {
        EventMsg::HookCompleted(completed)
            if completed.run.event_name == HookEventName::PreCompact =>
        {
            Some(completed.clone())
        }
        _ => None,
    })
    .await;
    assert_eq!(pre_compact.run.status, HookRunStatus::Completed);

    let post_compact = wait_for_event_match(&test.codex, |event| match event {
        EventMsg::HookCompleted(completed)
            if completed.run.event_name == HookEventName::PostCompact =>
        {
            Some(completed.clone())
        }
        _ => None,
    })
    .await;
    assert_eq!(post_compact.run.status, HookRunStatus::Completed);
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;

    Ok(())
}

#[test_case(false; "token_budget_only")]
#[test_case(true; "with_client_developer_retention")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_budget_mid_turn_auto_compaction_resets_before_active_follow_up(
    retain_client_developer_messages: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let call_id = "remaining-call";
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_function_call(call_id, "get_context_remaining", "{}"),
                ev_completed_with_tokens("resp-1", /*total_tokens*/ 9_500),
            ]),
            sse(vec![
                ev_response_created("resp-2"),
                ev_assistant_message("msg-2", "done"),
                ev_completed("resp-2"),
            ]),
        ],
    )
    .await;
    let mut model_provider = built_in_model_providers(/*openai_base_url*/ None)["openai"].clone();
    model_provider.name = "OpenAI (test)".into();
    model_provider.base_url = Some(format!("{}/v1", server.uri()));
    model_provider.supports_websockets = false;
    let test = test_codex()
        .with_model_info_override("gpt-5.2", |model_info| {
            model_info
                .model_messages
                .as_mut()
                .expect("bundled model should have model messages")
                .token_budget = Some(model_token_budget_config());
        })
        .with_config(move |config| {
            config.model_provider = model_provider;
            config.model_context_window = Some(10_000);
            config.token_budget = Some(TokenBudgetConfig {
                reminder_threshold_tokens: Some(16_384),
                reminder_message_template: "Bridge reminder: {n_remaining} tokens remain."
                    .to_string(),
                ..TokenBudgetConfig::default()
            });
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
            if retain_client_developer_messages {
                config
                    .features
                    .enable(Feature::RetainClientDeveloperMessages)
                    .expect("test config should allow client developer retention");
            }
        })
        .build(&server)
        .await?;

    if retain_client_developer_messages {
        test.codex
            .inject_response_items(vec![serde_json::from_value(json!({
                "type": "message",
                "role": "developer",
                "content": [{"type": "input_text", "text": "MID_TURN_CLIENT_INSTRUCTIONS"}]
            }))?])
            .await?;
    }
    test.submit_turn("trigger mid-turn auto compaction").await?;

    let requests = responses.requests();
    assert_eq!(
        requests.len(),
        2,
        "token-budget auto-compaction should reset locally before the continuation"
    );
    assert!(
        !requests
            .iter()
            .any(|request| request
                .body_contains_text("Use the model-owned context-window guidance.")),
        "an explicit token-budget config must not inherit model-owned guidance"
    );
    assert!(
        !requests
            .iter()
            .any(|request| request.body_contains_text(AUTO_COMPACT_FALLBACK_PROMPT)),
        "an explicit token-budget config must not enable model-owned fallback"
    );
    assert!(
        !requests[1].input().iter().any(|item| {
            item.get("type").and_then(Value::as_str) == Some("function_call_output")
                && item.get("call_id").and_then(Value::as_str) == Some(call_id)
        }),
        "fresh token-budget windows should drop active tool output with the prior history"
    );

    let initial_token_budget = token_budget_contexts(&requests[0]);
    assert_eq!(initial_token_budget.len(), 1);
    let (initial_first_window_id, _, initial_window_id) =
        token_budget_window_ids(&initial_token_budget[0], "/root");
    let follow_up_token_budget = token_budget_contexts(&requests[1]);
    assert_eq!(follow_up_token_budget.len(), 1);
    let (follow_up_first_window_id, follow_up_previous_window_id, follow_up_window_id) =
        token_budget_window_ids(&follow_up_token_budget[0], "/root");
    assert_eq!(follow_up_first_window_id, initial_first_window_id);
    assert_eq!(
        follow_up_previous_window_id.as_deref(),
        Some(initial_window_id.as_str())
    );
    assert!(
        requests[1].body_contains_text("trigger mid-turn auto compaction"),
        "a mid-turn rollover retains the active prompt"
    );
    assert_eq!(
        requests[1].body_contains_text("MID_TURN_CLIENT_INSTRUCTIONS"),
        retain_client_developer_messages,
        "mid-turn token-budget compaction should retain client-authored developer messages when enabled"
    );
    assert_ne!(
        follow_up_window_id, initial_window_id,
        "mid-turn token-budget auto-compaction should reset the context window"
    );

    Ok(())
}

#[test_case(AutoCompactTokenLimitScope::Total, 250_000, 96_000; "scoped budget")]
#[test_case(AutoCompactTokenLimitScope::BodyAfterPrefix, 100_000, 91_500; "full window")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn soft_checkpoint_reloads_written_state(
    scope: AutoCompactTokenLimitScope,
    window: i64,
    soft_usage: i64,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("soft"),
                ev_assistant_message("msg", "checkpoint boundary"),
                ev_completed_with_tokens("soft", soft_usage),
            ]),
            sse(vec![
                ev_response_created("write"),
                ev_exec_command_call("save", "echo ledger-proof-948 > checkpoint.txt"),
                ev_completed_with_tokens("write", soft_usage + 1_000),
            ]),
            sse(vec![
                ev_response_created("reset"),
                ev_function_call(
                    "reset-call",
                    "new_context",
                    r#"{"reload":{"sources":["@checkpoint.txt"]}}"#,
                ),
                ev_completed_with_tokens("reset", soft_usage + 2_000),
            ]),
            sse(vec![
                ev_response_created("finish"),
                ev_assistant_message("done", "done"),
                ev_completed("finish"),
            ]),
        ],
    )
    .await;
    let test = test_codex()
        .with_config(move |config| {
            config.model_context_window = Some(window);
            config.model_auto_compact_token_limit = Some(100_000);
            config.model_auto_compact_token_limit_scope = scope;
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server)
        .await?;
    test.submit_turn("checkpoint this work").await?;
    let requests = responses.requests();
    assert_eq!(requests.len(), 4);
    let window = token_budget_contexts(&requests[0]);
    let checkpoint = "Update durable state and call new_context with needed reload.sources at a safe checkpoint now.";
    for request in &requests[1..3] {
        assert_eq!(token_budget_contexts(request), window);
        assert!(request.body_contains_text("checkpoint boundary"));
        assert_eq!(
            request
                .message_input_texts("developer")
                .iter()
                .filter(|text| text.contains(checkpoint))
                .count(),
            1
        );
    }
    assert_ne!(token_budget_contexts(&requests[3]), window);
    assert!(!requests[3].body_contains_text(checkpoint));
    assert!(requests[3].body_contains_text("ledger-proof-948"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_budget_auto_compact_fallback_uses_buffer_until_new_context() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let trigger_call_id = "trigger-call";
    let fallback_call_id = "fallback-call";
    let new_context_call_id = "new-context-call";
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_custom_tool_call(trigger_call_id, "exec", GET_CONTEXT_REMAINING),
                ev_completed_with_tokens("resp-1", /*total_tokens*/ 9_500),
            ]),
            sse(vec![
                ev_response_created("fallback-tool-resp"),
                ev_custom_tool_call(
                    fallback_call_id,
                    "exec",
                    r#"await tools.exec_command({ cmd: "echo fallback-note > fallback-note.txt" });
text(JSON.stringify(await tools.get_context_remaining({})));"#,
                ),
                ev_completed_with_tokens("fallback-tool-resp", /*total_tokens*/ 10_000),
            ]),
            sse(vec![
                ev_response_created("new-context-resp"),
                ev_function_call(new_context_call_id, "new_context", "{}"),
                ev_completed_with_tokens("new-context-resp", /*total_tokens*/ 10_500),
            ]),
            sse(vec![
                ev_response_created("resp-2"),
                ev_assistant_message("msg-2", "done"),
                ev_completed("resp-2"),
            ]),
        ],
    )
    .await;
    let test = test_codex()
        .with_config(|config| {
            config.model_provider.name = "OpenAI (test)".into();
            config.model_context_window = Some(50_000);
            config.model_auto_compact_token_limit = Some(9_000);
            config.token_budget = Some(TokenBudgetConfig {
                auto_compact_fallback_prompt: Some(AUTO_COMPACT_FALLBACK_PROMPT.to_string()),
                auto_compact_fallback_buffer_tokens: Some(4_000),
                ..TokenBudgetConfig::default()
            });
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server)
        .await?;

    test.submit_turn("trigger auto compact fallback").await?;

    let requests = responses.requests();
    assert_eq!(requests.len(), 4);
    let fallback_request = &requests[1];
    assert!(
        fallback_request
            .message_input_texts("developer")
            .iter()
            .any(|text| text == AUTO_COMPACT_FALLBACK_PROMPT),
        "fallback prompt should be injected as a developer message"
    );
    assert!(
        tool_names(fallback_request)
            .iter()
            .any(|name| name == "exec"),
        "fallback should preserve the normal tool surface"
    );
    // Streaming tools can start before their own response.completed usage arrives.
    // The fallback step always observes the preceding response's 9,500 tokens.
    assert_eq!(
        custom_tool_output_last_non_empty_text(&requests[2], fallback_call_id).as_deref(),
        Some(r#"{"tokens_left":0}"#)
    );
    let initial_context = token_budget_contexts(&requests[0]);
    assert_eq!(token_budget_contexts(fallback_request), initial_context);
    assert_eq!(token_budget_contexts(&requests[2]), initial_context);
    assert!(requests[2].body_contains_text(AUTO_COMPACT_FALLBACK_PROMPT));
    assert!(requests[2].body_contains_text(fallback_call_id));
    let (_, _, initial_window_id) = token_budget_window_ids(&initial_context[0], "/root");
    let follow_up_context = token_budget_contexts(&requests[3]);
    let (_, previous_window_id, follow_up_window_id) =
        token_budget_window_ids(&follow_up_context[0], "/root");
    assert_eq!(
        previous_window_id.as_deref(),
        Some(initial_window_id.as_str())
    );
    assert_ne!(follow_up_window_id, initial_window_id);
    assert!(!requests[3].body_contains_text(AUTO_COMPACT_FALLBACK_PROMPT));
    assert!(
        requests[3]
            .inputs_of_type("custom_tool_call_output")
            .iter()
            .all(|item| item["call_id"] != fallback_call_id)
    );
    assert_eq!(
        std::fs::read_to_string(test.workspace_path("fallback-note.txt"))?.trim(),
        "fallback-note"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn token_budget_auto_compact_fallback_rolls_over_after_buffer() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_custom_tool_call("trigger-call", "exec", GET_CONTEXT_REMAINING),
                ev_completed_with_tokens("resp-1", /*total_tokens*/ 9_500),
            ]),
            sse(vec![
                ev_response_created("fallback-resp"),
                ev_custom_tool_call("buffer-call", "exec", GET_CONTEXT_REMAINING),
                ev_completed_with_tokens("fallback-resp", /*total_tokens*/ 13_500),
            ]),
            sse(vec![
                ev_response_created("resp-2"),
                ev_assistant_message("msg-2", "done"),
                ev_completed("resp-2"),
            ]),
        ],
    )
    .await;
    let test = test_codex()
        .with_config(|config| {
            config.model_provider.name = "OpenAI (test)".into();
            config.model_context_window = Some(50_000);
            config.model_auto_compact_token_limit = Some(9_000);
            config.token_budget = Some(TokenBudgetConfig {
                auto_compact_fallback_prompt: Some(AUTO_COMPACT_FALLBACK_PROMPT.to_string()),
                auto_compact_fallback_buffer_tokens: Some(4_000),
                ..TokenBudgetConfig::default()
            });
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server)
        .await?;

    test.submit_turn("exhaust the fallback buffer").await?;

    let requests = responses.requests();
    assert_eq!(requests.len(), 3);
    let fallback_request = &requests[1];
    assert!(
        fallback_request
            .message_input_texts("developer")
            .iter()
            .any(|text| text == AUTO_COMPACT_FALLBACK_PROMPT)
    );
    assert!(!requests[2].body_contains_text(AUTO_COMPACT_FALLBACK_PROMPT));
    assert!(requests[2].body_contains_text("exhaust the fallback buffer"));
    assert!(
        requests[2]
            .inputs_of_type("custom_tool_call_output")
            .iter()
            .all(|item| item["call_id"] != "buffer-call")
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_context_tool_skips_auto_compact_fallback() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let call_id = "new-window-call";
    let responses = mount_sse_sequence(
        &server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_function_call(call_id, "new_context", "{}"),
                ev_completed_with_tokens("resp-1", /*total_tokens*/ 9_500),
            ]),
            sse(vec![
                ev_response_created("resp-3"),
                ev_assistant_message("msg-3", "done"),
                ev_completed("resp-3"),
            ]),
        ],
    )
    .await;
    let mut extensions = ExtensionRegistryBuilder::<Config>::new();
    install(&mut extensions, |config: &Config| SkillsExtensionConfig {
        include_instructions: config.include_skill_instructions,
        catalog_deltas_enabled: config.features.enabled(Feature::SkillCatalogDeltas),
        omit_descriptions: false,
        max_context_tokens: config.skill_max_context_tokens,
        bundled_skills_enabled: config.bundled_skills_enabled(),
        cloud_skill_enabled: config.cloud_skill_enabled,
    });
    let test = test_codex()
        .with_extensions(Arc::new(extensions.build()))
        .with_config(|config| {
            config.model_context_window = Some(10_000);
            config.token_budget = Some(TokenBudgetConfig {
                auto_compact_fallback_prompt: Some(AUTO_COMPACT_FALLBACK_PROMPT.to_string()),
                auto_compact_fallback_buffer_tokens: Some(4_000),
                ..TokenBudgetConfig::default()
            });
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server)
        .await?;

    test.submit_turn("request new context window").await?;

    let requests = responses.requests();
    assert_eq!(requests.len(), 2);
    assert!(!requests[1].body_contains_text(AUTO_COMPACT_FALLBACK_PROMPT));
    assert!(
        tool_names(&requests[0])
            .iter()
            .any(|name| name == "new_context"),
        "new_context should be exposed when token budget is enabled"
    );
    let initial_token_budget = token_budget_contexts(&requests[0]);
    assert_eq!(initial_token_budget.len(), 1);
    let (initial_first_window_id, _, initial_window_id) =
        token_budget_window_ids(&initial_token_budget[0], "/root");
    let new_window_token_budget = token_budget_contexts(&requests[1]);
    assert_eq!(new_window_token_budget.len(), 1);
    let (new_first_window_id, new_previous_window_id, new_window_id) =
        token_budget_window_ids(&new_window_token_budget[0], "/root");
    assert_eq!(new_first_window_id, initial_first_window_id);
    assert_eq!(
        new_previous_window_id.as_deref(),
        Some(initial_window_id.as_str())
    );
    assert_ne!(new_window_id, initial_window_id);
    assert!(
        requests[1].body_contains_text("request new context window"),
        "new_context retains the active prompt"
    );
    let snapshot = context_snapshot::format_labeled_requests_snapshot(
        "New context window tool installs fresh full context before the next follow-up request.",
        &[("Final Follow-Up Request", &requests[1])],
        &ContextSnapshotOptions::default().rewrite_known_segments(),
    );
    insta::assert_snapshot!(
        "token_budget_new_context_window_tool_full_context",
        snapshot
    );

    Ok(())
}

#[test_case(false; "current checkpoint")]
#[test_case(true; "legacy checkpoint")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_context_recovers_completed_user_text_live_and_after_resume(
    legacy_checkpoint: bool,
) -> Result<()> {
    use codex_protocol::models::ImageReference;

    skip_if_no_network!(Ok(()));
    let server = start_mock_server().await;
    let completed = |id| {
        sse(vec![
            ev_assistant_message("answer", "Acknowledged."),
            ev_completed(id),
        ])
    };
    let reset = |id| {
        sse(vec![
            ev_function_call(id, "new_context", "{}"),
            ev_completed(id),
        ])
    };
    let mut script = vec![
        completed("constraint"),
        completed("over-budget"),
        completed("fits-one"),
        completed("fits-two"),
        completed("oversized"),
        completed("mixed-media"),
        reset("first-reset"),
        reset("second-reset"),
        completed("checkpointed"),
        reset("resumed-reset"),
        completed("resumed"),
    ];
    if legacy_checkpoint {
        script.extend((0..9).map(|_| completed("short-prompt")));
        script.extend([reset("check-count"), completed("count-checked")]);
    }
    let responses = mount_sse_sequence(&server, script).await;
    let mut policy = codex_guardian_context::ElasticBudgetConfig::default();
    let entry_tokens = 900;
    let skills_minimum = codex_guardian_context::DEFAULT_MAX_INPUT_TOKENS
        - usize::try_from(policy.total_minimum_tokens())?
        + entry_tokens;
    policy.sections.insert(
        codex_guardian_context::ElasticSection::TrustedSkills,
        codex_guardian_context::ElasticSectionLimits::new(skills_minimum, entry_tokens)?,
    );
    let fixture = || {
        let policy = policy.clone();
        test_codex().with_config(move |config| {
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
            // Elastic retention can preserve more than eight inputs. Exercise the reset's
            // own message cap independently of the underlying recorder's default cap.
            config.guardian_sync_elastic_budget = legacy_checkpoint.then_some(policy);
        })
    };
    let initial = fixture().build(&server).await?;
    let exact = "  instead of maintaining our own subset\ndrop the rest existing flag parsing from go.  \n保留原文 ";
    let over_budget = format!("Over the combined reload budget. {}", "A".repeat(2970));
    let fits_one = format!("Fitting message one. {}", "B".repeat(2970));
    let fits_two = format!("Fitting message two. {}", "C".repeat(2970));
    let large = format!("Oversized paste. {}", "D".repeat(12_000));
    for prompt in [exact, &over_budget, &fits_one, &fits_two, &large] {
        initial.submit_text_turn(prompt).await?;
    }
    let media_text = "Mixed-media text survives without its image.";
    let media_file = "file-previous-image";
    initial
        .codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![
            UserInput::Text {
                text: media_text.into(),
                text_elements: vec![],
            },
            UserInput::Image {
                image: ImageReference::File {
                    file_id: media_file.into(),
                },
                detail: None,
            },
        ]))
        .await?;
    wait_for_event(&initial.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;

    let active = "Reset and check the earlier constraint.";
    initial.submit_text_turn(active).await?;
    let first = responses.requests();
    assert_eq!(first.len(), 9);
    assert!(first[6].body_contains_text(media_text));
    assert!(first[6].body_contains_text(media_file));
    for after_reset in [&first[7], &first[8]] {
        assert_eq!(
            after_reset
                .body_json()
                .to_string()
                .matches("Prior user message:")
                .count(),
            4,
            "automatic recovery keeps exact text including mixed-media text across resets"
        );
        assert_eq!(
            after_reset
                .message_input_texts("user")
                .iter()
                .filter(|text| text.as_str() == active)
                .count(),
            1
        );
        assert!(after_reset.body_contains_text(
            "Earlier user messages (verbatim; some earlier, oversized, or non-text content omitted):"
        ));
        assert!(after_reset.body_contains_text(&format!("Prior user message:\n{exact}")));
        assert!(after_reset.body_contains_text(&format!(
            "Prior user message:\n{fits_one}\n\nPrior user message:\n{fits_two}\n\nPrior user message:\n{media_text}"
        )));
        for omitted in [
            "Over the combined reload budget.",
            "Oversized paste.",
            media_file,
            "Acknowledged.",
        ] {
            assert!(
                !after_reset.body_contains_text(omitted),
                "unexpected historical content {omitted:?}"
            );
        }
        assert!(!after_reset.body_contains_text(&format!("Prior user message:\n{active}")));
    }

    let mut builder = fixture();
    let resumed = if legacy_checkpoint {
        // Reopen the same history as an older Mekugi build would have written it:
        // original completion events survive, but the compaction has no completion map.
        let path = initial.codex.rollout_path().expect("saved rollout");
        initial.codex.shutdown_and_wait().await?;
        let rollout = std::fs::read_to_string(&path)?;
        let mut lines = Vec::new();
        let mut changed = 0;
        for line in rollout.lines() {
            let mut item: Value = serde_json::from_str(line)?;
            if item["type"] == "compacted"
                && let Some(retained) = item["payload"]["retained_context"].as_object_mut()
                && retained.remove("completed_user_turns").is_some()
            {
                changed += 1;
                lines.push(item.to_string());
            } else {
                lines.push(line.to_owned());
            }
        }
        assert_eq!(changed, 2);
        std::fs::write(&path, format!("{}\n", lines.join("\n")))?;
        builder
            .resume(&server, Arc::clone(&initial.home), path)
            .await?
    } else {
        builder.restart(&server, &initial).await?
    };
    assert_eq!(
        resumed.session_configured.thread_id,
        initial.session_configured.thread_id
    );
    let after_resume = "Recover the earlier constraint after restarting.";
    resumed.submit_text_turn(after_resume).await?;
    let requests = responses.requests();
    assert_eq!(requests.len(), 11);
    let first_after_resumed_reset = &requests[10];
    assert!(first_after_resumed_reset.body_contains_text(&format!("Prior user message:\n{exact}")));
    assert!(
        first_after_resumed_reset.body_contains_text(&format!("Prior user message:\n{media_text}"))
    );
    assert_eq!(
        first_after_resumed_reset
            .message_input_texts("user")
            .iter()
            .filter(|text| text.as_str() == after_resume)
            .count(),
        1
    );
    assert!(
        !first_after_resumed_reset
            .body_contains_text(&format!("Prior user message:\n{after_resume}"))
    );
    if legacy_checkpoint {
        let prompts = (0..9)
            .map(|n| format!("Short prior message {n}."))
            .collect::<Vec<_>>();
        for prompt in &prompts {
            resumed.submit_text_turn(prompt).await?;
        }
        resumed
            .submit_text_turn("Check the message-count limit.")
            .await?;
        let requests = responses.requests();
        assert_eq!(requests.len(), 22);
        let last = requests.last().expect("first request after the last reset");
        assert!(!last.body_contains_text(&prompts[0]));
        assert!(last.body_contains_text(
            "Earlier user messages (verbatim; some earlier, oversized, or non-text content omitted):"
        ));
        let expected = prompts[1..]
            .iter()
            .map(|text| format!("Prior user message:\n{text}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        assert!(last.body_contains_text(&expected));
    }
    resumed.codex.shutdown_and_wait().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_context_retains_active_prompt_steer_and_answer_twice() -> Result<()> {
    use core_test_support::responses::ev_function_call_with_namespace;
    use core_test_support::streaming_sse::StreamingSseChunk;
    use core_test_support::streaming_sse::start_streaming_sse_server;
    use tokio::sync::oneshot;

    skip_if_no_network!(Ok(()));
    let question = "Where should the report go?\nChoose one.";
    let options = json!([{"label":"Review"}, {"label":"Archive","description":"Private storage"}]);
    let questions = json!({"questions": [
        {"question": question, "options": options},
        {"question": "Unanswered second question"}
    ]});
    let response = |id, events: Vec<Value>| StreamingSseChunk {
        gate: None,
        body: sse([
            vec![ev_response_created(id)],
            events,
            vec![ev_completed(id)],
        ]
        .concat()),
    };
    let (release, gate) = oneshot::channel();
    let (streaming, _) = start_streaming_sse_server(vec![
        vec![response(
            "ask",
            vec![ev_function_call_with_namespace(
                "request",
                "functions",
                "request_user_input_async",
                &questions.to_string(),
            )],
        )],
        vec![response(
            "waiting",
            vec![ev_assistant_message("sent", "Questions sent.")],
        )],
        vec![StreamingSseChunk {
            gate: Some(gate),
            ..response("active", vec![])
        }],
        vec![response(
            "first",
            vec![ev_function_call("reset-1", "new_context", "{}")],
        )],
        vec![response(
            "second",
            vec![ev_function_call("reset-2", "new_context", "{}")],
        )],
        vec![response(
            "done",
            vec![ev_assistant_message("final", "Done.")],
        )],
    ])
    .await;
    let server = start_mock_server().await;
    let base_url = format!("{}/v1", streaming.uri());
    let test = test_codex()
        .with_model_info_override("gpt-5.2", |model| {
            model.tool_mode = Some(codex_protocol::openai_models::ToolMode::CodeModeOnly);
        })
        .with_config(move |config| {
            config.model_provider.base_url = Some(base_url);
            config.experimental_request_user_input_enabled = true;
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("token budget");
            config
                .features
                .disable(Feature::EnableRequestCompression)
                .expect("uncompressed fixture");
        })
        .build_with_auto_env(&server)
        .await?;
    test.submit_turn("Prior turn, ask two questions.").await?;
    let text_input = |parts: &[&str]| {
        TurnInputRequest::user_input(
            parts
                .iter()
                .map(|text| UserInput::Text {
                    text: (*text).to_string(),
                    text_elements: vec![],
                })
                .collect(),
        )
    };
    let prompt = "Current prompt.\nKeep this spacing.";
    test.codex
        .start_or_steer_turn(text_input(&[prompt]))
        .await?;
    let turn = wait_for_event_match(&test.codex, |event| match event {
        EventMsg::TurnStarted(event) => Some(event.turn_id.clone()),
        _ => None,
    })
    .await;
    tokio::time::timeout(Duration::from_secs(10), streaming.wait_for_request_count(3)).await?;
    let answer =
        r#"<question_answers>[{"id":"q1","choice":2,"note":"Only privately."}]</question_answers>"#;
    let steer = "And use the short format.";
    test.codex
        .steer_turn(text_input(&[answer, steer]), turn)
        .await?;
    let _ = release.send(());
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    let requests = streaming.requests().await;
    assert_eq!(requests.len(), 6);
    for request in &requests[4..] {
        let body: Value = serde_json::from_slice(request)?;
        let items = body["input"].as_array().expect("model input");
        let wanted = items
            .iter()
            .filter_map(|item| {
                let role = item["role"].as_str()?;
                let parts: Vec<_> = item["content"]
                    .as_array()?
                    .iter()
                    .filter_map(|p| p["text"].as_str())
                    .collect();
                (role == "assistant" || parts.contains(&prompt) || parts.contains(&answer))
                    .then_some((role, parts))
            })
            .collect::<Vec<_>>();
        let [("user", first), ("assistant", definition), ("user", reply)] = wanted.as_slice()
        else {
            panic!("expected ordered prompt, question and steer: {wanted:?}");
        };
        assert_eq!(first.as_slice(), [prompt]);
        assert_eq!(reply.as_slice(), [answer, steer]);
        let [definition] = definition.as_slice() else {
            panic!("one question record")
        };
        let definitions: Value = serde_json::from_str(definition)?;
        assert_eq!(definitions.as_array().unwrap().len(), 1);
        assert_eq!(definitions[0]["id"], "q1");
        assert_eq!(definitions[0]["question"], question);
        assert_eq!(definitions[0]["options"][1]["label"], "Archive");
        assert!(
            items.iter().any(|item| {
                item["role"].as_str() == Some("user")
                    && item["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p["text"].as_str())
                        .any(|text| {
                            text.contains("<prior_user_turns>")
                                && text
                                    .contains("Prior user message:\nPrior turn, ask two questions.")
                        })
            }),
            "prior completed user turn should be retained in a user-role prior_user_turns fragment"
        );
        assert!(!body.to_string().contains("Unanswered second question"));
    }
    streaming.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_retained_input_stops_turn_before_resampling() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = start_mock_server().await;
    let responses = mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("one"),
            ev_exec_command_call("step-one", "echo first-proof"),
            ev_completed_with_tokens("one", 56_000),
        ]),
    )
    .await;
    let test = test_codex()
        .with_config(|config| {
            config.model_context_window = Some(250_000);
            config.model_auto_compact_token_limit = Some(50_000);
            config.model_auto_compact_token_limit_scope = AutoCompactTokenLimitScope::Total;
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server)
        .await?;
    let prompt = "one two three four ".repeat(14_000);
    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: prompt.clone(),
            text_elements: vec![],
        }]))
        .await?;
    let message = wait_for_event_match(&test.codex, |event| match event {
        EventMsg::Error(error) => Some(error.message.clone()),
        _ => None,
    })
    .await;
    assert!(
        message.contains("Retained context still reaches the limit"),
        "{message}"
    );
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnComplete(_))).await;
    assert!(responses.single_request().body_contains_text(&prompt));
    Ok(())
}

async fn collect_user_item_until_turn_complete(
    codex: &codex_core::CodexThread,
) -> Result<codex_protocol::items::UserMessageItem> {
    let mut user_item = None;
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(30), codex.next_event())
            .await
            .expect("timeout waiting for turn event")
            .expect("event stream ended")
            .msg;
        match ev {
            EventMsg::ItemCompleted(ItemCompletedEvent {
                item: TurnItem::UserMessage(item),
                ..
            }) => {
                user_item = Some(item);
            }
            EventMsg::TurnComplete(_) => break,
            _ => {}
        }
    }
    user_item.ok_or_else(|| anyhow::anyhow!("expected ItemCompleted(TurnItem::UserMessage)"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn large_user_message_spill_preserves_model_history_resets_and_retained_context() -> Result<()>
{
    skip_if_no_network!(Ok(()));

    use anyhow::Context as _;
    use codex_history::RetainedContextEntry;
    use codex_protocol::shell_environment::session_tmp_path;
    use core_test_support::responses::mount_response_handler;
    use core_test_support::responses::sse_response;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::OnceLock;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    let constraint = "Do not publish.";
    let prompt_256 = format!("{constraint} {}", "a".repeat(256 - constraint.len() - 1));
    assert_eq!(prompt_256.len(), 256);

    // 1. 256-byte prompt stays unspilled with no spill file or path note.
    let server_256 = start_mock_server().await;
    let responses_256 = mount_sse_once(
        &server_256,
        sse(vec![
            ev_response_created("r-256"),
            ev_assistant_message("a-256", "Within limit."),
            ev_completed("r-256"),
        ]),
    )
    .await;
    let test_256 = test_codex()
        .with_config(|config| {
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server_256)
        .await?;
    test_256
        .codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: prompt_256.clone(),
            text_elements: Vec::new(),
        }]))
        .await?;
    let user_256 = collect_user_item_until_turn_complete(&test_256.codex).await?;
    assert_eq!(user_256.spilled_path, None);
    assert_eq!(user_256.message(), prompt_256);
    assert!(
        !session_tmp_path(test_256.session_configured.session_id)
            .join("user_messages")
            .exists()
    );
    let user_texts_256 = responses_256.single_request().message_input_texts("user");
    assert_eq!(
        user_texts_256
            .iter()
            .filter(|text| text.contains(constraint))
            .count(),
        1
    );
    assert!(user_texts_256.iter().any(|text| text == &prompt_256));
    assert!(
        user_texts_256
            .iter()
            .all(|text| !text.contains("[Verbatim user message saved at"))
    );
    let _ = std::fs::remove_dir_all(session_tmp_path(test_256.session_configured.session_id));

    // 2. 257-byte prompt spills natively while keeping verbatim text across model calls,
    //    empty-reload new_context resets (even after spill deletion), RetainedContext, and TurnItem.
    let prompt_257 = format!("{constraint} {}", "b".repeat(257 - constraint.len() - 1));
    assert_eq!(prompt_257.len(), 257);

    let server = start_mock_server().await;
    let call_count = Arc::new(AtomicUsize::new(0));
    let spill_dir_cell = Arc::new(OnceLock::<PathBuf>::new());
    let captured_spill_path = Arc::new(Mutex::new(None::<PathBuf>));

    let prompt_for_handler = prompt_257.clone();
    let call_count_handler = Arc::clone(&call_count);
    let spill_dir_handler = Arc::clone(&spill_dir_cell);
    let captured_spill_handler = Arc::clone(&captured_spill_path);
    let responses = mount_response_handler(&server, move |_request| {
        let call_idx = call_count_handler.fetch_add(1, Ordering::SeqCst);
        match call_idx {
            0 => {
                let spill_dir = spill_dir_handler.get().expect("spill dir initialized");
                let mut entries: Vec<PathBuf> = std::fs::read_dir(spill_dir)
                    .expect("read user_messages dir")
                    .map(|entry| entry.expect("dir entry").path())
                    .collect();
                assert_eq!(entries.len(), 1, "expected 1 spilled file in {spill_dir:?}");
                let spilled = entries.pop().expect("single spill entry");
                let name = spilled
                    .file_name()
                    .and_then(|n| n.to_str())
                    .expect("file name");
                assert!(name.starts_with("msg-"), "unexpected spill name: {name}");
                let saved = std::fs::read_to_string(&spilled).expect("read spilled file");
                assert_eq!(saved, prompt_for_handler);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    let mode = std::fs::metadata(&spilled)
                        .expect("spill metadata")
                        .permissions()
                        .mode();
                    assert_eq!(mode & 0o777, 0o600);
                }
                *captured_spill_handler.lock().expect("lock spill path") = Some(spilled.clone());
                // Delete before new_context executes mid-turn to prove projection never reads disk.
                std::fs::remove_file(&spilled).expect("remove spilled file");

                sse_response(sse(vec![
                    ev_response_created("r-t1-0"),
                    ev_function_call("reset-1", "new_context", r#"{"reload":{"sources":[]}}"#),
                    ev_completed("r-t1-0"),
                ]))
            }
            1 => sse_response(sse(vec![
                ev_response_created("r-t1-1"),
                ev_assistant_message("a-t1", "Turn 1 complete."),
                ev_completed("r-t1-1"),
            ])),
            2 => sse_response(sse(vec![
                ev_response_created("r-t2-0"),
                ev_function_call("reset-2", "new_context", r#"{"reload":{"sources":[]}}"#),
                ev_completed("r-t2-0"),
            ])),
            3 => sse_response(sse(vec![
                ev_response_created("r-t2-1"),
                ev_assistant_message("a-t2", "Turn 2 complete."),
                ev_completed("r-t2-1"),
            ])),
            other => panic!("unexpected provider request index {other}"),
        }
    })
    .await;

    let test = test_codex()
        .with_config(|config| {
            config
                .features
                .enable(Feature::TokenBudget)
                .expect("test config should allow token budget");
        })
        .build(&server)
        .await?;
    let session_tmp = session_tmp_path(test.session_configured.session_id);
    spill_dir_cell
        .set(session_tmp.join("user_messages"))
        .expect("spill dir cell unset");

    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: prompt_257.clone(),
            text_elements: Vec::new(),
        }]))
        .await?;
    let user_257 = collect_user_item_until_turn_complete(&test.codex).await?;

    let spilled_path = captured_spill_path
        .lock()
        .expect("lock spill path")
        .clone()
        .context("spilled file should have been captured")?;
    let spilled_str = spilled_path.to_string_lossy().into_owned();
    let spill_filename = spilled_path
        .file_name()
        .and_then(|n| n.to_str())
        .context("spill filename")?
        .to_owned();

    assert_eq!(user_257.spilled_path.as_deref(), Some(spilled_str.as_str()));
    assert_eq!(
        user_257.content,
        vec![UserInput::Text {
            text: prompt_257.clone(),
            text_elements: Vec::new(),
        }]
    );

    let turn1_requests = responses.requests();
    assert_eq!(turn1_requests.len(), 2);
    for (idx, req) in turn1_requests.iter().enumerate() {
        let user_texts = req.message_input_texts("user");
        assert_eq!(
            user_texts
                .iter()
                .filter(|text| text.contains(constraint))
                .count(),
            1,
            "request {idx} should include exact constraint once in role=user: {user_texts:?}"
        );
        assert!(
            user_texts.iter().any(|text| text == &prompt_257),
            "request {idx} missing verbatim 257B prompt"
        );
        assert!(
            user_texts.iter().any(|text| {
                text.starts_with("[Verbatim user message saved at @")
                    && text.contains(&format!("user_messages/{spill_filename}"))
                    && text.ends_with(']')
            }),
            "request {idx} missing spill path note: {user_texts:?}"
        );
        let assistant_texts = req.message_input_texts("assistant");
        assert!(
            assistant_texts
                .iter()
                .all(|text| !text.contains("Tool context: attachments")
                    && !text.contains(constraint)),
            "request {idx} must not synthesize Tool context: attachments duplicate"
        );
    }

    // Turn 2: start a new turn and trigger empty new_context reset; verify prior completed turn stays verbatim.
    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "Follow-up turn 2.".to_owned(),
            text_elements: Vec::new(),
        }]))
        .await?;
    let _user_turn2 = collect_user_item_until_turn_complete(&test.codex).await?;

    let all_requests = responses.requests();
    assert_eq!(all_requests.len(), 4);
    let turn2_reset_user_texts = all_requests[3].message_input_texts("user");
    let expected_prior = format!("Prior user message:\n{prompt_257}");
    assert!(
        turn2_reset_user_texts
            .iter()
            .any(|text| text.contains("<prior_user_turns>") && text.contains(&expected_prior)),
        "expected verbatim 257B prompt in <prior_user_turns>: {turn2_reset_user_texts:?}"
    );

    let snapshot = test.codex.conversation_history_snapshot().await;
    let retained = snapshot
        .retained_context()
        .context("expected live retained context")?;
    assert!(retained.ordered_entries().any(|(_, entry)| {
        matches!(entry, RetainedContextEntry::UserMessage(msg) if msg.text == prompt_257)
    }));

    let _ = std::fs::remove_dir_all(session_tmp);
    Ok(())
}

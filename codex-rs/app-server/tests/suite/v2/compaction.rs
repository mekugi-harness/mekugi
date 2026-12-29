//! End-to-end compaction flow tests.
//!
//! Phases:
//! 1) Arrange: mock Responses endpoints + config.
//! 2) Act: start a thread and submit multiple turns to trigger auto-compaction.
//! 3) Assert: verify item/started + item/completed notifications for context compaction.

use anyhow::Result;
use app_test_support::ChatGptAuthFixture;
use app_test_support::MockResponsesConfig;
use app_test_support::TestAppServer;
use app_test_support::write_chatgpt_auth;
use codex_app_server_protocol::CodexErrorInfo;
use codex_app_server_protocol::ContextReset;
use codex_app_server_protocol::ErrorNotification;
use codex_app_server_protocol::FeatureUseCounts;
use codex_app_server_protocol::FeatureUseReadResponse;
use codex_app_server_protocol::HookEventName;
use codex_app_server_protocol::HookStartedNotification;
use codex_app_server_protocol::ItemCompletedNotification;
use codex_app_server_protocol::ItemStartedNotification;
use codex_app_server_protocol::JSONRPCError;
use codex_app_server_protocol::RawResponseCompletedNotification;
use codex_app_server_protocol::RequestId;
use codex_app_server_protocol::ResponseUsageMetadata;
use codex_app_server_protocol::ThreadCompactCancelResponse;
use codex_app_server_protocol::ThreadCompactMode;
use codex_app_server_protocol::ThreadCompactStartParams;
use codex_app_server_protocol::ThreadCompactStartResponse;
use codex_app_server_protocol::ThreadForkParams;
use codex_app_server_protocol::ThreadForkResponse;
use codex_app_server_protocol::ThreadHistoryMode;
use codex_app_server_protocol::ThreadItemPayload;
use codex_app_server_protocol::ThreadQueueListResponse;
use codex_app_server_protocol::ThreadQueueStartResponse;
use codex_app_server_protocol::ThreadResumeParams;
use codex_app_server_protocol::ThreadResumeResponse;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_app_server_protocol::TokenUsageBreakdown;
use codex_app_server_protocol::TurnCompletedNotification;
use codex_app_server_protocol::TurnInterruptResponse;
use codex_app_server_protocol::TurnStartParams;
use codex_app_server_protocol::TurnStartResponse;
use codex_app_server_protocol::TurnStatus;
use codex_app_server_protocol::UserInput as V2UserInput;
use codex_config::types::AuthCredentialsStoreMode;
use codex_features::Feature;
use codex_protocol::protocol::ContextResetStatus;
use codex_protocol::protocol::ReloadSelection;
use codex_utils_absolute_path::test_support::PathExt;
use codex_utils_path_uri::LegacyAppPathString;
use core_test_support::responses;
use core_test_support::skip_if_no_network;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;
use test_case::test_case;
use tokio::time::timeout;

// macOS and Windows CI can spend tens of seconds starting app-server
// subprocesses or processing test RPCs under load.
#[cfg(any(target_os = "macos", windows))]
const DEFAULT_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
#[cfg(not(any(target_os = "macos", windows)))]
const DEFAULT_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const AUTO_COMPACT_LIMIT: i64 = 1_000;
const COMPACT_PROMPT: &str = "Summarize the conversation.";
const INVALID_REQUEST_ERROR_CODE: i64 = -32600;

#[derive(Clone, Copy)]
enum CompactionRoute {
    Local,
    Remote,
}

/// Prediction forks retain their prompt through pre-, mid-, and post-turn thresholds,
/// while their parent still compacts normally and keeps the same skill and tool inputs.
#[test_case(ThreadHistoryMode::Legacy, 0; "legacy pre-turn")]
#[test_case(ThreadHistoryMode::Paginated, 0; "paginated pre-turn")]
#[test_case(ThreadHistoryMode::Legacy, 95; "legacy post-turn")]
#[test_case(ThreadHistoryMode::Paginated, 95; "paginated post-turn")]
#[tokio::test]
async fn prediction_forks_do_not_auto_compact(
    history_mode: ThreadHistoryMode,
    post_turn_percent: u8,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let mock = responses::mount_sse_sequence(
        &server,
        vec![
            responses::sse(vec![
                responses::ev_assistant_message("seed", "Remember the original context."),
                responses::ev_completed_with_tokens("seed", /*total_tokens*/ 70_000),
            ]),
            responses::sse(vec![
                responses::ev_function_call("call", "unknown_test_tool", "{}"),
                responses::ev_completed_with_tokens("tool", /*total_tokens*/ 330_000),
            ]),
            responses::sse(vec![
                responses::ev_assistant_message("prediction", "Prediction complete."),
                responses::ev_completed_with_tokens("prediction", /*total_tokens*/ 330_000),
            ]),
            responses::sse(vec![
                responses::ev_assistant_message("next-prediction", "Still the original context."),
                responses::ev_completed_with_tokens(
                    "next-prediction",
                    /*total_tokens*/ 330_000,
                ),
            ]),
            responses::sse(vec![
                responses::ev_assistant_message("parent", "Parent complete."),
                responses::ev_completed_with_tokens("parent", /*total_tokens*/ 330_000),
            ]),
            responses::sse(vec![
                responses::ev_assistant_message("summary", "Compacted parent context."),
                responses::ev_completed_with_tokens("summary", /*total_tokens*/ 200),
            ]),
            responses::sse(vec![
                responses::ev_assistant_message("after", "Parent after compaction."),
                responses::ev_completed_with_tokens("after", /*total_tokens*/ 120),
            ]),
        ],
    )
    .await;
    let codex_home = TempDir::new()?;
    compaction_config(&server.uri(), /*auto_compact_limit*/ 200_000)
        .with_root_config(&format!(
            "model_post_turn_compact_threshold_percent = {post_turn_percent}"
        ))
        .write(codex_home.path())?;
    let skill_dir = codex_home.path().join("skills/cache-test");
    std::fs::create_dir_all(&skill_dir)?;
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: cache-test\ndescription: Retain this skill metadata across prediction forks.\n---\nUse the original context.\n",
    )?;
    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build_initialized()
        .await?;
    let parent = mcp
        .start_thread(ThreadStartParams {
            history_mode: Some(history_mode),
            ..Default::default()
        })
        .await?;
    send_turn_and_wait(&mut mcp, &parent.thread.id, "Seed").await?;
    let fork_id = mcp
        .send_thread_fork_request(ThreadForkParams {
            thread_id: parent.thread.id.clone(),
            experimental_prediction_mode: true,
            ephemeral: true,
            exclude_turns: true,
            ..Default::default()
        })
        .await?;
    let child: ThreadForkResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(fork_id)).await??;
    for (thread_id, expected_requests) in [
        (&child.thread.id, 3),
        (&child.thread.id, 4),
        (&parent.thread.id, if post_turn_percent > 0 { 6 } else { 5 }),
        (&parent.thread.id, 7),
    ] {
        let completed = mcp
            .start_turn_and_wait_for_completion(TurnStartParams {
                thread_id: thread_id.clone(),
                input: vec![V2UserInput::Text {
                    text: "Continue".into(),
                    text_elements: vec![],
                }],
                ..Default::default()
            })
            .await?;
        assert_eq!(completed.turn.status, TurnStatus::Completed);
        assert_eq!(mock.requests().len(), expected_requests);
    }
    let requests = mock.requests();
    let comparable = |index: usize| {
        let body = requests[index].body_json();
        responses::strip_response_item_ids_from_json(responses::strip_metadata_from_json(json!({
            "input": body["input"],
            "instructions": body["instructions"],
            "tools": body["tools"],
        })))
    };
    assert_eq!(comparable(1), comparable(4));
    assert!(requests[1].body_contains_text("Retain this skill metadata"));
    assert!(requests[2].body_contains_text("Remember the original context."));
    assert!(requests[3].body_contains_text("Remember the original context."));
    assert!(requests[5].body_contains_text(COMPACT_PROMPT));
    assert!(requests[6].body_contains_text("Compacted parent context."));
    Ok(())
}

/// Predictions preserve history on context-limit failures and reject model-requested resets.
#[test_case(false; "context limit")]
#[test_case(true; "context reset")]
#[tokio::test]
async fn prediction_context_failure_does_not_compact(reset_context: bool) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let mut mock_responses = vec![
        responses::sse(vec![responses::ev_completed_with_tokens(
            "seed", /*total_tokens*/ 330_000,
        )]),
        if reset_context {
            responses::sse(vec![
                responses::ev_function_call("reset", "new_context", "{}"),
                responses::ev_completed("prediction"),
            ])
        } else {
            responses::sse_failed(
                "prediction",
                "context_length_exceeded",
                "Context limit exceeded",
            )
        },
    ];
    if reset_context {
        mock_responses.push(responses::sse(vec![
            responses::ev_assistant_message("answer", "Prediction without resetting context."),
            responses::ev_completed("answer"),
        ]));
    }
    let mock = responses::mount_sse_sequence(&server, mock_responses).await;
    let codex_home = TempDir::new()?;
    compaction_config(&server.uri(), /*auto_compact_limit*/ 200_000)
        .with_root_config("model_post_turn_compact_threshold_percent = 0")
        .with_features(&BTreeMap::from([(Feature::TokenBudget, reset_context)]))
        .write(codex_home.path())?;
    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build_initialized()
        .await?;
    let parent = mcp.start_thread(ThreadStartParams::default()).await?;
    send_turn_and_wait(&mut mcp, &parent.thread.id, "Seed").await?;
    let fork_id = mcp
        .send_thread_fork_request(ThreadForkParams {
            thread_id: parent.thread.id,
            experimental_prediction_mode: true,
            ephemeral: true,
            exclude_turns: true,
            ..Default::default()
        })
        .await?;
    let child: ThreadForkResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(fork_id)).await??;
    let completed = mcp
        .start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: child.thread.id,
            input: vec![V2UserInput::Text {
                text: "Predict".into(),
                text_elements: vec![],
            }],
            ..Default::default()
        })
        .await?;
    let requests = mock.requests();
    if reset_context {
        assert_eq!(completed.turn.status, TurnStatus::Completed);
        assert_eq!(requests.len(), 3);
        assert!(requests[2].body_contains_text("Context resets are disabled for this thread."));
        assert!(requests[2].body_contains_text("Seed"));
    } else {
        assert_eq!(completed.turn.status, TurnStatus::Failed);
        let error = completed.turn.error.expect("prediction should fail");
        assert_eq!(
            error.codex_error_info,
            Some(CodexErrorInfo::ContextWindowExceeded)
        );
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[1]
                .message_input_texts("user")
                .last()
                .map(String::as_str),
            Some("Predict")
        );
    }
    Ok(())
}

#[test_case(CompactionRoute::Local; "local")]
#[test_case(CompactionRoute::Remote; "streamed remote")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_context_reset_emits_started_and_completed_items(
    route: CompactionRoute,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let sse1 = responses::sse(vec![
        responses::ev_assistant_message("m1", "FIRST_REPLY"),
        responses::ev_completed_with_tokens("r1", /*total_tokens*/ 70_000),
    ]);
    let sse2 = responses::sse(vec![
        responses::ev_assistant_message("m2", "SECOND_REPLY"),
        responses::ev_completed_with_tokens("r2", /*total_tokens*/ 330_000),
    ]);
    let sse3 = responses::sse(vec![
        responses::ev_assistant_message("m3", "FINAL_REPLY"),
        responses::ev_completed_with_tokens("r3", /*total_tokens*/ 120),
    ]);
    let requests = responses::mount_sse_sequence(&server, vec![sse1, sse2, sse3]).await;

    let codex_home = TempDir::new()?;
    let mut config = compaction_config(&server.uri(), /*auto_compact_limit*/ 200_000)
        .with_root_config("model_context_window = 250000");
    if let CompactionRoute::Remote = route {
        config = config
            .with_provider_name("OpenAI")
            .with_provider_config("requires_openai_auth = true");
        write_chatgpt_auth(
            codex_home.path(),
            ChatGptAuthFixture::new("access-chatgpt").plan_type("pro"),
            AuthCredentialsStoreMode::File,
        )?;
    }
    config.write(codex_home.path())?;

    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .with_env_overrides(&[("OPENAI_API_KEY", None)])
        .build_initialized_with_timeout(DEFAULT_READ_TIMEOUT)
        .await?;

    let thread_id = start_thread(&mut mcp).await?;
    for message in ["first", "second", "third"] {
        send_turn_and_wait(&mut mcp, &thread_id, message).await?;
    }

    let started = wait_for_context_compaction_started(&mut mcp).await?;
    let completed = wait_for_context_compaction_completed(&mut mcp).await?;

    let ThreadItemPayload::ContextCompaction {
        id: started_id,
        context_tokens: None,
        context_window: None,
        summary_free: true,
        summary: None,
        ..
    } = started.item.payload
    else {
        unreachable!("started item should be a summary-free reset");
    };
    let ThreadItemPayload::ContextCompaction {
        id: completed_id,
        context_tokens: Some(330_000),
        context_window: Some(237_500),
        summary_free: true,
        summary: None,
        ..
    } = completed.item.payload
    else {
        unreachable!("completed item should be a summary-free reset");
    };

    assert_eq!(started.thread_id, thread_id);
    assert_eq!(completed.thread_id, thread_id);
    assert_eq!(started_id, completed_id);
    let requests = requests.requests();
    assert_eq!(requests.len(), 3);
    let continuation = &requests[2];
    assert_eq!(continuation.path(), "/v1/responses");
    assert!(continuation.body_contains_text("third"));
    assert!(!continuation.body_contains_text("FIRST_REPLY"));
    assert!(!continuation.body_contains_text(COMPACT_PROMPT));
    assert!(continuation.inputs_of_type("compaction_trigger").is_empty());
    assert!(continuation.inputs_of_type("compaction").is_empty());

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn thread_compact_start_triggers_compaction_and_returns_empty_response() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let seed = responses::sse(vec![
        responses::ev_assistant_message("seed", "FIRST_REPLY"),
        responses::ev_completed_with_tokens("seed", /*total_tokens*/ 120),
    ]);
    let mut completed = responses::ev_completed_with_tokens("r1", /*total_tokens*/ 200);
    completed["response"]["usage_metadata"] = serde_json::json!({ "amount": "0.125" });
    completed["response"]["usage"]["extra"] = serde_json::json!({ "label": "example" });
    let expected_metadata = completed["response"]["usage"].clone();
    let sse = responses::sse(vec![
        responses::ev_assistant_message("m1", "MANUAL_COMPACT_SUMMARY"),
        completed,
    ]);
    let followup = responses::sse(vec![
        responses::ev_assistant_message("followup", "FINAL_REPLY"),
        responses::ev_completed_with_tokens("followup", /*total_tokens*/ 120),
    ]);
    let _responses = responses::mount_sse_sequence(&server, vec![seed, sse, followup]).await;

    let codex_home = TempDir::new()?;
    let initial_cwd = TempDir::new()?;
    let updated_cwd = TempDir::new()?;
    let extra_root = TempDir::new()?;
    let updated_roots = vec![updated_cwd.path().abs(), extra_root.path().abs()];
    compaction_config(&server.uri(), /*auto_compact_limit*/ 1_000_000).write(codex_home.path())?;

    // Top-level cwd restoration uses host-native paths, not a foreign executor's paths.
    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .without_auto_env()
        .build_initialized_with_timeout(DEFAULT_READ_TIMEOUT)
        .await?;

    let thread_req = mcp
        .send_thread_start_request(ThreadStartParams {
            model: Some("mock-model".to_string()),
            cwd: Some(initial_cwd.path().to_string_lossy().into_owned()),
            history_mode: Some(ThreadHistoryMode::Paginated),
            experimental_raw_events: true,
            ..Default::default()
        })
        .await?;
    let ThreadStartResponse { thread, .. } =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(thread_req)).await??;
    let thread_id = thread.id;
    timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread_id.clone(),
            cwd: Some(updated_cwd.path().to_path_buf()),
            runtime_workspace_roots: Some(updated_roots.clone()),
            input: vec![V2UserInput::Text {
                text: "seed history".to_string(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        }),
    )
    .await??;
    mcp.clear_message_buffer();

    let compact_id = mcp
        .send_thread_compact_start_request(ThreadCompactStartParams {
            mode: None,
            context_reset_request_id: None,
            reload: None,
            thread_id: thread_id.clone(),
        })
        .await?;
    let _: ThreadCompactStartResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(compact_id)).await??;

    let started = wait_for_context_compaction_started(&mut mcp).await?;
    let raw_completed: RawResponseCompletedNotification = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("rawResponse/completed"),
    )
    .await??;
    let completed = wait_for_context_compaction_completed(&mut mcp).await?;
    wait_for_turn_completed(&mut mcp, &started.turn_id).await?;

    let ThreadItemPayload::ContextCompaction { id: started_id, .. } = started.item.payload else {
        unreachable!("started item should be context compaction");
    };
    let ThreadItemPayload::ContextCompaction {
        id: completed_id, ..
    } = completed.item.payload
    else {
        unreachable!("completed item should be context compaction");
    };

    assert_eq!(started.thread_id, thread_id);
    assert_eq!(completed.thread_id, thread_id);
    assert_eq!(started_id, completed_id);
    assert!(raw_completed.request_duration_ms.is_some_and(|ms| ms > 0));
    assert_eq!(
        raw_completed,
        RawResponseCompletedNotification {
            request_duration_ms: raw_completed.request_duration_ms,
            model: Some("mock-model".to_string()),
            service_tier: None,
            openai_endpoint: false,
            thread_id: thread_id.clone(),
            turn_id: started.turn_id,
            response_id: "r1".to_string(),
            usage_metadata: Some(ResponseUsageMetadata {
                amount: Some("0.125".to_string()),
                metadata: Some(expected_metadata),
            }),
            usage: Some(TokenUsageBreakdown {
                total_tokens: 200,
                input_tokens: 200,
                cached_input_tokens: 0,
                cache_write_input_tokens: 0,
                output_tokens: 0,
                reasoning_output_tokens: 0,
            }),
        }
    );

    for _ in 0..2 {
        let read = mcp
            .send_request("featureUse/read", Some(json!({"threads": [&thread_id]})))
            .await?;
        let counts: FeatureUseReadResponse = mcp.read_response(read).await?;
        assert_eq!(
            counts.threads[&thread_id],
            FeatureUseCounts {
                compactions: 1,
                ..Default::default()
            }
        );
    }

    // A completed turn after compaction permits bounded replay. Neither this turn nor
    // resume resends settings, so restoring the updated cwd and roots depends on the
    // checkpoint; startup metadata does not contain the extra root.
    send_turn_and_wait(&mut mcp, &thread_id, "continue").await?;
    timeout(DEFAULT_READ_TIMEOUT, mcp.shutdown_gracefully()).await??;

    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .without_auto_env()
        .build_initialized_with_timeout(DEFAULT_READ_TIMEOUT)
        .await?;
    let resume_id = mcp
        .send_thread_resume_request(ThreadResumeParams {
            thread_id,
            exclude_turns: true,
            ..Default::default()
        })
        .await?;
    let ThreadResumeResponse {
        cwd,
        runtime_workspace_roots,
        ..
    } = timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(resume_id)).await??;
    assert_eq!(
        (cwd.as_path(), runtime_workspace_roots),
        (
            updated_cwd.path(),
            LegacyAppPathString::from_abs_paths(&updated_roots)
        )
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn thread_compact_start_rejects_invalid_thread_id() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let codex_home = TempDir::new()?;
    compaction_config(&server.uri(), AUTO_COMPACT_LIMIT).write(codex_home.path())?;

    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build_initialized_with_timeout(DEFAULT_READ_TIMEOUT)
        .await?;

    let request_id = mcp
        .send_thread_compact_start_request(ThreadCompactStartParams {
            mode: None,
            context_reset_request_id: None,
            reload: None,
            thread_id: "not-a-thread-id".to_string(),
        })
        .await?;
    let error: JSONRPCError = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_stream_until_error_message(RequestId::Integer(request_id)),
    )
    .await??;

    assert_eq!(error.error.code, INVALID_REQUEST_ERROR_CODE);
    assert!(error.error.message.contains("invalid thread id"));

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn thread_compact_start_rejects_unknown_thread_id() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = responses::start_mock_server().await;
    let codex_home = TempDir::new()?;
    compaction_config(&server.uri(), AUTO_COMPACT_LIMIT).write(codex_home.path())?;

    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build_initialized_with_timeout(DEFAULT_READ_TIMEOUT)
        .await?;

    let request_id = mcp
        .send_thread_compact_start_request(ThreadCompactStartParams {
            mode: None,
            context_reset_request_id: None,
            reload: None,
            thread_id: "67e55044-10b1-426f-9247-bb680e5fe0c8".to_string(),
        })
        .await?;
    let error: JSONRPCError = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_stream_until_error_message(RequestId::Integer(request_id)),
    )
    .await??;

    assert_eq!(error.error.code, INVALID_REQUEST_ERROR_CODE);
    assert!(error.error.message.contains("thread not found"));

    Ok(())
}

async fn start_thread(mcp: &mut TestAppServer) -> Result<String> {
    let thread_id = mcp
        .send_thread_start_request_with_auto_env(ThreadStartParams {
            model: Some("mock-model".to_string()),
            ..Default::default()
        })
        .await?;
    let ThreadStartResponse { thread, .. } =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(thread_id)).await??;
    Ok(thread.id)
}

async fn send_turn_and_wait(
    mcp: &mut TestAppServer,
    thread_id: &str,
    text: &str,
) -> Result<String> {
    let turn_id = mcp
        .send_turn_start_request(TurnStartParams {
            thread_id: thread_id.to_string(),
            client_user_message_id: None,
            input: vec![V2UserInput::Text {
                text: text.to_string(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        })
        .await?;
    let TurnStartResponse { turn } =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(turn_id)).await??;
    wait_for_turn_completed(mcp, &turn.id).await?;
    Ok(turn.id)
}

async fn wait_for_turn_completed(mcp: &mut TestAppServer, turn_id: &str) -> Result<()> {
    loop {
        let completed: TurnCompletedNotification = timeout(
            DEFAULT_READ_TIMEOUT,
            mcp.read_notification("turn/completed"),
        )
        .await??;
        if completed.turn.id == turn_id {
            return Ok(());
        }
    }
}

async fn wait_for_context_compaction_started(
    mcp: &mut TestAppServer,
) -> Result<ItemStartedNotification> {
    loop {
        let started: ItemStartedNotification =
            timeout(DEFAULT_READ_TIMEOUT, mcp.read_notification("item/started")).await??;
        if let ThreadItemPayload::ContextCompaction { .. } = started.item.payload {
            return Ok(started);
        }
    }
}

async fn wait_for_context_compaction_completed(
    mcp: &mut TestAppServer,
) -> Result<ItemCompletedNotification> {
    loop {
        let completed: ItemCompletedNotification = timeout(
            DEFAULT_READ_TIMEOUT,
            mcp.read_notification("item/completed"),
        )
        .await??;
        if let ThreadItemPayload::ContextCompaction { .. } = completed.item.payload {
            return Ok(completed);
        }
    }
}

fn compaction_config(server_uri: &str, auto_compact_limit: i64) -> MockResponsesConfig {
    MockResponsesConfig::new(server_uri)
        .with_root_config(&format!(
            "compact_prompt = \"{COMPACT_PROMPT}\"\nmodel_auto_compact_token_limit = {auto_compact_limit}"
        ))
        .with_provider_config("supports_websockets = false")
}

#[tokio::test]
async fn new_context_and_child_preload_acquire_retained_edit_bytes() -> Result<()> {
    use codex_change_history::ChangeHistoryStore;
    use codex_change_history::ChangeMetadata;
    use codex_change_history::ChangeScope;
    use codex_change_history::ChangeSourceKind;
    use codex_change_history::CoverageStatus;
    use codex_change_history::FileSnapshot;
    use codex_change_history::PendingFileChange;
    use codex_protocol::ThreadId;

    core_test_support::skip_if_remote!(Ok(()), "seeds the app-server host change store");
    skip_if_no_network!(Ok(()));
    let provider = responses::start_mock_server().await;
    let home = TempDir::new()?;
    let workspace = TempDir::new()?;
    compaction_config(&provider.uri(), 1_000_000)
        .with_model("gpt-5.4")
        .with_sandbox_mode("danger-full-access")
        .enable_feature(Feature::CodeModeOnly)
        .enable_feature(Feature::TokenBudget)
        .enable_feature(Feature::MultiAgentV2)
        .write(home.path())?;
    let seed = responses::mount_sse_once(
        &provider,
        responses::sse(vec![
            responses::ev_assistant_message("seed", "Ready."),
            responses::ev_completed("seed"),
        ]),
    )
    .await;
    let mut server = TestAppServer::builder()
        .with_codex_home(home.path())
        .without_auto_env()
        .build_initialized()
        .await?;
    let request = server
        .send_thread_start_request(ThreadStartParams {
            cwd: Some(workspace.path().display().to_string()),
            ..Default::default()
        })
        .await?;
    let thread: codex_app_server_protocol::ThreadStartResponse =
        server.read_response(request).await?;
    let id = thread.thread.id;
    let turn_id = send_turn_and_wait(&mut server, &id, "Start the session.").await?;
    assert_eq!(seed.requests().len(), 1);

    // A retained edit has retained bytes even when the workspace has moved on.
    let file = workspace.path().join("captured.txt");
    std::fs::write(&file, "unrelated live bytes")?;
    let capture_dir = codex_protocol::shell_environment::change_history_path(
        home.path(),
        ThreadId::from_string(&id)?.into(),
    );
    let store = ChangeHistoryStore::open(capture_dir)?;
    let record = store.record_change(
        ChangeMetadata {
            thread_id: id.clone(),
            session_id: id.clone(),
            turn_id,
            call_id: "retained-edit".into(),
            author: None,
            source_kind: ChangeSourceKind::MchangesApply,
            workspace_root: workspace.path().to_path_buf(),
            created_at: 1,
            exit_code: Some(0),
            summary: None,
        },
        vec![PendingFileChange {
            rel_path: "captured.txt".into(),
            abs_path: file,
            moved_from: None,
            before: FileSnapshot::Missing,
            after: FileSnapshot::Present(b"immutable reset bytes\n".to_vec()),
            coverage: CoverageStatus::Complete,
            scope: ChangeScope::Workspace,
        }],
    )?;
    let source = format!("mchanges:{}", record.id);
    let reset = json!({"reload": {"sources": [&source]}}).to_string();
    let mock = responses::mount_sse_sequence(
        &provider,
        vec![
            responses::sse(vec![
                responses::ev_function_call("reset", "new_context", &reset),
                responses::ev_completed("reset"),
            ]),
            responses::sse(vec![
                responses::ev_assistant_message("done", "Reloaded."),
                responses::ev_completed("done"),
            ]),
        ],
    )
    .await;
    send_turn_and_wait(&mut server, &id, "Reload the captured edit.").await?;
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].body_contains_text("+immutable reset bytes"));
    assert!(!requests[1].body_contains_text("unrelated live bytes"));
    let spawn_args = json!({
        "task_name": "review",
        "message": "Review the edit.",
        "fork_turns": "none",
        "preload": {"sources": [source]},
    });
    let spawn = format!(
        "await tools.collaboration__spawn_agent({spawn_args}); text(await tools.collaboration__wait_agent({{}}));",
    );
    responses::mount_sse_once_match(
        &provider,
        wiremock::matchers::header("thread-id", id.as_str()),
        responses::sse(vec![
            responses::ev_custom_tool_call("spawn", "exec", &spawn),
            responses::ev_completed("spawn"),
        ]),
    )
    .await;
    let root = id.clone();
    let child = responses::mount_sse_once_match(
        &provider,
        move |request: &wiremock::Request| {
            request
                .headers
                .get("thread-id")
                .is_some_and(|id| id != root.as_str())
        },
        responses::sse(vec![
            responses::ev_assistant_message("review", "Reviewed."),
            responses::ev_completed("review"),
        ]),
    )
    .await;
    responses::mount_sse_once_match(
        &provider,
        wiremock::matchers::header("thread-id", id.as_str()),
        responses::sse(vec![
            responses::ev_assistant_message("finish", "Done."),
            responses::ev_completed("finish"),
        ]),
    )
    .await;
    send_turn_and_wait(&mut server, &id, "Delegate a review.").await?;
    let child_request = child.single_request();
    assert!(child_request.body_contains_text("+immutable reset bytes"));
    assert!(!child_request.body_contains_text("unrelated live bytes"));
    let snapshots = feature_snapshots(&home)?;
    assert!(snapshots.iter().all(|s| s["session"] == id));
    let children: Vec<_> = snapshots.iter().filter(|s| s["thread"] != id).collect();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0]["outcome"], "completed");
    let spawn = snapshots
        .iter()
        .find(|s| s["native"]["spawns"] == 1)
        .expect("spawn turn");
    assert_eq!(spawn["native"]["spawnPreloads"], 1);
    assert_eq!(spawn["turn"]["counts"]["exec"], 1);
    Ok(())
}

#[tokio::test]
async fn self_reset_feature_facts_are_native_and_read_only() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let home = TempDir::new()?;
    let source = home.path().join("reload.txt");
    std::fs::write(&source, "native reset preload marker")?;
    let mut answer = responses::ev_completed_with_tokens("answer", 200);
    answer["response"]["usage"]["input_tokens_details"] = json!({"cached_tokens":0});
    let mock = responses::mount_sse_sequence(
        &server,
        vec![
            responses::sse(vec![
                responses::ev_function_call(
                    "reset",
                    "new_context",
                    &json!({
                        "reload": {"sources": [format!("@{}", source.display())]}
                    })
                    .to_string(),
                ),
                responses::ev_completed_with_tokens("reset", 100),
            ]),
            responses::sse(vec![
                responses::ev_assistant_message("answer", "reset complete"),
                answer,
            ]),
        ],
    )
    .await;
    compaction_config(&server.uri(), 1_000_000)
        .enable_feature(Feature::TokenBudget)
        .write(home.path())?;
    let mut app_server = TestAppServer::builder()
        .with_codex_home(home.path())
        .build_initialized()
        .await?;
    let thread = app_server
        .start_thread(ThreadStartParams::default())
        .await?
        .thread
        .id;
    send_turn_and_wait(&mut app_server, &thread, "Reset and reload").await?;
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].body_contains_text("native reset preload marker"));
    let expected = FeatureUseCounts {
        compactions: 1,
        self_compactions: 1,
        self_compactions_completed: 1,
        compaction_preloads: 1,
        ..Default::default()
    };
    for _ in 0..2 {
        let read = app_server
            .send_request("featureUse/read", Some(json!({"threads": [&thread]})))
            .await?;
        let counts: FeatureUseReadResponse = app_server.read_response(read).await?;
        assert_eq!(counts.threads[&thread], expected);
    }
    let snapshots = feature_snapshots(&home)?;
    assert_eq!(snapshots.len(), 1);
    let snapshot = &snapshots[0];
    assert_eq!(snapshot["thread"], thread);
    assert_eq!(snapshot["session"], thread);
    assert_eq!(snapshot["native"], serde_json::to_value(expected)?);
    assert_eq!(snapshot["turn"]["counts"]["reloadSourcesLoaded"], 1);
    let usage = &snapshot["turn"]["models"]["mock-model"];
    assert_eq!(usage["requests"], 2);
    assert_eq!(usage["input"], 300);
    assert_eq!(usage["cache_reports"], 1);
    assert_eq!(usage["cache_input"], 200);
    assert_eq!(usage["cached"], 0);
    Ok(())
}

#[tokio::test]
async fn feature_invocations_reach_launch_and_turn_once() -> Result<()> {
    core_test_support::skip_if_remote!(Ok(()), "local shell helper receipts");
    skip_if_no_network!(Ok(()));
    let provider = responses::start_mock_server().await;
    let home = TempDir::new()?;
    let workspace = TempDir::new()?;
    compaction_config(&provider.uri(), 1_000_000)
        .with_model("gpt-5.4")
        .with_sandbox_mode("danger-full-access")
        .enable_feature(Feature::CodeModeOnly)
        .write(home.path())?;
    let script = r#"
        const result = await tools.exec_command({cmd:
          "echo mcat; false && mcat; for i in 1 2; do mcat --help; done; mfinspect --help; msymbol --help; mchanges --help; mrun -n 1 -- echo ok"});
        text(result.exit_code);
        const print = text;
        for (let i=0; i<2; i++) print(utils.replaceText("abc","a","z"));
        await tools.title({title:"private marker"});
        ui`<Row><Badge>A</Badge><Badge>B</Badge></Row>`;
        cd(".");
    "#;
    let mock = responses::mount_sse_sequence(
        &provider,
        vec![
            responses::sse(vec![
                responses::ev_custom_tool_call("script", "exec", script),
                responses::ev_completed("script"),
            ]),
            responses::sse(vec![
                responses::ev_custom_tool_call(
                    "repair",
                    "exec",
                    "// @exec: {\"recover\":\"missing\"}\n@@\n-a\n+b",
                ),
                responses::ev_completed("repair"),
            ]),
            responses::sse(vec![
                responses::ev_assistant_message(
                    "done",
                    "```mekugi-ui\n<Stack><Badge>C</Badge></Stack>\n```",
                ),
                responses::ev_completed("done"),
            ]),
        ],
    )
    .await;
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        .build_initialized()
        .await?;
    let id = app
        .start_thread(ThreadStartParams {
            cwd: Some(workspace.path().display().to_string()),
            ..Default::default()
        })
        .await?
        .thread
        .id;
    send_turn_and_wait(&mut app, &id, "Count actual invocations").await?;
    assert_eq!(mock.requests().len(), 3);
    let expected = BTreeMap::from([
        ("helper.mcat".to_string(), 2),
        ("helper.mrun".into(), 1),
        ("helper.mchanges".into(), 1),
        ("helper.msymbol".into(), 1),
        ("helper.mfinspect".into(), 1),
        ("js.utils.replaceText".into(), 2),
        ("js.ui".into(), 1),
        ("tool.cd".into(), 1),
        ("tool.title".into(), 1),
        ("tool.repair".into(), 1),
        ("ui.Row".into(), 1),
        ("ui.Stack".into(), 1),
        ("ui.Badge".into(), 3),
    ]);
    for _ in 0..2 {
        let read = app
            .send_request("featureUse/read", Some(json!({"threads": [&id]})))
            .await?;
        let counts: FeatureUseReadResponse = app.read_response(read).await?;
        assert_eq!(counts.threads[&id].invocations, expected);
    }
    let snapshots = feature_snapshots(&home)?;
    assert_eq!(snapshots.len(), 1);
    for (key, n) in expected {
        assert_eq!(snapshots[0]["turn"]["counts"][&key], n, "{key}");
    }
    Ok(())
}

fn feature_snapshots(home: &TempDir) -> Result<Vec<serde_json::Value>> {
    let mut snapshots = Vec::new();
    for day in std::fs::read_dir(home.path().join("feature-use/v1"))? {
        for file in std::fs::read_dir(day?.path())? {
            let data = std::fs::read_to_string(file?.path())?;
            assert!(!data.contains("marker"));
            assert!(!data.contains("reload.txt"));
            assert!(!data.contains("Reset and reload"));
            snapshots.push(serde_json::from_str::<serde_json::Value>(&data)?);
        }
    }
    Ok(snapshots)
}

#[tokio::test]
async fn manual_reset_reloads_sources_and_settles_the_request() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let home = TempDir::new()?;
    let workspace = TempDir::new()?;
    let source = workspace.path().join("selected.txt");
    std::fs::write(
        &source,
        "selected reload marker $SESSION_TMP/skill-authority/check.rs $reload-helper\nnot selected",
    )?;
    let skill_dir = home.path().join("skills/reload-helper");
    std::fs::create_dir_all(&skill_dir)?;
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: reload-helper\ndescription: Reload helper.\n---\n\nnested skill marker",
    )?;
    let mock = responses::mount_sse_sequence(
        &server,
        vec![
            responses::sse(vec![
                // Recent user text survives reset. The assistant reply must be discarded.
                responses::ev_assistant_message("m1", "discarded seed marker"),
                responses::ev_completed_with_tokens("seed", 171_300),
            ]),
            responses::sse(vec![responses::ev_completed_with_tokens("restored", 321)]),
            responses::sse(vec![responses::ev_completed_with_tokens("fresh", 42)]),
        ],
    )
    .await;
    compaction_config(&server.uri(), 1_000_000)
        .with_root_config("model_context_window = 250000")
        .enable_feature(Feature::TokenBudget)
        .write(home.path())?;
    let isolated_home = home.path().to_string_lossy();
    let builder = || {
        TestAppServer::builder()
            .with_codex_home(home.path())
            .with_env_overrides(&[
                ("HOME", Some(isolated_home.as_ref())),
                ("USERPROFILE", Some(isolated_home.as_ref())),
            ])
            .without_auto_env()
    };
    let mut mcp = builder().build_initialized().await?;
    let id = mcp
        .send_thread_start_request(ThreadStartParams {
            cwd: Some(workspace.path().display().to_string()),
            ..Default::default()
        })
        .await?;
    let ThreadStartResponse { thread, .. } =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
    let thread_id = thread.id;
    send_turn_and_wait(&mut mcp, &thread_id, "seed history").await?;
    mcp.clear_message_buffer();

    let id = mcp
        .send_request(
            "thread/compact/start",
            Some(json!({
                "threadId": thread_id,
                "contextResetRequestId": "reload-request",
                "reload": {"sources": ["@selected.txt#L1-L1", "@missing.txt#L1-L1"]},
            })),
        )
        .await?;
    let _: ThreadCompactStartResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
    let accepted: ContextReset = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("thread/contextReset"),
    )
    .await??;
    let completed = wait_for_context_compaction_completed(&mut mcp).await?;
    assert_eq!(
        accepted,
        ContextReset {
            thread_id: thread_id.clone(),
            turn_id: completed.turn_id.clone(),
            request_id: "reload-request".to_string(),
            status: ContextResetStatus::Accepted,
            diagnostic: None,
        }
    );
    let ThreadItemPayload::ContextCompaction {
        summary_free: true,
        summary: None,
        source_acquisition: Some(acquisition),
        context_tokens: Some(171_300),
        context_window: Some(237_500),
        ..
    } = &completed.item.payload
    else {
        anyhow::bail!("missing native reload receipt");
    };
    assert_eq!(acquisition.purpose, "reload");
    assert_eq!(
        acquisition
            .sources
            .iter()
            .map(|source| (source.reference.as_str(), source.success))
            .collect::<Vec<_>>(),
        vec![
            ("@selected.txt#L1-L1", true),
            ("@missing.txt#L1-L1", false),
            ("$reload-helper", true)
        ]
    );
    let settled: ContextReset = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("thread/contextReset"),
    )
    .await??;
    assert_eq!(
        settled,
        ContextReset {
            status: ContextResetStatus::Completed,
            ..accepted
        }
    );
    wait_for_turn_completed(&mut mcp, &completed.turn_id).await?;
    assert_eq!(
        mock.requests().len(),
        1,
        "summary-free reset called the provider"
    );
    timeout(DEFAULT_READ_TIMEOUT, mcp.shutdown_gracefully()).await??;

    std::fs::write(&source, "fresh reload marker")?;
    let mut mcp = builder().build_initialized().await?;
    let id = mcp
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: thread_id.clone(),
            ..Default::default()
        })
        .await?;
    let resumed: ThreadResumeResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
    let retained = resumed
        .thread
        .turns
        .iter()
        .flat_map(|turn| &turn.items)
        .find(|item| item.id() == completed.item.id());
    assert_eq!(retained, Some(&completed.item));
    send_turn_and_wait(&mut mcp, &thread_id, "continue after resume").await?;

    let id = mcp
        .send_thread_compact_start_request(ThreadCompactStartParams {
            mode: None,
            context_reset_request_id: None,
            reload: None,
            thread_id: thread_id.clone(),
        })
        .await?;
    let _: ThreadCompactStartResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
    let later = wait_for_context_compaction_completed(&mut mcp).await?;
    assert!(matches!(
        later.item.payload,
        ThreadItemPayload::ContextCompaction {
            context_tokens: Some(321),
            context_window: Some(237_500),
            ..
        }
    ));
    wait_for_turn_completed(&mut mcp, &later.turn_id).await?;
    send_turn_and_wait(&mut mcp, &thread_id, "continue after later reset").await?;

    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[1].body_contains_text("selected reload marker"));
    assert!(requests[1].body_contains_text("nested skill marker"));
    assert!(!requests[1].body_contains_text("not selected"));
    assert!(!requests[1].body_contains_text("discarded seed marker"));
    assert!(!requests[1].body_contains_text("fresh reload marker"));
    assert!(requests[2].body_contains_text("fresh reload marker"));
    assert!(!requests[2].body_contains_text("selected reload marker"));
    Ok(())
}

#[test_case(None; "direct")]
#[test_case(Some(ThreadCompactMode::Queue); "queued")]
#[tokio::test]
async fn manual_reset_failure_is_retained(mode: Option<ThreadCompactMode>) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let home = TempDir::new()?;
    let mut seed = responses::ev_completed_with_tokens("seed", /*total_tokens*/ 120);
    seed["response"]["usage"]["codex_rollout_budget_units"] = json!(10.0);
    responses::mount_response_once(&server, responses::sse_response(responses::sse(vec![seed])))
        .await;
    compaction_config(&server.uri(), 1_000_000)
        .with_extra_config(
            r#"
[features.rollout_budget]
enabled = true
limit_budget = 1.0
reminder_at_context_start = false
reminder_at_remaining_tokens = []
"#,
        )
        .write(home.path())?;
    let mut mcp = TestAppServer::builder()
        .with_codex_home(home.path())
        .build_initialized()
        .await?;
    let thread_id = start_thread(&mut mcp).await?;
    send_turn_and_wait(&mut mcp, &thread_id, "exhaust the test rollout budget").await?;
    let seed_error: ErrorNotification =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_notification("error")).await??;
    assert_eq!(
        seed_error.error.codex_error_info,
        Some(CodexErrorInfo::SessionBudgetExceeded)
    );
    mcp.clear_message_buffer();

    let id = mcp
        .send_thread_compact_start_request(ThreadCompactStartParams {
            mode,
            context_reset_request_id: Some("failed-reset".to_string()),
            reload: None,
            thread_id: thread_id.clone(),
        })
        .await?;
    let _: ThreadCompactStartResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
    let accepted: ContextReset = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("thread/contextReset"),
    )
    .await??;
    assert_eq!(accepted.status, ContextResetStatus::Accepted);
    assert_eq!(accepted.request_id, "failed-reset");
    let outcome =
        expect_failed_reset(&mut mcp, accepted, CodexErrorInfo::SessionBudgetExceeded).await?;
    assert_retained_reset_outcome(mcp, home.path(), &outcome).await
}

#[tokio::test]
async fn manual_reset_reload_failure_is_retained() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let home = TempDir::new()?;
    responses::mount_response_once(
        &server,
        responses::sse_response(responses::sse(vec![responses::ev_completed("seed")])),
    )
    .await;
    compaction_config(&server.uri(), 1_000_000).write(home.path())?;
    let mut mcp = TestAppServer::builder()
        .with_codex_home(home.path())
        .build_initialized()
        .await?;
    // An explicit empty selection lets reset start, but a file reload needs an environment.
    let id = mcp
        .send_thread_start_request(ThreadStartParams {
            model: Some("mock-model".to_string()),
            environments: Some(Vec::new()),
            ..Default::default()
        })
        .await?;
    let ThreadStartResponse { thread, .. } =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
    let thread_id = thread.id;
    send_turn_and_wait(&mut mcp, &thread_id, "seed retained history").await?;
    mcp.clear_message_buffer();

    let id = mcp
        .send_thread_compact_start_request(ThreadCompactStartParams {
            mode: None,
            context_reset_request_id: Some("failed-reload".to_string()),
            reload: Some(ReloadSelection {
                sources: vec!["@selected.txt".to_string()],
            }),
            thread_id,
        })
        .await?;
    let _: ThreadCompactStartResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
    let accepted: ContextReset = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("thread/contextReset"),
    )
    .await??;
    assert_eq!(accepted.status, ContextResetStatus::Accepted);
    assert_eq!(accepted.request_id, "failed-reload");
    let started = wait_for_context_compaction_started(&mut mcp).await?;
    assert_eq!(started.turn_id, accepted.turn_id);
    assert!(matches!(
        started.item.payload,
        ThreadItemPayload::ContextCompaction {
            summary_free: true,
            ..
        }
    ));
    let outcome = expect_failed_reset(&mut mcp, accepted, CodexErrorInfo::Other).await?;
    assert!(matches!(
        &outcome.item.payload,
        ThreadItemPayload::ContextResetOutcome { diagnostic: Some(diagnostic), .. }
            if diagnostic.contains("No usable execution environment is available")
    ));
    assert_retained_reset_outcome(mcp, home.path(), &outcome).await
}

async fn expect_failed_reset(
    mcp: &mut TestAppServer,
    accepted: ContextReset,
    error_info: CodexErrorInfo,
) -> Result<ItemCompletedNotification> {
    let settled: ContextReset = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("thread/contextReset"),
    )
    .await??;
    let error: ErrorNotification =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_notification("error")).await??;
    assert_eq!(error.turn_id, accepted.turn_id);
    assert_eq!(error.error.codex_error_info, Some(error_info));
    assert_eq!(
        settled,
        ContextReset {
            status: ContextResetStatus::Failed,
            diagnostic: Some(error.error.message),
            ..accepted
        }
    );
    let outcome: ItemCompletedNotification = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("item/completed"),
    )
    .await??;
    assert_eq!(outcome.turn_id, settled.turn_id);
    assert_eq!(
        outcome.item.payload,
        ThreadItemPayload::ContextResetOutcome {
            id: format!("context-reset:{}", settled.turn_id),
            status: settled.status,
            diagnostic: settled.diagnostic,
        }
    );
    wait_for_turn_completed(mcp, &outcome.turn_id).await?;
    Ok(outcome)
}

#[test_case(None; "direct")]
#[test_case(Some(ThreadCompactMode::ContinueInterrupted); "composer")]
#[test_case(Some(ThreadCompactMode::Queue); "queued")]
#[tokio::test]
async fn manual_reset_cancel_settles_the_active_request(
    mode: Option<ThreadCompactMode>,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let home = TempDir::new()?;
    // Native resets never call the provider. Hold this one in its PreCompact hook
    // and wait for that hook's lifecycle notification before canceling.
    responses::mount_response_once(
        &server,
        responses::sse_response(responses::sse(vec![responses::ev_completed("seed")])),
    )
    .await;
    compaction_config(&server.uri(), 1_000_000)
        .enable_feature(Feature::CodexHooks)
        .with_extra_config(
            r#"
[[hooks.PreCompact]]
matcher = "manual"

[[hooks.PreCompact.hooks]]
type = "command"
command = "sleep 120"
"#,
        )
        .write(home.path())?;
    let mut mcp = TestAppServer::builder()
        .with_codex_home(home.path())
        .build_initialized()
        .await?;
    let id = mcp
        .send_thread_start_request_with_auto_env(ThreadStartParams {
            model: Some("mock-model".to_string()),
            config: Some([("bypass_hook_trust".to_string(), json!(true))].into()),
            ..Default::default()
        })
        .await?;
    let ThreadStartResponse { thread, .. } =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
    let thread_id = thread.id;
    send_turn_and_wait(&mut mcp, &thread_id, "seed retained history").await?;
    mcp.clear_message_buffer();
    let preceding_compact = if mode == Some(ThreadCompactMode::Queue) {
        let id = mcp
            .send_thread_compact_start_request(ThreadCompactStartParams {
                mode: None,
                context_reset_request_id: None,
                reload: None,
                thread_id: thread_id.clone(),
            })
            .await?;
        let _: ThreadCompactStartResponse =
            timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
        let hook: HookStartedNotification =
            timeout(DEFAULT_READ_TIMEOUT, mcp.read_notification("hook/started")).await??;
        assert_eq!(hook.run.event_name, HookEventName::PreCompact);
        Some(hook.turn_id.expect("preceding compact turn"))
    } else {
        None
    };
    let id = mcp
        .send_thread_compact_start_request(ThreadCompactStartParams {
            mode,
            context_reset_request_id: Some("cancel-request".to_string()),
            reload: None,
            thread_id: thread_id.clone(),
        })
        .await?;
    let _: ThreadCompactStartResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
    if let Some(turn_id) = preceding_compact {
        let id = mcp
            .send_request("thread/queue/list", Some(json!({"threadId": thread_id})))
            .await?;
        let queued: ThreadQueueListResponse =
            timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
        assert_eq!(queued.data.len(), 1);
        let id = mcp
            .send_request(
                "turn/interrupt",
                Some(json!({"threadId": thread_id, "turnId": turn_id})),
            )
            .await?;
        let _: TurnInterruptResponse =
            timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
        wait_for_turn_completed(&mut mcp, &turn_id).await?;
        let id = mcp
            .send_request("thread/queue/start", Some(json!({"threadId": thread_id})))
            .await?;
        let _: ThreadQueueStartResponse =
            timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
    }
    let accepted: ContextReset = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("thread/contextReset"),
    )
    .await??;
    let started: HookStartedNotification =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_notification("hook/started")).await??;
    assert_eq!(accepted.status, ContextResetStatus::Accepted);
    assert_eq!(accepted.request_id, "cancel-request");
    assert_eq!(started.run.event_name, HookEventName::PreCompact);
    assert_eq!(started.turn_id.as_deref(), Some(accepted.turn_id.as_str()));
    let id = mcp
        .send_request(
            "thread/compact/cancel",
            Some(json!({
                "threadId": thread_id,
                "contextResetRequestId": "cancel-request",
            })),
        )
        .await?;
    let _: ThreadCompactCancelResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(id)).await??;
    let settled: ContextReset = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("thread/contextReset"),
    )
    .await??;
    assert_eq!(
        settled,
        ContextReset {
            status: ContextResetStatus::Canceled,
            ..accepted
        }
    );
    let outcome: ItemCompletedNotification = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("item/completed"),
    )
    .await??;
    assert_eq!(outcome.turn_id, settled.turn_id);
    assert_eq!(
        outcome.item.payload,
        ThreadItemPayload::ContextResetOutcome {
            id: format!("context-reset:{}", settled.turn_id),
            status: ContextResetStatus::Canceled,
            diagnostic: None,
        }
    );
    let turn: TurnCompletedNotification = timeout(
        DEFAULT_READ_TIMEOUT,
        mcp.read_notification("turn/completed"),
    )
    .await??;
    assert_eq!(turn.turn.id, settled.turn_id);
    assert_eq!(turn.turn.status, TurnStatus::Interrupted);
    assert_retained_reset_outcome(mcp, home.path(), &outcome).await
}

async fn assert_retained_reset_outcome(
    mut mcp: TestAppServer,
    home: &std::path::Path,
    outcome: &ItemCompletedNotification,
) -> Result<()> {
    timeout(DEFAULT_READ_TIMEOUT, mcp.shutdown_gracefully()).await??;
    let mut mcp = TestAppServer::builder()
        .with_codex_home(home)
        .build_initialized()
        .await?;
    let read_id = mcp
        .send_request(
            "thread/read",
            Some(json!({"threadId": outcome.thread_id, "includeTurns": true})),
        )
        .await?;
    let retained: codex_app_server_protocol::ThreadReadResponse =
        timeout(DEFAULT_READ_TIMEOUT, mcp.read_response(read_id)).await??;
    let retained_turn = retained
        .thread
        .turns
        .iter()
        .find(|turn| turn.id == outcome.turn_id)
        .expect("retained reset turn");
    assert_eq!(
        retained_turn.items.as_slice(),
        std::slice::from_ref(&outcome.item)
    );
    Ok(())
}

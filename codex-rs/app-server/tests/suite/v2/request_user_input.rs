use anyhow::Result;
use app_test_support::MockResponsesConfig;
use app_test_support::TestAppServer;
use codex_app_server_protocol::ClientRequest;
use codex_app_server_protocol::JSONRPCMessage;
use codex_app_server_protocol::ThreadAwayModeAction;
use codex_app_server_protocol::ThreadAwayModeParams;
use codex_app_server_protocol::ThreadAwayModeResponse;
use codex_app_server_protocol::ThreadPendingQuestionsChangedNotification;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_app_server_protocol::TurnStartParams;
use codex_app_server_protocol::TurnStartResponse;
use codex_app_server_protocol::TurnSteerParams;
use codex_app_server_protocol::TurnSteerResponse;
use codex_app_server_protocol::UserInput as V2UserInput;
use core_test_support::responses;
use core_test_support::streaming_sse::StreamingSseChunk;
use core_test_support::streaming_sse::start_streaming_sse_server;
use serde_json::json;
use tokio::time::timeout;

const DEFAULT_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn away_holds_questions_until_the_user_replies() -> Result<()> {
    let codex_home = tempfile::TempDir::new()?;
    let (release_question, gate) = tokio::sync::oneshot::channel();
    let question = "Proceed with the plan?";
    let body = responses::sse(vec![
        responses::ev_response_created("ask"),
        responses::ev_custom_tool_call(
            "call1",
            "exec",
            &format!(
                "text(await tools.request_user_input_async({}))",
                json!({"questions":[{"question":question}]})
            ),
        ),
        responses::ev_completed("ask"),
    ]);
    let (server, _) = start_streaming_sse_server(vec![
        vec![StreamingSseChunk {
            gate: Some(gate),
            body,
        }],
        vec![StreamingSseChunk {
            gate: None,
            body: responses::sse(vec![
                responses::ev_response_created("done"),
                responses::ev_assistant_message("msg1", "Done"),
                responses::ev_completed("done"),
            ]),
        }],
    ])
    .await;
    MockResponsesConfig::new(server.uri())
        .with_approval_policy("on-request")
        .write(codex_home.path())?;
    let mut app = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build_initialized()
        .await?;
    let ThreadStartResponse { thread, .. } = app
        .start_thread(ThreadStartParams {
            model: Some("mock-model".to_string()),
            ..Default::default()
        })
        .await?;
    let TurnStartResponse { turn } = app
        .request(|request_id| ClientRequest::TurnStart {
            request_id,
            params: TurnStartParams {
                thread_id: thread.id.clone(),
                input: vec![V2UserInput::Text {
                    text: "Ask a question".into(),
                    text_elements: vec![],
                }],
                ..Default::default()
            },
        })
        .await?;
    timeout(DEFAULT_READ_TIMEOUT, server.wait_for_request_count(1)).await?;
    let set: ThreadAwayModeResponse = app
        .request(|request_id| ClientRequest::ThreadAwayMode {
            request_id,
            params: ThreadAwayModeParams {
                thread_id: thread.id.clone(),
                action: ThreadAwayModeAction::Toggle,
            },
        })
        .await?;
    assert!(set.state.enabled);
    assert_eq!(set.state.root_thread_id, thread.id);
    release_question.send(()).expect("the provider is waiting");

    let pending: ThreadPendingQuestionsChangedNotification = timeout(
        DEFAULT_READ_TIMEOUT,
        app.read_notification("thread/pendingQuestions/changed"),
    )
    .await??;
    assert_eq!(pending.thread_ids, vec![thread.id.clone()]);
    let question_id = timeout(DEFAULT_READ_TIMEOUT, async {
        loop {
            if let JSONRPCMessage::Notification(note) = app.read_next_message().await?
                && note.method == "item/completed"
                && note.params.as_ref().is_some_and(|params| {
                    params["item"]["delivery"] == "async"
                        && params["item"]["questions"][0]["question"] == question
                })
            {
                return Ok::<_, anyhow::Error>(
                    note.params.unwrap()["item"]["questions"][0]["id"].clone(),
                );
            }
        }
    })
    .await??;
    assert!(
        timeout(
            std::time::Duration::from_millis(300),
            server.wait_for_request_count(2)
        )
        .await
        .is_err(),
        "provider must not see a continuation while Away",
    );

    let answers = json!([{"id": question_id, "other": "Proceed now"}]);
    let reply = format!("<question_answers>{answers}</question_answers>");
    let _: TurnSteerResponse = app
        .request(|request_id| ClientRequest::TurnSteer {
            request_id,
            params: TurnSteerParams {
                thread_id: thread.id.clone(),
                expected_turn_id: turn.id.clone(),
                input: vec![V2UserInput::Text {
                    text: reply.clone(),
                    text_elements: vec![],
                }],
                ..Default::default()
            },
        })
        .await?;
    let answered: ThreadPendingQuestionsChangedNotification = timeout(
        DEFAULT_READ_TIMEOUT,
        app.read_notification("thread/pendingQuestions/changed"),
    )
    .await??;
    assert!(answered.thread_ids.is_empty());
    timeout(DEFAULT_READ_TIMEOUT, server.wait_for_request_count(2)).await?;
    let follow_up: serde_json::Value = serde_json::from_slice(&server.requests().await[1])?;
    let input = follow_up["input"].as_array().expect("provider input");
    assert!(
        input
            .iter()
            .any(|item| { item["role"] == "user" && item["content"][0]["text"] == reply })
    );
    let cleared: ThreadAwayModeResponse = app
        .request(|request_id| ClientRequest::ThreadAwayMode {
            request_id,
            params: ThreadAwayModeParams {
                thread_id: thread.id.clone(),
                action: ThreadAwayModeAction::Read,
            },
        })
        .await?;
    assert!(!cleared.state.enabled);
    assert_eq!(cleared.state.family_id, set.state.family_id);
    assert_eq!(cleared.state.revision, set.state.revision + 1);
    server.shutdown().await;
    Ok(())
}

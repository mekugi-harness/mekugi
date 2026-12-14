use anyhow::Context;
use anyhow::Result;
use app_test_support::MockResponsesConfig;
use app_test_support::TestAppServer;
use codex_app_server_protocol::BackgroundTerminalInvocation;
use codex_app_server_protocol::ClientRequest;
use codex_app_server_protocol::ThreadBackgroundTerminalsListParams;
use codex_app_server_protocol::ThreadBackgroundTerminalsListResponse;
use codex_app_server_protocol::ThreadBackgroundTerminalsTerminateParams;
use codex_app_server_protocol::ThreadBackgroundTerminalsTerminateResponse;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::TurnCompletedNotification;
use codex_app_server_protocol::TurnStartParams;
use codex_app_server_protocol::TurnStartResponse;
use codex_app_server_protocol::TurnStatus;
use codex_app_server_protocol::UserInput;
use codex_core::RolloutRecorder;
use codex_features::Feature;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::EventMsg;
use codex_rollout::InitialHistory;
use codex_rollout::RolloutItem;
use core_test_support::responses;
use core_test_support::skip_if_no_network;
use core_test_support::skip_if_wine_exec;
use core_test_support::streaming_sse::StreamingSseChunk;
use core_test_support::streaming_sse::start_streaming_sse_server;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::time::timeout;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopTiming {
    Active,
    BeforeInterrupt,
    BeforeReset,
    Idle,
}

#[test_case::test_case(StopTiming::Active; "active_turn")]
#[test_case::test_case(StopTiming::BeforeInterrupt; "before_turn_interrupt")]
#[test_case::test_case(StopTiming::BeforeReset; "before_context_reset")]
#[test_case::test_case(StopTiming::Idle; "idle_thread")]
#[tokio::test]
async fn stop_background_terminal_notifies_model_without_starting_turn(
    timing: StopTiming,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    skip_if_wine_exec!(Ok(()), "the command fixture requires a Unix shell");

    const WAIT: Duration = Duration::from_secs(15);
    let (release_response, response_gate) = oneshot::channel();
    let continuation = responses::ev_assistant_message("noted-message", "Understood.");
    let resetting = timing == StopTiming::BeforeReset;
    let mut streams = vec![
        vec![StreamingSseChunk {
            gate: None,
            body: responses::sse(vec![
                responses::ev_response_created("command"),
                responses::ev_function_call(
                    "background",
                    "exec_command",
                    &json!({"cmd": "sleep 60", "background": true}).to_string(),
                ),
                responses::ev_completed("command"),
            ]),
        }],
        vec![StreamingSseChunk {
            gate: Some(response_gate),
            body: responses::sse(vec![
                responses::ev_response_created("running"),
                if resetting {
                    responses::ev_function_call("first-reset", "new_context", "{}")
                } else {
                    responses::ev_assistant_message("running-message", "Command is running.")
                },
                responses::ev_completed("running"),
            ]),
        }],
        vec![StreamingSseChunk {
            gate: None,
            body: responses::sse(vec![
                responses::ev_response_created("noted"),
                if resetting {
                    responses::ev_function_call("second-reset", "new_context", "{}")
                } else {
                    continuation.clone()
                },
                responses::ev_completed("noted"),
            ]),
        }],
    ];
    if resetting {
        streams.push(vec![StreamingSseChunk {
            gate: None,
            body: responses::sse(vec![
                responses::ev_response_created("done"),
                continuation,
                responses::ev_completed("done"),
            ]),
        }]);
    }
    let (server, _) = start_streaming_sse_server(streams).await;
    let home = TempDir::new()?;
    MockResponsesConfig::new(server.uri())
        .with_sandbox_mode("danger-full-access")
        .enable_feature(Feature::UnifiedExec)
        .enable_feature(Feature::TokenBudget)
        .disable_feature(Feature::ShellSnapshot)
        .write(home.path())?;
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        .build_initialized()
        .await?;
    let thread = app
        .start_thread(ThreadStartParams {
            experimental_raw_events: true,
            ..Default::default()
        })
        .await?
        .thread;
    let prompt = |text: &str| TurnStartParams {
        thread_id: thread.id.clone(),
        input: vec![UserInput::Text {
            text: text.to_string(),
            text_elements: Vec::new(),
        }],
        ..Default::default()
    };
    let TurnStartResponse { turn } = app
        .request(|request_id| ClientRequest::TurnStart {
            request_id,
            params: prompt("Run a background command."),
        })
        .await?;
    // At the second request the tool has yielded and the process is still live.
    timeout(WAIT, server.wait_for_request_count(2)).await?;
    let mut release_response = Some(release_response);
    if timing == StopTiming::Idle {
        release_response
            .take()
            .context("response gate")?
            .send(())
            .map_err(|()| anyhow::anyhow!("response gate receiver dropped"))?;
        let completed: TurnCompletedNotification =
            timeout(WAIT, app.read_notification("turn/completed")).await??;
        assert_eq!(completed.turn.id, turn.id);
    }

    let list: ThreadBackgroundTerminalsListResponse = app
        .request(|request_id| ClientRequest::ThreadBackgroundTerminalsList {
            request_id,
            params: ThreadBackgroundTerminalsListParams {
                thread_id: thread.id.clone(),
                cursor: None,
                limit: None,
            },
        })
        .await?;
    let [terminal] = list.data.as_slice() else {
        panic!("expected one running process, got {list:?}");
    };
    assert_eq!(terminal.turn_id, turn.id);
    assert_eq!(terminal.item_id, "background");
    for (item_id, terminated) in [
        ("stale-item", false),
        ("background", true),
        ("background", false),
    ] {
        let result: ThreadBackgroundTerminalsTerminateResponse = app
            .request(
                |request_id| ClientRequest::ThreadBackgroundTerminalsTerminate {
                    request_id,
                    params: ThreadBackgroundTerminalsTerminateParams {
                        thread_id: thread.id.clone(),
                        process_id: terminal.process_id.clone(),
                        invocation: Some(BackgroundTerminalInvocation {
                            turn_id: turn.id.clone(),
                            item_id: item_id.to_string(),
                        }),
                    },
                },
            )
            .await?;
        assert_eq!(
            result,
            ThreadBackgroundTerminalsTerminateResponse { terminated }
        );
    }

    // Persistence is observable on disk at the stop response, even while the model
    // is still blocked on an HTTP response from before the stop.
    let notice = format!(
        "The user canceled exec session {}. Do not restart the canceled operation without a new user request.",
        terminal.process_id
    );
    timeout(
        WAIT,
        app.read_stream_until_matching_notification("raw cancellation notice", |notification| {
            notification.method == "rawResponseItem/completed"
                && notification.params.as_ref().is_some_and(|params| {
                    params["threadId"] == thread.id
                        && params["item"]["role"] == "developer"
                        && params["item"]["content"][0]["text"] == notice
                })
        }),
    )
    .await??;
    let rollout_path = thread.path.as_ref().context("thread rollout path")?;
    let InitialHistory::Resumed(history) =
        RolloutRecorder::get_rollout_history(rollout_path).await?
    else {
        panic!("expected persisted thread history");
    };
    let notices = history
        .history
        .iter()
        .filter_map(|item| {
            let RolloutItem::ResponseItem(envelope) = item else {
                return None;
            };
            let ResponseItem::Message { role, content, .. } = &envelope.item else {
                return None;
            };
            match content.as_slice() {
                [ContentItem::InputText { text }]
                    if role == "developer" && text.contains("canceled exec session") =>
                {
                    Some(text.as_str())
                }
                _ => None,
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(notices, vec![notice.as_str()]);
    assert_eq!(
        history
            .history
            .iter()
            .filter(|item| matches!(item, RolloutItem::EventMsg(EventMsg::TurnStarted(_))))
            .count(),
        1,
        "the stop must not start another turn",
    );
    assert_eq!(server.requests().await.len(), 2);

    match timing {
        StopTiming::Active | StopTiming::BeforeReset => {
            release_response
                .context("response gate")?
                .send(())
                .map_err(|()| anyhow::anyhow!("response gate receiver dropped"))?;
            let completed: TurnCompletedNotification =
                timeout(WAIT, app.read_notification("turn/completed")).await??;
            assert_eq!(completed.turn.id, turn.id);
            assert_eq!(completed.turn.status, TurnStatus::Completed);
        }
        StopTiming::BeforeInterrupt => {
            app.interrupt_turn_and_wait_for_aborted(thread.id.clone(), turn.id, WAIT)
                .await?;
            drop(release_response);
        }
        StopTiming::Idle => {}
    }

    if matches!(timing, StopTiming::BeforeInterrupt | StopTiming::Idle) {
        assert_eq!(server.requests().await.len(), 2, "no unsolicited sampling");
        timeout(
            WAIT,
            app.start_turn_and_wait_for_completion(prompt("Give me a status update.")),
        )
        .await??;
    }
    let requests = server.requests().await;
    assert_eq!(requests.len(), if resetting { 4 } else { 3 });
    let next_request: Value = serde_json::from_slice(&requests[2])?;
    let dev_notices = |request: Value| -> Result<Vec<String>> {
        Ok(request["input"]
            .as_array()
            .context("model input")?
            .iter()
            .filter(|item| item["role"] == "developer")
            .filter_map(|item| item["content"].as_array())
            .flatten()
            .filter_map(|content| content["text"].as_str())
            .filter(|text| text.contains("canceled exec session"))
            .map(str::to_string)
            .collect())
    };
    assert_eq!(dev_notices(next_request)?, vec![notice.as_str()]);
    if resetting {
        let after_second_reset: Value = serde_json::from_slice(&requests[3])?;
        assert_eq!(dev_notices(after_second_reset)?, Vec::<String>::new());

        // Rollout replay installs each replacement in order. The first must
        // contain the notice even though its original append precedes the checkpoint.
        let InitialHistory::Resumed(history) =
            RolloutRecorder::get_rollout_history(rollout_path).await?
        else {
            panic!("expected persisted context resets");
        };
        let persisted_counts = history
            .history
            .iter()
            .filter_map(|item| match item {
                RolloutItem::Compacted(checkpoint) => checkpoint.replacement_history.as_ref(),
                _ => None,
            })
            .map(|replacement| {
                replacement
                    .iter()
                    .filter(|entry| {
                        matches!(&entry.item, ResponseItem::Message { role, content, .. }
                            if role == "developer" && matches!(content.as_slice(),
                            [ContentItem::InputText { text }] if text == &notice))
                    })
                    .count()
            })
            .collect::<Vec<_>>();
        assert_eq!(persisted_counts, vec![1, 0]);
    }
    server.shutdown().await;
    Ok(())
}

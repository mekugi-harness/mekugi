//! Thread name persistence across turns and restarts.

use anyhow::Result;
use app_test_support::MockResponsesConfig;
use app_test_support::TestAppServer;
use app_test_support::create_mock_responses_server_repeating_assistant;
use codex_app_server_protocol::ThreadHistoryMode;
use codex_app_server_protocol::ThreadNameUpdatedNotification;
use codex_app_server_protocol::ThreadReadParams;
use codex_app_server_protocol::ThreadReadResponse;
use codex_app_server_protocol::ThreadResumeParams;
use codex_app_server_protocol::ThreadResumeResponse;
use codex_app_server_protocol::ThreadSetNameParams;
use codex_app_server_protocol::ThreadSetNameResponse;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_app_server_protocol::TurnStartParams;
use codex_app_server_protocol::TurnStatus;
use codex_app_server_protocol::UserInput;
use core_test_support::responses;
use pretty_assertions::assert_eq;
use tempfile::TempDir;
use tokio::time::Duration;
use tokio::time::timeout;

const READ_TIMEOUT: Duration = Duration::from_secs(30);

#[tokio::test]
async fn named_empty_paginated_thread_resumes_after_restart() -> Result<()> {
    let server = create_mock_responses_server_repeating_assistant("Done").await;
    let codex_home = TempDir::new()?;
    MockResponsesConfig::new(&server.uri()).write(codex_home.path())?;
    let mut app_server = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build_initialized()
        .await?;
    let start_id = app_server
        .send_thread_start_request_with_auto_env(ThreadStartParams {
            history_mode: Some(ThreadHistoryMode::Paginated),
            ..Default::default()
        })
        .await?;
    let ThreadStartResponse { thread, .. } =
        timeout(READ_TIMEOUT, app_server.read_response(start_id)).await??;
    let thread_id = thread.id;
    let name = "Scheduled task";
    let set_name_id = app_server
        .send_thread_set_name_request(ThreadSetNameParams {
            thread_id: thread_id.clone(),
            name: name.to_string(),
        })
        .await?;
    let _: ThreadSetNameResponse =
        timeout(READ_TIMEOUT, app_server.read_response(set_name_id)).await??;

    // Run-now resumes immediately after naming, before any user turn exists.
    let resume_id = app_server
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: thread_id.clone(),
            exclude_turns: true,
            ..Default::default()
        })
        .await?;
    let ThreadResumeResponse { thread, .. } =
        timeout(READ_TIMEOUT, app_server.read_response(resume_id)).await??;
    assert_eq!(thread.id, thread_id);
    assert_eq!(thread.name.as_deref(), Some(name));
    assert!(
        timeout(READ_TIMEOUT, app_server.shutdown_gracefully())
            .await??
            .success()
    );
    drop(app_server);

    let mut app_server = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .build_initialized()
        .await?;
    let resume_id = app_server
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: thread_id.clone(),
            exclude_turns: true,
            ..Default::default()
        })
        .await?;
    let ThreadResumeResponse { thread, .. } =
        timeout(READ_TIMEOUT, app_server.read_response(resume_id)).await??;
    assert_eq!(thread.id, thread_id);
    assert_eq!(thread.name.as_deref(), Some(name));

    let input = vec![UserInput::Text {
        text: "Scheduled run".to_string(),
        text_elements: Vec::new(),
    }];
    let completed = timeout(
        READ_TIMEOUT,
        app_server.start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread_id.clone(),
            input,
            ..Default::default()
        }),
    )
    .await??;
    assert_eq!(completed.thread_id, thread_id);
    assert_eq!(completed.turn.status, TurnStatus::Completed);
    assert_eq!(completed.turn.error, None);
    Ok(())
}

#[tokio::test]
async fn title_tool_publishes_and_persists_the_current_task() -> Result<()> {
    let server = responses::start_mock_server().await;
    let home = TempDir::new()?;
    MockResponsesConfig::new(&server.uri())
        .enable_feature(codex_features::Feature::CodeModeOnly)
        .write(home.path())?;
    let steps = [("one", "Restore drafts"), ("two", "Test draft recovery")];
    let mut sequence = Vec::new();
    for (id, title) in steps {
        let code = if id == "one" {
            format!(r#"text(await tools.title({{title: " {title} "}}))"#)
        } else {
            format!(r#"text(await tools.title(" {title} "))"#)
        };
        sequence.push(responses::sse(vec![
            responses::ev_response_created(id),
            responses::ev_custom_tool_call(id, "exec", &code),
            responses::ev_completed(id),
        ]));
        sequence.push(responses::sse(vec![
            responses::ev_assistant_message(id, "Done"),
            responses::ev_completed(id),
        ]));
    }
    let mock = responses::mount_sse_sequence(&server, sequence).await;
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        .build_initialized()
        .await?;
    let start = app
        .send_thread_start_request_with_auto_env(ThreadStartParams::default())
        .await?;
    let ThreadStartResponse { thread, .. } = app.read_response(start).await?;
    let mut expected = Vec::new();
    let mut previous = None;
    for (_, title) in steps {
        app.send_turn_start_request(TurnStartParams {
            thread_id: thread.id.clone(),
            input: vec![UserInput::Text {
                text: title.into(),
                text_elements: vec![],
            }],
            ..Default::default()
        })
        .await?;
        let update = timeout(
            READ_TIMEOUT,
            app.read_stream_until_notification_message("thread/name/updated"),
        )
        .await??;
        let update: ThreadNameUpdatedNotification = serde_json::from_value(update.params.unwrap())?;
        assert_eq!(
            update,
            ThreadNameUpdatedNotification {
                thread_id: thread.id.clone(),
                thread_name: Some(title.into()),
                thread_description: None,
            }
        );
        timeout(
            READ_TIMEOUT,
            app.read_stream_until_notification_message("turn/completed"),
        )
        .await??;
        let read = app
            .send_thread_read_request(ThreadReadParams {
                thread_id: thread.id.clone(),
                include_turns: true,
            })
            .await?;
        let response: ThreadReadResponse = app.read_response(read).await?;
        assert_eq!(response.thread.name.as_deref(), Some(title));
        expected.push((previous, title));
        previous = Some(title);
        let changes: Vec<_> = response
            .thread
            .turns
            .iter()
            .flat_map(|turn| &turn.items)
            .filter_map(|item| match &item.payload {
                codex_app_server_protocol::ThreadItemPayload::TitleChange { from, to, .. } => {
                    Some((from.as_deref(), to.as_str()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(changes, expected);
    }
    assert_eq!(mock.requests().len(), 4);
    Ok(())
}

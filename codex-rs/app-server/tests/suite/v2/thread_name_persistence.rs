//! Thread naming, default-on automatic title generation, failure fallback, and on-demand suggest.

use anyhow::Result;
use app_test_support::MockResponsesConfig;
use app_test_support::TestAppServer;
use app_test_support::create_mock_responses_server_repeating_assistant;
use codex_app_server_protocol::ThreadHistoryMode;
use codex_app_server_protocol::ThreadNameUpdatedNotification;
use codex_app_server_protocol::ThreadResumeParams;
use codex_app_server_protocol::ThreadResumeResponse;
use codex_app_server_protocol::ThreadSetNameParams;
use codex_app_server_protocol::ThreadSetNameResponse;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_app_server_protocol::ThreadTitleSuggestParams;
use codex_app_server_protocol::ThreadTitleSuggestResponse;
use codex_app_server_protocol::TurnStartParams;
use codex_app_server_protocol::TurnStatus;
use codex_app_server_protocol::UserInput;
use core_test_support::responses;
use pretty_assertions::assert_eq;
use tempfile::TempDir;
use tokio::time::Duration;
use tokio::time::timeout;
use wiremock::Mock;
use wiremock::MockServer;
use wiremock::Request;
use wiremock::Respond;
use wiremock::ResponseTemplate;
use wiremock::matchers::method;
use wiremock::matchers::path_regex;

const READ_TIMEOUT: Duration = Duration::from_secs(30);

fn is_title_request(body: &serde_json::Value) -> bool {
    body.get("tools")
        .and_then(serde_json::Value::as_array)
        .is_some_and(Vec::is_empty)
}

fn title_sample_prompt_text(body: &serde_json::Value) -> Option<&str> {
    body.get("input")?
        .as_array()?
        .iter()
        .rev()
        .filter_map(|item| item.get("content")?.as_array())
        .flatten()
        .filter_map(|part| part.get("text")?.as_str())
        .find(|text| text.contains("This is an app-generated request for a thread title"))
}

fn is_title_sample_request(body: &serde_json::Value) -> bool {
    title_sample_prompt_text(body).is_some()
}

fn sse_response(id: &str, text: &str, tokens: i64) -> ResponseTemplate {
    let body = responses::sse(vec![
        responses::ev_response_created(id),
        responses::ev_assistant_message(id, text),
        responses::ev_completed_with_tokens(id, tokens),
    ]);
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

struct TitleAwareResponder {
    answer_text: String,
    answer_tokens: i64,
    title_response: Option<String>,
}

impl Respond for TitleAwareResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: serde_json::Value =
            serde_json::from_slice(&request.body).unwrap_or(serde_json::Value::Null);
        if is_title_request(&body) || is_title_sample_request(&body) {
            match &self.title_response {
                Some(text) => sse_response("title", text, 11),
                None => ResponseTemplate::new(500).set_body_string("simulated title error"),
            }
        } else {
            sse_response("answer", &self.answer_text, self.answer_tokens)
        }
    }
}

async fn start_title_aware_mock_server(
    answer_text: &str,
    answer_tokens: i64,
    title_response: Option<&str>,
) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path_regex(".*/responses$"))
        .respond_with(TitleAwareResponder {
            answer_text: answer_text.to_string(),
            answer_tokens,
            title_response: title_response.map(str::to_string),
        })
        .mount(&server)
        .await;
    server
}

async fn start_title_app(
    server: &MockServer,
    auto_title: Option<bool>,
) -> Result<(TempDir, TestAppServer, String)> {
    let home = TempDir::new()?;
    MockResponsesConfig::new(&server.uri()).write(home.path())?;
    let mut builder = TestAppServer::builder().with_codex_home(home.path());
    builder = match auto_title {
        None => builder.with_default_auto_title(),
        Some(true) => builder.with_args(&["-c", "features.auto_title=true"]),
        Some(false) => builder.with_args(&["-c", "features.auto_title=false"]),
    };
    let mut app = builder.build_initialized().await?;
    let ThreadStartResponse { thread, .. } = app.start_thread(ThreadStartParams::default()).await?;
    Ok((home, app, thread.id))
}

async fn run_user_turn(app: &mut TestAppServer, thread_id: &str, text: &str) -> Result<()> {
    let completed = timeout(
        READ_TIMEOUT,
        app.start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread_id.to_string(),
            input: vec![UserInput::Text {
                text: text.into(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        }),
    )
    .await??;
    assert_eq!(completed.turn.status, TurnStatus::Completed);
    Ok(())
}

async fn resume_thread(app: &mut TestAppServer, thread_id: &str) -> Result<ThreadResumeResponse> {
    let id = app
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: thread_id.to_string(),
            exclude_turns: true,
            ..Default::default()
        })
        .await?;
    timeout(READ_TIMEOUT, app.read_response(id)).await?
}

async fn recorded_bodies(server: &MockServer) -> Vec<serde_json::Value> {
    server
        .received_requests()
        .await
        .expect("wiremock should record requests")
        .iter()
        .filter_map(|req| serde_json::from_slice(&req.body).ok())
        .collect()
}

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
async fn automatic_title_default_on_persists_structured_name_and_description() -> Result<()> {
    let server = start_title_aware_mock_server(
        "Done",
        29,
        Some(r#"{"title":"Repair Search Index","description":"Rebuild corrupted search index entries"}"#),
    )
    .await;
    // Omit features.auto_title override to verify default-on behavior.
    let (home, mut app, thread_id) = start_title_app(&server, None).await?;
    run_user_turn(&mut app, &thread_id, "Repair the search index").await?;

    let notification = timeout(
        READ_TIMEOUT,
        app.read_stream_until_notification_message("thread/name/updated"),
    )
    .await??;
    let updated: ThreadNameUpdatedNotification =
        serde_json::from_value(notification.params.expect("notification params"))?;
    assert_eq!(updated.thread_id, thread_id);
    assert_eq!(updated.thread_name.as_deref(), Some("Repair Search Index"));
    assert_eq!(
        updated.thread_description.as_deref(),
        Some("Rebuild corrupted search index entries")
    );

    let bodies = recorded_bodies(&server).await;
    let title_req = bodies
        .iter()
        .find(|b| is_title_request(b))
        .expect("title request");
    let answer_req = bodies
        .iter()
        .find(|b| !is_title_request(b))
        .expect("answer request");
    assert_eq!(title_req["model"], answer_req["model"]);
    assert_eq!(title_req["text"]["format"]["type"], "json_schema");
    assert_eq!(
        title_req["input"]
            .as_array()
            .and_then(|items| items.last())
            .expect("title prompt")["content"][0]["text"],
        "User prompt:\nRepair the search index"
    );

    assert!(
        timeout(READ_TIMEOUT, app.shutdown_gracefully())
            .await??
            .success()
    );
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        .build_initialized()
        .await?;
    let resumed = resume_thread(&mut app, &thread_id).await?;
    assert_eq!(resumed.thread.name.as_deref(), Some("Repair Search Index"));
    assert_eq!(
        resumed.thread.description.as_deref(),
        Some("Rebuild corrupted search index entries")
    );
    assert_eq!(resumed.thread.context_tokens, Some(29));
    Ok(())
}

#[tokio::test]
async fn automatic_title_opt_out_skips_title_request() -> Result<()> {
    let server = start_title_aware_mock_server(
        "Done",
        19,
        Some(r#"{"title":"Should Not Run","description":"Unused"}"#),
    )
    .await;
    let (_home, mut app, thread_id) = start_title_app(&server, Some(false)).await?;
    run_user_turn(&mut app, &thread_id, "Run headless check").await?;

    let title_count = recorded_bodies(&server)
        .await
        .iter()
        .filter(|b| is_title_request(b))
        .count();
    assert_eq!(title_count, 0);
    let resumed = resume_thread(&mut app, &thread_id).await?;
    assert_eq!(resumed.thread.name, None);
    Ok(())
}

#[tokio::test]
async fn automatic_title_falls_back_to_provisional_title_on_llm_failure() -> Result<()> {
    let server = start_title_aware_mock_server("Done", 21, None).await;
    let (_home, mut app, thread_id) = start_title_app(&server, None).await?;
    run_user_turn(
        &mut app,
        &thread_id,
        "**Fix** [auth](https://example.com) timeout in login flow!",
    )
    .await?;

    let notification = timeout(
        READ_TIMEOUT,
        app.read_stream_until_notification_message("thread/name/updated"),
    )
    .await??;
    let updated: ThreadNameUpdatedNotification =
        serde_json::from_value(notification.params.expect("notification params"))?;
    assert_eq!(updated.thread_id, thread_id);
    assert_eq!(
        updated.thread_name.as_deref(),
        Some("Fix auth timeout in login flow")
    );
    assert_eq!(updated.thread_description, None);

    let resumed = resume_thread(&mut app, &thread_id).await?;
    assert_eq!(
        resumed.thread.name.as_deref(),
        Some("Fix auth timeout in login flow")
    );
    assert_eq!(resumed.thread.description, None);
    Ok(())
}

#[tokio::test]
async fn thread_title_suggest_samples_full_thread_context_without_persisting() -> Result<()> {
    let server = start_title_aware_mock_server(
        "Found unbounded goroutine leak in worker pool",
        25,
        Some(r#"{"title":"Worker Pool Memory Leak","description":"Debug memory growth in worker pool"}"#),
    )
    .await;
    let (_home, mut app, thread_id) = start_title_app(&server, Some(false)).await?;

    let set_name_id = app
        .send_thread_set_name_request(ThreadSetNameParams {
            thread_id: thread_id.clone(),
            name: "Old Title".to_string(),
        })
        .await?;
    let _: ThreadSetNameResponse = timeout(READ_TIMEOUT, app.read_response(set_name_id)).await??;
    run_user_turn(
        &mut app,
        &thread_id,
        "Investigate memory leak in worker pool",
    )
    .await?;

    let suggest_id = app
        .send_thread_title_suggest_request(ThreadTitleSuggestParams {
            thread_id: thread_id.clone(),
        })
        .await?;
    let suggested: ThreadTitleSuggestResponse =
        timeout(READ_TIMEOUT, app.read_response(suggest_id)).await??;
    assert_eq!(suggested.title, "Worker Pool Memory Leak");
    assert_eq!(
        suggested.description.as_deref(),
        Some("Debug memory growth in worker pool")
    );

    let requests = server
        .received_requests()
        .await
        .expect("wiremock should record requests");
    let (suggest_raw, suggest_req) = requests
        .iter()
        .filter_map(|req| {
            let body: serde_json::Value = serde_json::from_slice(&req.body).ok()?;
            is_title_sample_request(&body).then_some((req, body))
        })
        .next()
        .expect("sampled title suggest request");
    let input_json = serde_json::to_string(&suggest_req["input"])?;
    assert!(input_json.contains("Investigate memory leak in worker pool"));
    assert!(input_json.contains("Found unbounded goroutine leak in worker pool"));
    let suggest_prompt = title_sample_prompt_text(&suggest_req).expect("suggest prompt text");
    assert!(suggest_prompt.contains("Previous title (use only for context): Old Title"));
    let metadata_header = suggest_raw
        .headers
        .get("x-codex-turn-metadata")
        .and_then(|v| v.to_str().ok())
        .expect("x-codex-turn-metadata header");
    let metadata: serde_json::Value = serde_json::from_str(metadata_header)?;
    assert_eq!(metadata["thread_source"], "thread_title");
    assert_eq!(metadata["turn_trigger"], "thread_title");

    // Stateless fallback should not have been called when sampling succeeded.
    let stateless_count = requests
        .iter()
        .filter_map(|req| serde_json::from_slice::<serde_json::Value>(&req.body).ok())
        .filter(is_title_request)
        .count();
    assert_eq!(stateless_count, 0);

    let resumed = resume_thread(&mut app, &thread_id).await?;
    assert_eq!(resumed.thread.name.as_deref(), Some("Old Title"));
    Ok(())
}

#[tokio::test]
async fn thread_title_suggest_falls_back_to_stateless_when_sample_fails() -> Result<()> {
    struct SampleFailStatelessOk;
    impl Respond for SampleFailStatelessOk {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let body: serde_json::Value =
                serde_json::from_slice(&request.body).unwrap_or(serde_json::Value::Null);
            if is_title_sample_request(&body) {
                ResponseTemplate::new(500).set_body_string("simulated sample error")
            } else if is_title_request(&body) {
                sse_response(
                    "title",
                    r#"{"title":"Fallback Title","description":"Stateless fallback description"}"#,
                    11,
                )
            } else {
                sse_response("answer", "Done", 25)
            }
        }
    }

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path_regex(".*/responses$"))
        .respond_with(SampleFailStatelessOk)
        .mount(&server)
        .await;
    let (_home, mut app, thread_id) = start_title_app(&server, Some(false)).await?;
    run_user_turn(&mut app, &thread_id, "Refactor cache eviction policy").await?;

    let suggest_id = app
        .send_thread_title_suggest_request(ThreadTitleSuggestParams {
            thread_id: thread_id.clone(),
        })
        .await?;
    let suggested: ThreadTitleSuggestResponse =
        timeout(READ_TIMEOUT, app.read_response(suggest_id)).await??;
    assert_eq!(suggested.title, "Fallback Title");
    assert_eq!(
        suggested.description.as_deref(),
        Some("Stateless fallback description")
    );

    let bodies = recorded_bodies(&server).await;
    assert!(bodies.iter().any(is_title_sample_request));
    assert!(bodies.iter().any(is_title_request));
    Ok(())
}

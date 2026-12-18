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
        if is_title_request(&body) {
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
    let home = TempDir::new()?;
    MockResponsesConfig::new(&server.uri()).write(home.path())?;
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        // Explicitly unset MEKUGI_AUTO_TITLE to verify default-on behavior.
        .with_env_overrides(&[("MEKUGI_AUTO_TITLE", None)])
        .build_initialized()
        .await?;
    let ThreadStartResponse { thread, .. } = app.start_thread(ThreadStartParams::default()).await?;
    let completed = timeout(
        READ_TIMEOUT,
        app.start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread.id.clone(),
            input: vec![UserInput::Text {
                text: "Repair the search index".into(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        }),
    )
    .await??;
    assert_eq!(completed.turn.status, TurnStatus::Completed);

    let notification = timeout(
        READ_TIMEOUT,
        app.read_stream_until_notification_message("thread/name/updated"),
    )
    .await??;
    let updated: ThreadNameUpdatedNotification =
        serde_json::from_value(notification.params.expect("notification params"))?;
    assert_eq!(updated.thread_id, thread.id);
    assert_eq!(updated.thread_name.as_deref(), Some("Repair Search Index"));
    assert_eq!(
        updated.thread_description.as_deref(),
        Some("Rebuild corrupted search index entries")
    );

    let requests = server
        .received_requests()
        .await
        .expect("wiremock should record requests");
    let bodies: Vec<serde_json::Value> = requests
        .iter()
        .filter_map(|req| serde_json::from_slice(&req.body).ok())
        .collect();
    let title_req = bodies
        .iter()
        .find(|body| is_title_request(body))
        .expect("title request should be sent");
    let answer_req = bodies
        .iter()
        .find(|body| !is_title_request(body))
        .expect("answer request should be sent");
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
    let resume = app
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: thread.id.clone(),
            exclude_turns: true,
            ..Default::default()
        })
        .await?;
    let resumed: ThreadResumeResponse = timeout(READ_TIMEOUT, app.read_response(resume)).await??;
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
    let home = TempDir::new()?;
    MockResponsesConfig::new(&server.uri()).write(home.path())?;
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        .with_env_overrides(&[("MEKUGI_AUTO_TITLE", Some("0"))])
        .build_initialized()
        .await?;
    let ThreadStartResponse { thread, .. } = app.start_thread(ThreadStartParams::default()).await?;
    let completed = timeout(
        READ_TIMEOUT,
        app.start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread.id.clone(),
            input: vec![UserInput::Text {
                text: "Run headless check".into(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        }),
    )
    .await??;
    assert_eq!(completed.turn.status, TurnStatus::Completed);

    let requests = server
        .received_requests()
        .await
        .expect("wiremock should record requests");
    let title_count = requests
        .iter()
        .filter(|req| {
            serde_json::from_slice::<serde_json::Value>(&req.body)
                .ok()
                .is_some_and(|body| is_title_request(&body))
        })
        .count();
    assert_eq!(title_count, 0);

    let resume = app
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: thread.id.clone(),
            exclude_turns: true,
            ..Default::default()
        })
        .await?;
    let resumed: ThreadResumeResponse = timeout(READ_TIMEOUT, app.read_response(resume)).await??;
    assert_eq!(resumed.thread.name, None);
    Ok(())
}

#[tokio::test]
async fn automatic_title_falls_back_to_provisional_title_on_llm_failure() -> Result<()> {
    let server = start_title_aware_mock_server("Done", 21, None).await;
    let home = TempDir::new()?;
    MockResponsesConfig::new(&server.uri()).write(home.path())?;
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        .with_env_overrides(&[("MEKUGI_AUTO_TITLE", None)])
        .build_initialized()
        .await?;
    let ThreadStartResponse { thread, .. } = app.start_thread(ThreadStartParams::default()).await?;
    let completed = timeout(
        READ_TIMEOUT,
        app.start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread.id.clone(),
            input: vec![UserInput::Text {
                text: "**Fix** [auth](https://example.com) timeout in login flow!".into(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        }),
    )
    .await??;
    assert_eq!(completed.turn.status, TurnStatus::Completed);

    let notification = timeout(
        READ_TIMEOUT,
        app.read_stream_until_notification_message("thread/name/updated"),
    )
    .await??;
    let updated: ThreadNameUpdatedNotification =
        serde_json::from_value(notification.params.expect("notification params"))?;
    assert_eq!(updated.thread_id, thread.id);
    assert_eq!(
        updated.thread_name.as_deref(),
        Some("Fix auth timeout in login flow")
    );
    assert_eq!(updated.thread_description, None);

    let resume = app
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: thread.id.clone(),
            exclude_turns: true,
            ..Default::default()
        })
        .await?;
    let resumed: ThreadResumeResponse = timeout(READ_TIMEOUT, app.read_response(resume)).await??;
    assert_eq!(
        resumed.thread.name.as_deref(),
        Some("Fix auth timeout in login flow")
    );
    assert_eq!(resumed.thread.description, None);
    Ok(())
}

#[tokio::test]
async fn thread_title_suggest_returns_equn_suggestion_without_persisting() -> Result<()> {
    let server = start_title_aware_mock_server(
        "Done",
        25,
        Some(r#"{"title":"Worker Pool Memory Leak","description":"Debug memory growth in worker pool"}"#),
    )
    .await;
    let home = TempDir::new()?;
    MockResponsesConfig::new(&server.uri()).write(home.path())?;
    let mut app = TestAppServer::builder()
        .with_codex_home(home.path())
        .with_env_overrides(&[("MEKUGI_AUTO_TITLE", Some("0"))])
        .build_initialized()
        .await?;
    let ThreadStartResponse { thread, .. } = app.start_thread(ThreadStartParams::default()).await?;

    let set_name_id = app
        .send_thread_set_name_request(ThreadSetNameParams {
            thread_id: thread.id.clone(),
            name: "Old Title".to_string(),
        })
        .await?;
    let _: ThreadSetNameResponse = timeout(READ_TIMEOUT, app.read_response(set_name_id)).await??;

    let completed = timeout(
        READ_TIMEOUT,
        app.start_turn_and_wait_for_completion(TurnStartParams {
            thread_id: thread.id.clone(),
            input: vec![UserInput::Text {
                text: "Investigate memory leak in worker pool".into(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        }),
    )
    .await??;
    assert_eq!(completed.turn.status, TurnStatus::Completed);

    let suggest_id = app
        .send_thread_title_suggest_request(ThreadTitleSuggestParams {
            thread_id: thread.id.clone(),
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
    let suggest_req = requests
        .iter()
        .filter_map(|req| serde_json::from_slice::<serde_json::Value>(&req.body).ok())
        .find(is_title_request)
        .expect("suggest title request should be sent");
    let suggest_prompt = suggest_req["input"]
        .as_array()
        .and_then(|items| items.last())
        .and_then(|item| item["content"][0]["text"].as_str())
        .expect("suggest prompt text");
    assert!(suggest_prompt.contains(r#""previousTitle":"Old Title""#));
    assert!(suggest_prompt.contains("Investigate memory leak in worker pool"));

    let resume = app
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: thread.id.clone(),
            exclude_turns: true,
            ..Default::default()
        })
        .await?;
    let resumed: ThreadResumeResponse = timeout(READ_TIMEOUT, app.read_response(resume)).await??;
    assert_eq!(resumed.thread.name.as_deref(), Some("Old Title"));
    Ok(())
}

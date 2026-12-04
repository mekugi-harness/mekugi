//! Model-visible instructions and tools from catalog routing, refresh, and compaction.

use super::*;
use codex_models_manager::manager::RefreshStrategy;
use codex_models_manager::model_info::model_info_from_slug;
use codex_protocol::openai_models::ModelVisibility;
use codex_protocol::openai_models::ModelsResponse;
use core_test_support::responses;
use pretty_assertions::assert_eq;

/// Remote capabilities are scoped to the originator while instructions come from the bundle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn originator_catalogs_supply_capabilities_with_bundled_instructions() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = wiremock::MockServer::start().await;
    for (originator, capability) in [
        ("provider-default", None),
        ("codex_work_cca", Some("test_sync_tool")),
        ("chatgpt_cca", Some("clock")),
    ] {
        let mut model = model_info_from_slug("gpt-5.5");
        model.visibility = ModelVisibility::List;
        model.experimental_supported_tools = capability.into_iter().map(str::to_owned).collect();
        model.model_messages.as_mut().unwrap().instructions_template =
            Some(format!("Remote {originator} instructions."));
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/v1/models"))
            .and(wiremock::matchers::header("originator", originator))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(ModelsResponse {
                    models: vec![model],
                }),
            )
            .expect(1)
            .mount(&server)
            .await;
    }
    let mock = mount_sse_sequence(
        &server,
        (1..=5)
            .map(|index| sse(vec![ev_completed(&format!("response-{index}"))]))
            .collect(),
    )
    .await;
    let mut test = test_codex()
        .with_auth(CodexAuth::create_dummy_chatgpt_auth_for_testing())
        .with_config(|config| {
            configure_scenario_catalog(config);
            config.model = Some("gpt-5.5".to_string());
            config
                .features
                .disable(Feature::CurrentTimeReminder)
                .unwrap();
            config.model_catalog = None;
            config
                .model_provider
                .http_headers
                .get_or_insert_default()
                .insert("originator".into(), "provider-default".into());
        })
        .build_with_auto_env(&server)
        .await?;
    test.submit_turn("Describe the task.").await?;
    for originator in ["codex_work_cca", "chatgpt_cca", "unknown", "codex_work_cca"] {
        let started = test
            .thread_manager
            .start_thread(StartThreadOptions {
                metrics_service_name: Some(originator.into()),
                ..test.start_thread_options().await
            })
            .await?;
        test.codex = started.thread;
        test.session_configured = started.session_configured;
        test.submit_turn("Describe the task.").await?;
    }
    let requests = mock.requests();
    assert_eq!(requests.len(), 5);
    let bundled = bundled_models_response()?
        .models
        .into_iter()
        .find(|model| model.slug == "gpt-5.5")
        .expect("bundled gpt-5.5");
    let instructions = codex_prompts::render_model_instructions(&bundled);
    let opening = instructions
        .lines()
        .next()
        .expect("bundled instruction opening");
    for (request, expected) in requests.iter().zip([
        (false, false),
        (true, false),
        (false, true),
        (false, false),
        (true, false),
    ]) {
        assert!(request.instructions_text().starts_with(opening));
        let body = request.body_json();
        let exec = body["tools"]
            .as_array()
            .expect("Responses tools")
            .iter()
            .find(|tool| tool["name"] == "exec")
            .expect("JS execution tool");
        let description = exec["description"].as_str().expect("exec description");
        assert_eq!(
            (
                description.contains("### `test_sync_tool`"),
                description.contains("### `clock__curr_time`")
            ),
            expected,
        );
    }
    server.verify().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_refresh_replaces_instructions_and_compaction_installs_latest_base() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = wiremock::MockServer::start().await;
    let mut model = model_info_from_slug("gpt-5.4");
    model.use_responses_lite = true;
    model.visibility = ModelVisibility::List;
    model
        .model_messages
        .get_or_insert_default()
        .instructions_template = Some("Help the user complete their task.".to_string());
    responses::mount_models_once_with_etag(
        &server,
        ModelsResponse {
            models: vec![model.clone()],
        },
        "\"instructions-v1\"",
    )
    .await;
    let mock = mount_sse_sequence(
        &server,
        (1..=5)
            .map(|index| {
                let mut events = Vec::new();
                if index == 4 {
                    events.push(json!({
                        "type": "response.output_item.done",
                        "item": {
                            "type": "compaction",
                            "encrypted_content": "MODEL_INSTRUCTIONS_CHECKPOINT",
                        },
                    }));
                }
                events.push(ev_completed(&format!("resp-{index}")));
                sse(events)
            })
            .collect(),
    )
    .await;
    let test = test_codex()
        .with_model(&model.slug)
        .with_auth(CodexAuth::create_dummy_chatgpt_auth_for_testing())
        .with_config(|config| {
            config.workspace_roots = vec![config.cwd.clone()];
            config
                .features
                .enable(Feature::IncrementalTools)
                .expect("enable incremental tools");
        })
        .build_with_auto_env(&server)
        .await?;
    test.submit_turn("Begin work.").await?;

    model
        .model_messages
        .get_or_insert_default()
        .instructions_template = Some("Check your work before responding.".to_string());
    responses::mount_models_once_with_etag(
        &server,
        ModelsResponse {
            models: vec![model],
        },
        "\"instructions-v2\"",
    )
    .await;
    test.thread_manager
        .get_models_manager()
        .list_models(
            RefreshStrategy::Online,
            codex_core::test_support::default_http_client_factory(),
        )
        .await;
    test.submit_turn("Continue with refreshed instructions.")
        .await?;
    test.submit_turn("Continue without further changes.")
        .await?;
    test.codex.submit(Op::Compact { reload: None }).await?;
    wait_for_event(&test.codex, |event| {
        assert!(!matches!(event, EventMsg::Error(_)), "{event:?}");
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    test.submit_turn("Continue after compaction.").await?;

    insta::assert_snapshot!(
        "incremental_model_instructions",
        context_snapshot::format_request_history_snapshot(
            "A same-model catalog refresh appends replacement instructions once without changing tools or the prefix. Compaction starts a new window with the latest base.",
            &mock.requests(),
            &ContextSnapshotOptions::default().include_request_settings(),
        )
    );
    Ok(())
}

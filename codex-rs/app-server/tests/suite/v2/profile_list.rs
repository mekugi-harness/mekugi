use std::time::Duration;

use anyhow::Result;
use app_test_support::TestAppServer;
use app_test_support::create_final_assistant_message_sse_response;
use app_test_support::create_mock_responses_server_sequence_unchecked;
use codex_app_server_protocol::JSONRPCResponse;
use codex_app_server_protocol::ModelListParams;
use codex_app_server_protocol::ModelListResponse;
use codex_app_server_protocol::ProfileListParams;
use codex_app_server_protocol::ProfileListResponse;
use codex_app_server_protocol::ProfileSummary;
use codex_app_server_protocol::RequestId;
use codex_app_server_protocol::ThreadResumeParams;
use codex_app_server_protocol::ThreadResumeResponse;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_app_server_protocol::ThreadUnsubscribeParams;
use codex_app_server_protocol::ThreadUnsubscribeResponse;
use codex_app_server_protocol::ThreadUnsubscribeStatus;
use codex_app_server_protocol::TurnStartParams;
use codex_app_server_protocol::TurnStartResponse;
use codex_app_server_protocol::UserInput as V2UserInput;
use pretty_assertions::assert_eq;
use serde_json::json;
use tempfile::TempDir;
use tokio::time::timeout;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

#[tokio::test]
async fn profile_list_falls_back_to_openai_and_skips_invalid_files() -> Result<()> {
    let codex_home = TempDir::new()?;
    std::fs::write(
        codex_home.path().join("config.toml"),
        "model = \"sprout-standard\"\n",
    )?;
    std::fs::write(
        codex_home.path().join("birch.config.toml"),
        "model_provider = \"birch\"\n\n[model_providers.birch]\nname = \"Birch Labs\"\nbase_url = \"https://birch.example/v1\"\nwire_api = \"responses\"\n",
    )?;
    std::fs::write(
        codex_home.path().join("juniper.config.toml"),
        "model = \"sprout-standard\"\nmodel_provider = \"juniper\"\n\n[model_providers.juniper]\nname = \"juniper\"\nbase_url = \"https://juniper.example/v1\"\nwire_api = \"responses\"\n",
    )?;
    std::fs::write(
        codex_home.path().join("a-juniper.config.toml"),
        "model = \"sprout-quick\"\nmodel_provider = \"juniper\"\n\n[model_providers.juniper]\nname = \"juniper\"\nbase_url = \"https://juniper.example/v1\"\nwire_api = \"responses\"\n",
    )?;
    std::fs::write(
        codex_home.path().join("broken.config.toml"),
        "not valid toml = [",
    )?;

    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .without_auto_env()
        .build_initialized_with_timeout(DEFAULT_TIMEOUT)
        .await?;

    let request_id = mcp.send_profile_list_request(ProfileListParams {}).await?;
    let resp: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(request_id)),
    )
    .await??;
    let result: ProfileListResponse = serde_json::from_value(resp.result)?;
    assert_eq!(
        result,
        ProfileListResponse {
            data: vec![
                ProfileSummary {
                    id: None,
                    provider_id: "openai".to_owned(),
                    base_url: None,
                    is_default: true,
                },
                ProfileSummary {
                    id: Some("a-juniper".to_owned()),
                    provider_id: "juniper".to_owned(),
                    base_url: Some("https://juniper.example/v1".to_owned()),
                    is_default: false,
                },
                ProfileSummary {
                    id: Some("birch".to_owned()),
                    provider_id: "birch".to_owned(),
                    base_url: Some("https://birch.example/v1".to_owned()),
                    is_default: false,
                },
                ProfileSummary {
                    id: Some("juniper".to_owned()),
                    provider_id: "juniper".to_owned(),
                    base_url: Some("https://juniper.example/v1".to_owned()),
                    is_default: false,
                },
            ],
        }
    );
    Ok(())
}

#[tokio::test]
async fn profile_list_matches_config_toml_provider_as_default() -> Result<()> {
    let codex_home = TempDir::new()?;
    let juniper_toml = "model_provider = \"juniper\"\n\n[model_providers.juniper]\nname = \"juniper\"\nbase_url = \"https://juniper.example/v1\"\nwire_api = \"responses\"\n";
    std::fs::write(codex_home.path().join("config.toml"), juniper_toml)?;
    std::fs::write(
        codex_home.path().join("a-juniper.config.toml"),
        "model = \"inherited-provider\"\n",
    )?;
    std::fs::write(
        codex_home.path().join("alternate.config.toml"),
        "model_provider = \"openai\"\nopenai_base_url = \"https://alternate.example/v1\"\n",
    )?;
    std::fs::write(codex_home.path().join("juniper.config.toml"), juniper_toml)?;

    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .without_auto_env()
        .build_initialized_with_timeout(DEFAULT_TIMEOUT)
        .await?;

    let request_id = mcp.send_profile_list_request(ProfileListParams {}).await?;
    let resp: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(request_id)),
    )
    .await??;
    let result: ProfileListResponse = serde_json::from_value(resp.result)?;
    assert_eq!(
        result,
        ProfileListResponse {
            data: vec![
                ProfileSummary {
                    id: Some("a-juniper".to_owned()),
                    provider_id: "juniper".to_owned(),
                    base_url: Some("https://juniper.example/v1".to_owned()),
                    is_default: false,
                },
                ProfileSummary {
                    id: Some("alternate".to_owned()),
                    provider_id: "openai".to_owned(),
                    base_url: Some("https://alternate.example/v1".to_owned()),
                    is_default: false,
                },
                ProfileSummary {
                    id: Some("juniper".to_owned()),
                    provider_id: "juniper".to_owned(),
                    base_url: Some("https://juniper.example/v1".to_owned()),
                    is_default: true,
                },
            ],
        }
    );
    Ok(())
}

#[tokio::test]
async fn model_list_and_thread_start_scope_to_profile() -> Result<()> {
    let codex_home = TempDir::new()?;
    let workspace = TempDir::new()?;
    let catalog_path = codex_home.path().join("custom_models.json");
    let config = codex_core::config::ConfigBuilder::default()
        .codex_home(codex_home.path().to_path_buf())
        .loader_overrides(codex_config::LoaderOverrides::without_managed_config_for_tests())
        .build()
        .await?;
    let mut alpha = codex_core::test_support::construct_model_info_offline("alpha-model", &config);
    alpha.visibility = codex_protocol::openai_models::ModelVisibility::List;
    alpha.supported_in_api = true;
    alpha.priority = 0;
    let mut beta = alpha.clone();
    beta.slug = "beta-model".into();
    beta.priority += 1;
    std::fs::write(
        &catalog_path,
        serde_json::to_vec(&json!({"models": [alpha, beta]}))?,
    )?;
    let catalog_path = serde_json::to_string(&catalog_path)?;
    std::fs::write(
        codex_home.path().join("custom.config.toml"),
        format!(
            "model = \"beta-model\"\nmodel_provider = \"custom\"\nmodel_catalog_json = {catalog_path}\n\n[model_providers.custom]\nname = \"Custom Provider\"\nbase_url = \"https://custom.example/v1\"\nwire_api = \"responses\"\n"
        ),
    )?;

    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .without_auto_env()
        .build_initialized_with_timeout(DEFAULT_TIMEOUT)
        .await?;

    for (method, params) in [
        (
            "model/list",
            json!({"profile": "custom", "threadId": "other"}),
        ),
        (
            "model/list",
            json!({"profile": "custom", "modelProvider": "other"}),
        ),
        (
            "thread/start",
            json!({"profile": "custom", "family": {"environment": {}}}),
        ),
        ("thread/start", json!({"profile": "../custom"})),
        ("model/list", json!({"profile": "missing"})),
    ] {
        let id = mcp.send_request(method, Some(params)).await?;
        let response = timeout(
            DEFAULT_TIMEOUT,
            mcp.read_stream_until_error_message(RequestId::Integer(id)),
        )
        .await??;
        assert_eq!(response.error.code, -32600);
    }

    let list_id = mcp
        .send_list_models_request(ModelListParams {
            profile: Some("custom".to_owned()),
            include_hidden: Some(false),
            ..Default::default()
        })
        .await?;
    let list_resp: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(list_id)),
    )
    .await??;
    let models: ModelListResponse = serde_json::from_value(list_resp.result)?;
    assert_eq!(
        models
            .data
            .iter()
            .map(|model| (model.model.as_str(), model.is_default))
            .collect::<Vec<_>>(),
        vec![("alpha-model", false), ("beta-model", true)]
    );

    let start_id = mcp
        .send_thread_start_request(ThreadStartParams {
            profile: Some("custom".to_owned()),
            cwd: Some(workspace.path().to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await?;
    let start_resp: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(start_id)),
    )
    .await??;
    let started: ThreadStartResponse = serde_json::from_value(start_resp.result)?;
    assert_eq!(started.model_provider, "custom");
    assert_eq!(started.model, "beta-model");

    // An automatic selection must not override a custom model absent from the catalog.
    std::fs::write(
        codex_home.path().join("unlisted.config.toml"),
        format!("model = \"vendor-only\"\nmodel_catalog_json = {catalog_path}\n"),
    )?;
    let id = mcp
        .send_list_models_request(ModelListParams {
            profile: Some("unlisted".to_owned()),
            ..Default::default()
        })
        .await?;
    let response = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(id)),
    )
    .await??;
    let models: ModelListResponse = serde_json::from_value(response.result)?;
    assert_eq!(models.data.len(), 2);
    assert!(models.data.iter().all(|model| !model.is_default));
    Ok(())
}

async fn unsubscribe_and_wait_closed(mcp: &mut TestAppServer, thread_id: &str) -> Result<()> {
    let unsub_id = mcp
        .send_thread_unsubscribe_request(ThreadUnsubscribeParams {
            thread_id: thread_id.to_owned(),
        })
        .await?;
    let unsub_resp: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(unsub_id)),
    )
    .await??;
    let unsub: ThreadUnsubscribeResponse = serde_json::from_value(unsub_resp.result)?;
    assert_eq!(unsub.status, ThreadUnsubscribeStatus::Unsubscribed);
    timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_notification_message("thread/closed"),
    )
    .await??;
    Ok(())
}

async fn run_completed_turn(mcp: &mut TestAppServer, thread_id: &str) -> Result<()> {
    let turn_id = mcp
        .send_turn_start_request(TurnStartParams {
            thread_id: thread_id.to_owned(),
            input: vec![V2UserInput::Text {
                text: "hello".to_owned(),
                text_elements: Vec::new(),
            }],
            ..Default::default()
        })
        .await?;
    let turn_resp: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(turn_id)),
    )
    .await??;
    let TurnStartResponse { turn } = serde_json::from_value(turn_resp.result)?;
    assert!(!turn.id.is_empty());
    timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_notification_message("turn/completed"),
    )
    .await??;
    Ok(())
}

#[tokio::test]
async fn cold_resume_resolves_server_profile_for_unconfigured_provider() -> Result<()> {
    let server = create_mock_responses_server_sequence_unchecked(vec![
        create_final_assistant_message_sse_response("first")?,
        create_final_assistant_message_sse_response("second")?,
        create_final_assistant_message_sse_response("third")?,
    ])
    .await;
    let server_uri = server.uri();
    let codex_home = TempDir::new()?;
    let workspace = TempDir::new()?;
    std::fs::write(
        codex_home.path().join("config.toml"),
        "thread_unload_delay_secs = 0\n",
    )?;
    std::fs::write(
        codex_home.path().join("custom.config.toml"),
        format!(
            r#"model = "profile-default"
model_provider = "custom"

[model_providers.custom]
name = "Custom Provider"
base_url = "{server_uri}"
wire_api = "responses"
requires_openai_auth = false
"#
        ),
    )?;
    std::fs::write(
        codex_home.path().join("alias-profile.config.toml"),
        format!(
            r#"model = "alias-default"
model_provider = "aliased"

[model_providers.aliased]
name = "Aliased Provider"
base_url = "{server_uri}"
wire_api = "responses"
requires_openai_auth = false
"#
        ),
    )?;

    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .without_auto_env()
        .build_initialized_with_timeout(DEFAULT_TIMEOUT)
        .await?;

    // 1. Exact <provider>.config.toml match survives unload + cold resume without family,
    //    preserving an explicit model override over the profile default and allowing follow-up turns.
    let start_id = mcp
        .send_thread_start_request(ThreadStartParams {
            profile: Some("custom".to_owned()),
            model: Some("custom-override".to_owned()),
            cwd: Some(workspace.path().to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await?;
    let start_resp: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(start_id)),
    )
    .await??;
    let started: ThreadStartResponse = serde_json::from_value(start_resp.result)?;
    assert_eq!(started.model_provider, "custom");
    assert_eq!(started.model, "custom-override");
    run_completed_turn(&mut mcp, &started.thread.id).await?;

    unsubscribe_and_wait_closed(&mut mcp, &started.thread.id).await?;

    let resume_id = mcp
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: started.thread.id.clone(),
            ..Default::default()
        })
        .await?;
    let resume_resp: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(resume_id)),
    )
    .await??;
    let resumed: ThreadResumeResponse = serde_json::from_value(resume_resp.result)?;
    assert_eq!(resumed.model_provider, "custom");
    assert_eq!(resumed.model, "custom-override");
    run_completed_turn(&mut mcp, &started.thread.id).await?;

    // 2. Profile whose filename differs from its model_provider also cold-resumes.
    let alias_start_id = mcp
        .send_thread_start_request(ThreadStartParams {
            profile: Some("alias-profile".to_owned()),
            cwd: Some(workspace.path().to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await?;
    let alias_start_resp: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(alias_start_id)),
    )
    .await??;
    let alias_started: ThreadStartResponse = serde_json::from_value(alias_start_resp.result)?;
    assert_eq!(alias_started.model_provider, "aliased");
    run_completed_turn(&mut mcp, &alias_started.thread.id).await?;

    unsubscribe_and_wait_closed(&mut mcp, &alias_started.thread.id).await?;

    let alias_resume_id = mcp
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: alias_started.thread.id.clone(),
            ..Default::default()
        })
        .await?;
    let alias_resume_resp: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(alias_resume_id)),
    )
    .await??;
    let alias_resumed: ThreadResumeResponse = serde_json::from_value(alias_resume_resp.result)?;
    assert_eq!(alias_resumed.model_provider, "aliased");
    assert_eq!(alias_resumed.model, "alias-default");

    // 3. Deleting the profile file causes cold resume to report modelProviderNotConfigured.
    unsubscribe_and_wait_closed(&mut mcp, &started.thread.id).await?;

    std::fs::remove_file(codex_home.path().join("custom.config.toml"))?;
    let missing_resume_id = mcp
        .send_thread_resume_request(ThreadResumeParams {
            thread_id: started.thread.id,
            ..Default::default()
        })
        .await?;
    let err = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_error_message(RequestId::Integer(missing_resume_id)),
    )
    .await??;
    assert_eq!(err.error.code, -32600);
    assert_eq!(
        err.error.data,
        Some(json!({
            "type": "modelProviderNotConfigured",
            "modelProvider": "custom",
        }))
    );
    Ok(())
}

#[tokio::test]
async fn model_list_caches_profile_catalog_in_memory_and_respects_config_changes() -> Result<()> {
    let server_a = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("GET"))
        .and(wiremock::matchers::path("/v1/models"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "cached-model-a" }]
        })))
        .expect(1)
        .mount(&server_a)
        .await;

    let server_b = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("GET"))
        .and(wiremock::matchers::path("/v1/models"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": "cached-model-b" }]
        })))
        .expect(1)
        .mount(&server_b)
        .await;

    let codex_home = TempDir::new()?;
    let write_profile = |uri: &str| {
        std::fs::write(
            codex_home.path().join("cached.config.toml"),
            format!(
                r#"model_provider = "cached"

[model_providers.cached]
name = "cached"
base_url = "{uri}/v1"
wire_api = "responses"
"#
            ),
        )
    };
    write_profile(&server_a.uri())?;

    let mut mcp = TestAppServer::builder()
        .with_codex_home(codex_home.path())
        .without_auto_env()
        .build_initialized_with_timeout(DEFAULT_TIMEOUT)
        .await?;

    for _ in 0..2 {
        let id = mcp
            .send_list_models_request(ModelListParams {
                profile: Some("cached".to_owned()),
                include_hidden: Some(false),
                ..Default::default()
            })
            .await?;
        let resp: JSONRPCResponse = timeout(
            DEFAULT_TIMEOUT,
            mcp.read_stream_until_response_message(RequestId::Integer(id)),
        )
        .await??;
        let models: ModelListResponse = serde_json::from_value(resp.result)?;
        assert_eq!(
            models
                .data
                .iter()
                .map(|m| m.model.as_str())
                .collect::<Vec<_>>(),
            vec!["cached-model-a"]
        );
    }

    // Updating the profile base_url invalidates the cached manager key and fetches from server_b.
    write_profile(&server_b.uri())?;
    let id = mcp
        .send_list_models_request(ModelListParams {
            profile: Some("cached".to_owned()),
            include_hidden: Some(false),
            ..Default::default()
        })
        .await?;
    let resp: JSONRPCResponse = timeout(
        DEFAULT_TIMEOUT,
        mcp.read_stream_until_response_message(RequestId::Integer(id)),
    )
    .await??;
    let models: ModelListResponse = serde_json::from_value(resp.result)?;
    assert_eq!(
        models
            .data
            .iter()
            .map(|m| m.model.as_str())
            .collect::<Vec<_>>(),
        vec!["cached-model-b"]
    );
    Ok(())
}

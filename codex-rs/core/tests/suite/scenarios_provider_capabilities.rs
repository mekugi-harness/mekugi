//! Custom provider overrides constrain web access and enable V2 compaction.

use super::*;
use codex_protocol::models::PermissionProfile;
use pretty_assertions::assert_eq;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn custom_provider_capabilities_constrain_web_access_and_enable_compaction() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = start_mock_server().await;
    let home = Arc::new(TempDir::new()?);
    fs::write(
        home.path().join("config.toml"),
        r#"
model_provider = "custom"
web_search = "cached"
[features]
standalone_web_search = false
[features.multi_agent_v2]
enabled = true
tool_namespace = "collaboration"
expose_spawn_agent_model_overrides = false
[model_providers.custom]
name = "Custom"
requires_openai_auth = true
[model_providers.custom.capabilities]
external_web_access = false
"#,
    )?;
    let test = test_codex()
        .with_home(home)
        .with_auth(CodexAuth::create_dummy_chatgpt_auth_for_testing())
        .with_config(|config| {
            configure_scenario_catalog(config);
            let base_url = config.model_provider.base_url.clone();
            // Restore the configured provider after the test builder installs its default.
            config.model_provider = config.model_providers["custom"].clone();
            config.model_provider.base_url = base_url;
        })
        .with_model_info_override("gpt-5.5", |model| {
            model.use_responses_lite = false;
        })
        .build_with_auto_env(&server)
        .await?;
    let mock = mount_sse_sequence(&server, vec![sse(vec![ev_completed("response")])]).await;
    test.submit_turn_with_permission_profile(
        "Check the configuration.",
        PermissionProfile::Disabled,
    )
    .await?;

    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let body = requests[0].body_json();
    let tools = body["tools"].as_array().expect("request tools");
    let exec_description = tools
        .iter()
        .find(|tool| tool["name"] == "exec")
        .and_then(|tool| tool["description"].as_str())
        .unwrap_or_default();
    assert!(
        exec_description.contains("collaboration__list_agents")
            || body["input"].to_string().contains("collaboration"),
        "expected collaboration tools to be advertised"
    );
    let web_search = tools
        .iter()
        .find(|tool| tool["type"] == "web_search")
        .expect("cached search");
    assert_eq!(web_search["external_web_access"], false);
    insta::assert_snapshot!(
        "custom_provider_capabilities",
        context_snapshot::format_request_history_snapshot(
            "Custom provider overrides keep unrestricted search cached.",
            &requests,
            &ContextSnapshotOptions::default()
                .rewrite_known_segments()
                .include_request_settings(),
        )
    );
    Ok(())
}

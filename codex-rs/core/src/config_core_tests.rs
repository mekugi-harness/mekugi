#![allow(unused_imports, dead_code)]
use crate::config::edit::ConfigEdit;
use crate::config::edit::ConfigEditsBuilder;
use crate::config::edit::apply_blocking;
use crate::context::ContextualUserFragment;
use crate::plugins::plugins_manager_for_config;
use crate::session::multi_agents::resolve_usage_hints;
use assert_matches::assert_matches;
use codex_config::CONFIG_TOML_FILE;
use codex_config::ConfigLayerEntry;
use codex_config::ConfigLayerSource;
use codex_config::ConfigLayerStack;
use codex_config::McpServerCommandMatcher;
use codex_config::McpServerDisabledReason;
use codex_config::McpServerIdentity;
use codex_config::McpServerRequirement;
use codex_config::McpServerValueMatcher;
use codex_config::ProfileV2Name;
use codex_config::RequirementSource;
use codex_config::Sourced;
use codex_config::config_toml::AgentRoleToml;
use codex_config::config_toml::AgentsToml;
use codex_config::config_toml::AutoReviewToml;
use codex_config::config_toml::ConfigToml;
use codex_config::config_toml::ExperimentalRequestUserInput;
use codex_config::config_toml::ProjectConfig;
use codex_config::config_toml::RealtimeConfig;
use codex_config::config_toml::RealtimeToml;
use codex_config::config_toml::RealtimeTransport;
use codex_config::config_toml::RealtimeWsMode;
use codex_config::config_toml::RealtimeWsVersion;
use codex_config::config_toml::ToolsToml;
use codex_config::loader::project_trust_key;
use codex_config::permissions_toml::FilesystemPermissionToml;
use codex_config::permissions_toml::FilesystemPermissionsToml;
use codex_config::permissions_toml::PermissionProfileToml;
use codex_config::permissions_toml::PermissionsToml;
use codex_config::permissions_toml::WorkspaceRootsToml;
use codex_config::types::AppToolApproval;
use codex_config::types::ApprovalsReviewer;
use codex_config::types::BundledSkillsConfig;
use codex_config::types::HistoryPersistence;
use codex_config::types::McpServerConfig;
use codex_config::types::McpServerEnvVar;
use codex_config::types::McpServerOAuthConfig;
use codex_config::types::McpServerToolConfig;
use codex_config::types::McpServerTransportConfig;
use codex_config::types::MemoriesConfig;
use codex_config::types::MemoriesToml;
use codex_config::types::ModelAvailabilityNuxConfig;
use codex_config::types::Notice;
use codex_config::types::NotificationCondition;
use codex_config::types::NotificationMethod;
use codex_config::types::Notifications;
use codex_config::types::ResumeCwdMode;
use codex_config::types::SandboxWorkspaceWrite;
use codex_config::types::SessionPickerViewMode;
use codex_config::types::SkillsConfig;
use codex_config::types::ToolSuggestDisabledTool;
use codex_config::types::ToolSuggestDiscoverableType;
use codex_config::types::Tui;
use codex_config::types::TuiKeymap;
use codex_config::types::TuiNotificationSettings;
use codex_config::types::TuiPetAnchor;
use codex_config::types::WindowsSandboxModeToml;
use codex_config::types::WindowsToml;
use codex_exec_server::LOCAL_FS;
use codex_features::Feature;
use codex_features::FeaturesToml;
use codex_login::CodexAuth;
use codex_login::default_client::RESIDENCY_HEADER_NAME;
use codex_login::test_support::auth_manager_from_optional_auth;
use codex_mcp::McpPluginAttribution;
use codex_mcp::McpServerRegistration;
use codex_model_provider::ProviderCapabilities;
use codex_model_provider_info::LMSTUDIO_OSS_PROVIDER_ID;
use codex_model_provider_info::OLLAMA_OSS_PROVIDER_ID;
use codex_model_provider_info::WireApi;
use codex_models_manager::bundled_models_response;
use codex_prompts::ResolvedMessage;
use codex_prompts::ResolvedModelMessages;
use codex_protocol::config_types::ModelProviderAuthInfo;
use codex_protocol::config_types::SERVICE_TIER_DEFAULT_REQUEST_VALUE;
use codex_protocol::config_types::ServiceTier;
use codex_protocol::models::ActivePermissionProfile;
use codex_protocol::models::BUILT_IN_PERMISSION_PROFILE_DANGER_FULL_ACCESS;
use codex_protocol::models::BUILT_IN_PERMISSION_PROFILE_READ_ONLY;
use codex_protocol::models::BUILT_IN_PERMISSION_PROFILE_WORKSPACE;
use codex_protocol::models::ManagedFileSystemPermissions;
use codex_protocol::models::PermissionProfile;
use codex_protocol::models::SandboxEnforcement;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::permissions::FileSystemSpecialPath;
use codex_protocol::permissions::NetworkSandboxPolicy;
use codex_protocol::protocol::MultiAgentVersion;
use codex_protocol::protocol::RealtimeVoice;
use codex_protocol::protocol::SandboxPolicy;
use codex_protocol_test_support::ContentItemTestExt;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::LegacyAppPathString;
use codex_utils_path_uri::PathUri;
use serde::Deserialize;
use std::sync::Arc;
use tempfile::tempdir;

use crate::config::*;

fn stdio_mcp(command: &str) -> McpServerConfig {
    stdio_mcp_with_args(command, &[])
}

fn stdio_mcp_with_args(command: &str, args: &[&str]) -> McpServerConfig {
    McpServerConfig {
        auth: Default::default(),
        transport: McpServerTransportConfig::Stdio {
            command: command.to_string(),
            args: args.iter().map(ToString::to_string).collect(),
            env: None,
            env_vars: Vec::new(),
            cwd: None,
        },
        environment_id: codex_config::DEFAULT_MCP_SERVER_ENVIRONMENT_ID.to_string(),
        enabled: true,
        required: false,
        startup_readiness: Default::default(),
        supports_parallel_tool_calls: false,
        tool_input_schema_max_bytes: None,
        omit_tools_from: None,
        disabled_reason: None,
        startup_timeout_sec: None,
        tool_timeout_sec: None,
        default_tools_approval_mode: None,
        enabled_tools: None,
        disabled_tools: None,
        scopes: None,
        oauth: None,
        oauth_resource: None,
        tools: HashMap::new(),
    }
}

fn http_mcp(url: &str) -> McpServerConfig {
    McpServerConfig {
        auth: Default::default(),
        transport: McpServerTransportConfig::StreamableHttp {
            url: url.to_string(),
            bearer_token_env_var: None,
            http_headers: None,
            env_http_headers: None,
            http_headers_helper: None,
        },
        environment_id: codex_config::DEFAULT_MCP_SERVER_ENVIRONMENT_ID.to_string(),
        enabled: true,
        required: false,
        startup_readiness: Default::default(),
        supports_parallel_tool_calls: false,
        tool_input_schema_max_bytes: None,
        omit_tools_from: None,
        disabled_reason: None,
        startup_timeout_sec: None,
        tool_timeout_sec: None,
        default_tools_approval_mode: None,
        enabled_tools: None,
        disabled_tools: None,
        scopes: None,
        oauth: None,
        oauth_resource: None,
        tools: HashMap::new(),
    }
}
use core_test_support::PathBufExt;
use core_test_support::PathExt;
use core_test_support::TempDirExt;
use core_test_support::test_absolute_path;
use pretty_assertions::assert_eq;
use rmcp::model::ElicitationCapability;
use rmcp::model::FormElicitationCapability;
use rmcp::model::UrlElicitationCapability;

use codex_config::test_support::CloudConfigBundleFixture;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use tempfile::TempDir;

#[tokio::test]
async fn load_config_resolves_non_prefixed_mcp_tool_servers() -> std::io::Result<()> {
    let cases = [
        (
            "[features]\nnon_prefixed_mcp_tool_names = false\n",
            None,
            true,
        ),
        (
            "[features]\nnon_prefixed_mcp_tool_names = true\n",
            None,
            false,
        ),
        (
            "[features.non_prefixed_mcp_tool_names]\nenabled = true\n",
            None,
            false,
        ),
        (
            "[features.non_prefixed_mcp_tool_names]\nenabled = true\nserver_names = [\"history\", \"notes\"]\n",
            Some(vec!["history".to_string(), "notes".to_string()]),
            true,
        ),
        (
            "[features.non_prefixed_mcp_tool_names]\nenabled = true\nserver_names = []\n",
            Some(Vec::new()),
            true,
        ),
        (
            "[features.non_prefixed_mcp_tool_names]\nenabled = false\nserver_names = [\"history\"]\n",
            None,
            true,
        ),
    ];

    for (config_contents, expected_servers, expected_prefix) in cases {
        let codex_home = tempdir()?;
        let config_toml = toml::from_str::<ConfigToml>(config_contents)
            .expect("TOML deserialization should succeed");
        let config = Config::load_from_base_config_with_overrides(
            config_toml,
            ConfigOverrides::default(),
            codex_home.abs(),
        )
        .await?;

        assert_eq!(config.non_prefixed_mcp_tool_servers, expected_servers);
        assert_eq!(config.prefix_mcp_tool_names(), expected_prefix);
        let plugins_manager =
            plugins_manager_for_config(&config, auth_manager_from_optional_auth(/*auth*/ None));
        let mcp_config = config.to_mcp_config(&plugins_manager).await;
        assert_eq!(mcp_config.prefix_mcp_tool_names, expected_prefix);
        assert_eq!(
            mcp_config.non_prefixed_mcp_tool_servers,
            expected_servers.unwrap_or_default()
        );
    }
    Ok(())
}

#[tokio::test]
async fn rebuild_with_session_layers_refreshes_plugin_derived_mcp_config() -> anyhow::Result<()> {
    let codex_home = TempDir::new()?;
    let plugin_root = codex_home
        .path()
        .join("plugins/cache")
        .join("test/sample/local");
    std::fs::create_dir_all(plugin_root.join(".codex-plugin"))?;
    std::fs::write(
        plugin_root.join(".codex-plugin/plugin.json"),
        r#"{"name":"sample"}"#,
    )?;
    std::fs::write(
        plugin_root.join(".mcp.json"),
        r#"{
  "mcpServers": {
    "sample": {
      "type": "http",
      "url": "https://sample.example/mcp"
    }
  }
}"#,
    )?;

    let user_file = AbsolutePathBuf::resolve_path_against_base(CONFIG_TOML_FILE, codex_home.path());
    let refreshed_layer_stack = ConfigLayerStack::new(
        vec![ConfigLayerEntry::new(
            ConfigLayerSource::User {
                file: user_file.clone(),
                profile: None,
            },
            toml::toml! {
                [features]
                plugins = true

                [plugins."sample@test"]
                enabled = true
            }
            .into(),
        )],
        Default::default(),
        Default::default(),
    )?;
    let thread_layer_stack = ConfigLayerStack::new(
        vec![ConfigLayerEntry::new(
            ConfigLayerSource::User {
                file: user_file,
                profile: None,
            },
            toml::toml! {
                [features]
                plugins = false

                [plugins."sample@test"]
                enabled = true
            }
            .into(),
        )],
        Default::default(),
        Default::default(),
    )?;
    let thread_config = Config::load_config_with_layer_stack(
        LOCAL_FS.as_ref(),
        thread_layer_stack.effective_config().try_into()?,
        ConfigOverrides {
            cwd: Some(codex_home.path().to_path_buf()),
            ..Default::default()
        },
        codex_home.abs(),
        thread_layer_stack,
    )
    .await?;
    let config = Config::rebuild_with_session_layers(
        &thread_config.config_layer_stack,
        thread_config.cwd.to_path_buf(),
        &refreshed_layer_stack,
        codex_home.abs(),
    )
    .await?;
    let plugins_manager =
        plugins_manager_for_config(&config, auth_manager_from_optional_auth(/*auth*/ None));
    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    let configured_servers = mcp_config.mcp_server_catalog.configured_servers();

    assert_eq!(
        configured_servers.get("sample"),
        Some(&http_mcp("https://sample.example/mcp"))
    );
    assert_eq!(
        mcp_config
            .mcp_server_catalog
            .plugin_attributions_by_server(),
        HashMap::from([(
            codex_mcp::McpServerKey::in_environment(
                codex_config::DEFAULT_MCP_SERVER_ENVIRONMENT_ID,
                "sample",
            ),
            McpPluginAttribution::new("sample@test".to_string(), "sample".to_string())
                .with_host_root(PathUri::from_host_native_path(&plugin_root)?),
        )])
    );

    Ok(())
}

#[tokio::test]
async fn mcp_launch_cwds_follow_the_runtime_feature() -> anyhow::Result<()> {
    let codex_home = TempDir::new()?;
    let plugin_root = codex_home.path().join("plugins/cache/test/sample/local");
    std::fs::create_dir_all(plugin_root.join(".codex-plugin"))?;
    std::fs::write(
        plugin_root.join(".codex-plugin/plugin.json"),
        r#"{"name":"sample"}"#,
    )?;
    std::fs::write(
        plugin_root.join(".mcp.json"),
        r#"{"mcpServers":{"sample":{"command":"sample","enabled":false},"other":{"command":"other"}}}"#,
    )?;
    let user_config = toml::toml! {
        [features]
        plugins = true
        mcp_connection_sharing = true

        [plugins."sample@test"]
        enabled = true

        [mcp_servers.node_repl]
        command = "test-repl"

        [mcp_servers.artifact_session]
        command = "test-repl"

        [mcp_servers.other_repl]
        command = "custom-repl"
    };
    std::fs::write(
        codex_home.path().join(CONFIG_TOML_FILE),
        toml::to_string(&user_config)?,
    )?;

    let mut config = ConfigBuilder::default()
        .codex_home(codex_home.path().to_path_buf())
        .build()
        .await?;
    config.mcp_launch_cwds = Arc::new(McpLaunchCwds {
        plugins: HashMap::from([(
            "sample@test".to_string(),
            HashMap::from([("sample".to_string(), config.codex_home.clone())]),
        )]),
        configured: ["node_repl", "artifact_session", "other_repl"]
            .into_iter()
            .map(|name| {
                (
                    name.to_string(),
                    ("test-repl".to_string(), config.codex_home.clone()),
                )
            })
            .collect(),
    });
    let plugins_manager =
        plugins_manager_for_config(&config, auth_manager_from_optional_auth(/*auth*/ None));
    assert!(!config.features.enabled(Feature::McpSharedReplCwd));
    for enabled in [false, true, false] {
        let mut incoming = config.clone();
        incoming
            .features
            .set_enabled(Feature::McpSharedReplCwd, enabled)?;
        config = config.resolve_runtime_refresh(&incoming, RuntimeConfigRefresh::User)?;
        let mcp_config = config.to_mcp_config(&plugins_manager).await;
        let configured_servers = mcp_config.mcp_server_catalog.configured_servers();
        for (name, command) in [
            ("sample", "sample"),
            ("node_repl", "test-repl"),
            ("artifact_session", "test-repl"),
        ] {
            let mut expected = stdio_mcp(command);
            expected.enabled = name != "sample";
            let McpServerTransportConfig::Stdio { cwd, .. } = &mut expected.transport else {
                unreachable!();
            };
            *cwd = enabled.then(|| LegacyAppPathString::from_abs_path(&config.codex_home));
            assert_eq!(configured_servers[name], expected);
        }
        assert_eq!(configured_servers["other"], stdio_mcp("other"));
        assert_eq!(configured_servers["other_repl"], stdio_mcp("custom-repl"));
    }
    Ok(())
}

#[tokio::test]
async fn to_mcp_config_omits_plugin_id_when_user_server_shadows_plugin_mcp() -> anyhow::Result<()> {
    let codex_home = TempDir::new()?;
    let plugin_root = codex_home
        .path()
        .join("plugins/cache")
        .join("test/sample/local");
    std::fs::create_dir_all(plugin_root.join(".codex-plugin"))?;
    std::fs::write(
        plugin_root.join(".codex-plugin/plugin.json"),
        r#"{"name":"sample"}"#,
    )?;
    std::fs::write(
        plugin_root.join(".mcp.json"),
        r#"{
  "mcpServers": {
    "sample": {
      "type": "http",
      "url": "https://plugin.example/mcp"
    }
  }
}"#,
    )?;
    std::fs::write(
        codex_home.path().join(CONFIG_TOML_FILE),
        r#"
[features]
plugins = true

[mcp_servers.sample]
url = "https://user.example/mcp"

[plugins."sample@test"]
enabled = true
"#,
    )?;

    let config = ConfigBuilder::default()
        .codex_home(codex_home.path().to_path_buf())
        .build()
        .await?;
    let plugins_manager =
        plugins_manager_for_config(&config, auth_manager_from_optional_auth(/*auth*/ None));
    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    let configured_servers = mcp_config.mcp_server_catalog.configured_servers();

    assert_eq!(
        configured_servers.get("sample"),
        Some(&http_mcp("https://user.example/mcp"))
    );
    assert!(
        mcp_config
            .mcp_server_catalog
            .plugin_attributions_by_server()
            .is_empty()
    );

    Ok(())
}

#[tokio::test]
async fn selected_plugin_wins_after_discovered_plugin_requirements() -> anyhow::Result<()> {
    let codex_home = TempDir::new()?;
    let plugin_root = codex_home
        .path()
        .join("plugins/cache")
        .join("test/sample/local");
    std::fs::create_dir_all(plugin_root.join(".codex-plugin"))?;
    std::fs::write(
        plugin_root.join(".codex-plugin/plugin.json"),
        r#"{"name":"sample"}"#,
    )?;
    std::fs::write(
        plugin_root.join(".mcp.json"),
        r#"{
  "mcpServers": {
    "sample": {
      "type": "http",
      "url": "https://sample.example/mcp"
    },
    "unlisted": {
      "type": "http",
      "url": "https://unlisted.example/mcp"
    }
  }
}"#,
    )?;
    std::fs::write(
        codex_home.path().join(CONFIG_TOML_FILE),
        r#"
[features]
plugins = true

[plugins."sample@test"]
enabled = true
"#,
    )?;

    let config = ConfigBuilder::default()
        .codex_home(codex_home.path().to_path_buf())
        .cloud_config_bundle(
            CloudConfigBundleFixture::loader_with_enterprise_requirement(
                r#"
[plugins."sample@test".mcp_servers.sample.identity]
url = "https://sample.example/mcp"
"#,
            ),
        )
        .build()
        .await?;
    let plugins_manager =
        plugins_manager_for_config(&config, auth_manager_from_optional_auth(/*auth*/ None));
    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    let configured_servers = mcp_config.mcp_server_catalog.configured_servers();

    assert_eq!(
        configured_servers
            .get("sample")
            .map(|server| (server.enabled, server.disabled_reason.clone())),
        Some((true, None))
    );
    assert_eq!(
        configured_servers
            .get("unlisted")
            .map(|server| (server.enabled, server.disabled_reason.clone())),
        Some((
            false,
            Some(McpServerDisabledReason::Requirements {
                source: RequirementSource::EnterpriseManaged {
                    id: "req_1".to_string(),
                    name: "Base requirements".to_string(),
                },
            })
        ))
    );

    let selected = http_mcp("https://selected.example/mcp");
    let mcp_config = config
        .to_mcp_config_with_plugin_registrations(
            &plugins_manager,
            [McpServerRegistration::from_selected_plugin(
                "unlisted".to_string(),
                McpPluginAttribution::new(
                    "selected-root".to_string(),
                    "Selected Plugin".to_string(),
                ),
                /*selection_order*/ 0,
                codex_config::DEFAULT_MCP_SERVER_ENVIRONMENT_ID,
                selected.clone(),
            )],
        )
        .await;

    assert_eq!(
        mcp_config
            .mcp_server_catalog
            .server(&codex_mcp::McpServerKey::in_environment(
                codex_config::DEFAULT_MCP_SERVER_ENVIRONMENT_ID,
                "unlisted",
            ))
            .map(|server| (server.source().clone(), server.config().clone())),
        Some((
            codex_mcp::McpServerSource::SelectedPlugin(McpPluginAttribution::new(
                "selected-root".to_string(),
                "Selected Plugin".to_string(),
            )),
            selected,
        ))
    );
    Ok(())
}

#[tokio::test]
async fn to_mcp_config_empty_mcp_requirements_disable_plugin_mcps() -> anyhow::Result<()> {
    let codex_home = TempDir::new()?;
    let plugin_root = codex_home
        .path()
        .join("plugins/cache")
        .join("test/sample/local");
    std::fs::create_dir_all(plugin_root.join(".codex-plugin"))?;
    std::fs::write(
        plugin_root.join(".codex-plugin/plugin.json"),
        r#"{"name":"sample"}"#,
    )?;
    std::fs::write(
        plugin_root.join(".mcp.json"),
        r#"{
  "mcpServers": {
    "sample": {
      "type": "http",
      "url": "https://sample.example/mcp"
    }
  }
}"#,
    )?;
    std::fs::write(
        codex_home.path().join(CONFIG_TOML_FILE),
        r#"
[features]
plugins = true

[plugins."sample@test"]
enabled = true
"#,
    )?;

    let config = ConfigBuilder::default()
        .codex_home(codex_home.path().to_path_buf())
        .cloud_config_bundle(
            CloudConfigBundleFixture::loader_with_enterprise_requirement(
                r#"
[mcp_servers]
"#,
            ),
        )
        .build()
        .await?;
    let plugins_manager =
        plugins_manager_for_config(&config, auth_manager_from_optional_auth(/*auth*/ None));
    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    let configured_servers = mcp_config.mcp_server_catalog.configured_servers();

    assert_eq!(
        configured_servers
            .get("sample")
            .map(|server| (server.enabled, server.disabled_reason.clone())),
        Some((
            false,
            Some(McpServerDisabledReason::Requirements {
                source: RequirementSource::EnterpriseManaged {
                    id: "req_1".to_string(),
                    name: "Base requirements".to_string(),
                },
            })
        ))
    );
    Ok(())
}

#[tokio::test]
async fn to_mcp_config_flows_mcp_tool_prefix_from_feature() -> std::io::Result<()> {
    let codex_home = TempDir::new()?;
    let mut config = Config::load_from_base_config_with_overrides(
        ConfigToml::default(),
        ConfigOverrides::default(),
        codex_home.abs(),
    )
    .await?;
    let plugins_manager =
        plugins_manager_for_config(&config, auth_manager_from_optional_auth(/*auth*/ None));

    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    assert!(mcp_config.prefix_mcp_tool_names);
    assert!(mcp_config.non_prefixed_mcp_tool_servers.is_empty());

    let _ = config.features.enable(Feature::NonPrefixedMcpToolNames);
    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    assert!(!mcp_config.prefix_mcp_tool_names);
    assert!(mcp_config.non_prefixed_mcp_tool_servers.is_empty());

    config.non_prefixed_mcp_tool_servers = Some(vec!["history".to_string(), "notes".to_string()]);
    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    assert!(mcp_config.prefix_mcp_tool_names);
    assert_eq!(
        mcp_config.non_prefixed_mcp_tool_servers,
        vec!["history".to_string(), "notes".to_string()]
    );

    let _ = config.features.disable(Feature::NonPrefixedMcpToolNames);
    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    assert!(mcp_config.prefix_mcp_tool_names);
    assert!(mcp_config.non_prefixed_mcp_tool_servers.is_empty());

    Ok(())
}

#[tokio::test]
async fn to_mcp_config_flows_mcp_2026_feature() -> std::io::Result<()> {
    let codex_home = TempDir::new()?;
    let mut config = Config::load_from_base_config_with_overrides(
        ConfigToml::default(),
        ConfigOverrides::default(),
        codex_home.abs(),
    )
    .await?;
    let plugins_manager =
        plugins_manager_for_config(&config, auth_manager_from_optional_auth(/*auth*/ None));

    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    assert_eq!(
        mcp_config.client.protocol_mode,
        codex_mcp::McpProtocolMode::Legacy,
    );

    let _ = config.features.enable(Feature::Mcp20260728);
    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    assert_eq!(
        mcp_config.client.protocol_mode,
        codex_mcp::McpProtocolMode::V20260728,
    );

    Ok(())
}

#[tokio::test]
async fn to_mcp_config_preserves_auth_elicitation_feature_from_config() -> std::io::Result<()> {
    let codex_home = TempDir::new()?;
    let mut config = Config::load_from_base_config_with_overrides(
        ConfigToml::default(),
        ConfigOverrides::default(),
        codex_home.abs(),
    )
    .await?;
    let plugins_manager =
        plugins_manager_for_config(&config, auth_manager_from_optional_auth(/*auth*/ None));

    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    assert_eq!(
        mcp_config.client.client_elicitation_capability,
        ElicitationCapability::new()
            .with_form(FormElicitationCapability::new())
            .with_url(UrlElicitationCapability::new())
    );

    let _ = config.features.disable(Feature::AuthElicitation);
    let mcp_config = config.to_mcp_config(&plugins_manager).await;
    assert_eq!(
        mcp_config.client.client_elicitation_capability,
        ElicitationCapability::default()
    );

    Ok(())
}

#[tokio::test]
async fn async_elastic_limits_are_shared_without_enabling_sync_capture() {
    let home = TempDir::new().unwrap();
    let shared = core_test_support::guardian::elastic_budget_config();
    let sections = core_test_support::guardian::elastic_sections_toml();
    let builtin = codex_guardian_context::ElasticBudgetConfig::built_in().unwrap();
    builtin.validate().unwrap();
    for (settings, sync, expected, legacy) in [
        (String::new(), false, &builtin, false),
        (
            format!(
                "async_elastic_sections = {}",
                toml::Value::try_from(&shared.sections).unwrap()
            ),
            false,
            &builtin,
            true,
        ),
        (
            format!("sync_elastic_budgeting = false\n{sections}"),
            false,
            &shared,
            false,
        ),
        (
            format!("sync_elastic_budgeting = true\n{sections}"),
            true,
            &shared,
            false,
        ),
    ] {
        let config = Config::load_from_base_config_with_overrides(
            toml::from_str(&format!(
                "[features.guardianv2]\nasync_elastic_budgeting = true\n{settings}"
            ))
            .unwrap(),
            ConfigOverrides {
                cwd: Some(home.path().to_path_buf()),
                ..Default::default()
            },
            home.abs(),
        )
        .await
        .unwrap();
        assert_eq!(
            config.guardian_async_elastic_budget.as_ref(),
            Some(expected)
        );
        assert_eq!(
            config.guardian_sync_elastic_budget.as_ref(),
            sync.then_some(expected)
        );
        assert_eq!(
            config
                .startup_warnings
                .iter()
                .any(|warning| warning.contains("async_elastic_sections")
                    && warning.contains("`sync_elastic_sections`")),
            legacy
        );
    }
}

#[test]
fn multi_agent_v2_default_usage_hints_use_configured_thread_cap() {
    let config_toml = toml::from_str(
        r#"[features.multi_agent_v2]
enabled = true
max_concurrent_threads_per_session = 17
"#,
    )
    .expect("multi-agent v2 config should parse");

    let config = resolve_multi_agent_v2_config(&config_toml);
    let concurrency_guidance = "There are 17 available concurrency slots, meaning that up to 17 agents can be active at once, including you.";
    let messages = ResolvedModelMessages::bundled().multi_agent();
    assert!(config.wait_agent_enabled);
    for wait_agent_enabled in [true, false] {
        let mut config = config.clone();
        config.wait_agent_enabled = wait_agent_enabled;
        let usage_hints = resolve_usage_hints(&config, messages);
        for hint in [usage_hints.root, usage_hints.subagent] {
            let hint = hint
                .expect("default usage hints should be present")
                .body()
                .expect_text();
            assert!(hint.contains(concurrency_guidance));
            assert_eq!(
                hint.contains("When calling `wait_agent`, prefer longer waits"),
                wait_agent_enabled
            );
        }
    }

    let mut empty_messages = messages;
    empty_messages.root = ResolvedMessage::Catalog("");
    empty_messages.subagent = ResolvedMessage::Catalog("");
    let usage_hints = resolve_usage_hints(&config, empty_messages);
    assert!(usage_hints.root.is_none() && usage_hints.subagent.is_none());
}

#[test_case::test_case(false; "native_tools")]
#[test_case::test_case(true; "native_tools_disabled")]
fn multi_agent_v2_model_override_exposure_preserves_configured_usage_hints(
    disable_native_tools: bool,
) {
    let config_toml = toml::from_str(
        r###"[features.multi_agent_v2]
enabled = true
root_agent_usage_hint_text = "## Plan tool\nRoot guidance."
subagent_usage_hint_text = "## Subagent tool\nSubagent guidance."
expose_spawn_agent_model_overrides = true
"###,
    )
    .expect("multi-agent v2 config should parse");

    let mut config = resolve_multi_agent_v2_config(&config_toml);
    config.disable_native_tools = disable_native_tools;
    assert!(config.expose_spawn_agent_model_overrides);
    assert_eq!(
        config.root_agent_usage_hint_text.as_deref(),
        Some("## Plan tool\nRoot guidance.")
    );
    assert_eq!(
        config.subagent_usage_hint_text.as_deref(),
        Some("## Subagent tool\nSubagent guidance.")
    );
    let mut messages = ResolvedModelMessages::bundled().multi_agent();
    messages.root = ResolvedMessage::Catalog("Catalog root base.");
    messages.subagent = ResolvedMessage::Catalog("Catalog subagent base.");
    let usage_hints = resolve_usage_hints(&config, messages);
    assert_eq!(
        (
            usage_hints.root.map(|hint| hint.body().expect_text()),
            usage_hints.subagent.map(|hint| hint.body().expect_text()),
        ),
        (
            Some("## Plan tool\nRoot guidance.".to_string()),
            Some("## Subagent tool\nSubagent guidance.".to_string()),
        )
    );
}

#[test]
fn multi_agent_v2_disabled_native_tools_retain_default_roles() {
    let mut config = resolve_multi_agent_v2_config(&ConfigToml::default());
    config.disable_native_tools = true;
    let mut messages = ResolvedModelMessages::bundled().multi_agent();
    for catalog_override in [false, true] {
        if catalog_override {
            messages.root = ResolvedMessage::Catalog("Catalog root base.");
            messages.subagent = ResolvedMessage::Catalog("Catalog subagent base.");
        }
        let usage_hints = resolve_usage_hints(&config, messages);
        assert!(usage_hints.root.is_some() && usage_hints.subagent.is_some());
    }
}

#[test]
fn multi_agent_v2_exposes_model_overrides_by_default() {
    let config_toml =
        toml::from_str(r#"[features.multi_agent_v2]"#).expect("multi-agent v2 config should parse");

    let mut config = resolve_multi_agent_v2_config(&config_toml);
    assert!(config.expose_spawn_agent_model_overrides);
    let messages = ResolvedModelMessages::bundled().multi_agent();
    let usage_hints = resolve_usage_hints(&config, messages);
    config.expose_spawn_agent_model_overrides = false;
    let usage_hints_without_model_overrides = resolve_usage_hints(&config, messages);

    for (hint, hint_without_model_overrides) in [
        (usage_hints.root, usage_hints_without_model_overrides.root),
        (
            usage_hints.subagent,
            usage_hints_without_model_overrides.subagent,
        ),
    ] {
        let hint = hint
            .expect("default usage hints should be present")
            .body()
            .expect_text();
        let hint_without_model_overrides = hint_without_model_overrides
            .expect("default usage hints should be present without model overrides")
            .body()
            .expect_text();

        let model_override_guidance = hint
            .strip_prefix(hint_without_model_overrides.as_str())
            .expect("model-override guidance should extend the base usage hint");
        for required_fragment in [
            "Full-history forks",
            "`fork_turns`",
            "`model`",
            "`reasoning_effort`",
        ] {
            assert!(
                model_override_guidance.contains(required_fragment),
                "model-override guidance should contain {required_fragment}"
            );
        }
    }
}

#[tokio::test]
async fn multi_agent_v2_empty_usage_hint_overrides_are_preserved() -> std::io::Result<()> {
    let codex_home = TempDir::new()?;
    std::fs::write(
        codex_home.path().join(CONFIG_TOML_FILE),
        r#"[features.multi_agent_v2]
enabled = true
root_agent_usage_hint_text = ""
subagent_usage_hint_text = ""
"#,
    )?;

    let config = ConfigBuilder::without_managed_config_for_tests()
        .codex_home(codex_home.path().to_path_buf())
        .fallback_cwd(Some(codex_home.path().to_path_buf()))
        .build()
        .await?;

    let mut messages = ResolvedModelMessages::bundled().multi_agent();
    messages.root = ResolvedMessage::Catalog("catalog root");
    messages.subagent = ResolvedMessage::Catalog("catalog subagent");
    let usage_hints = resolve_usage_hints(&config.multi_agent_v2, messages);
    assert_eq!(
        (
            config.multi_agent_v2.root_agent_usage_hint_text.as_deref(),
            config.multi_agent_v2.subagent_usage_hint_text.as_deref(),
            usage_hints.root,
            usage_hints.subagent,
        ),
        (Some(""), Some(""), None, None)
    );

    Ok(())
}

mod requirements_exec_policy_tests {
    use crate::exec_policy::load_exec_policy;
    use codex_config::ConfigLayerEntry;
    use codex_config::ConfigLayerSource;
    use codex_config::ConfigLayerStack;
    use codex_config::ConfigRequirements;
    use codex_config::ConfigRequirementsToml;
    use codex_config::ConfigRequirementsWithSources;
    use codex_config::RequirementSource;
    use codex_config::RequirementsExecPolicyDecisionToml;
    use codex_config::RequirementsExecPolicyParseError;
    use codex_config::RequirementsExecPolicyPatternTokenToml;
    use codex_config::RequirementsExecPolicyPrefixRuleToml;
    use codex_config::RequirementsExecPolicyToml;
    use codex_execpolicy::Decision;
    use codex_execpolicy::Evaluation;
    use codex_execpolicy::RuleMatch;
    use codex_utils_absolute_path::AbsolutePathBuf;
    use pretty_assertions::assert_eq;
    use std::path::Path;
    use tempfile::tempdir;
    use toml::Value as TomlValue;
    use toml::from_str;

    fn tokens(cmd: &[&str]) -> Vec<String> {
        cmd.iter().map(std::string::ToString::to_string).collect()
    }

    fn panic_if_called(_: &[String]) -> Decision {
        panic!("rule should match so heuristic should not be called");
    }

    fn config_stack_for_dot_codex_folder_with_requirements(
        dot_codex_folder: &Path,
        requirements: ConfigRequirements,
    ) -> ConfigLayerStack {
        let dot_codex_folder = AbsolutePathBuf::from_absolute_path(dot_codex_folder)
            .expect("absolute dot_codex_folder");
        let layer = ConfigLayerEntry::new(
            ConfigLayerSource::Project { dot_codex_folder },
            TomlValue::Table(Default::default()),
        );
        ConfigLayerStack::new(vec![layer], requirements, ConfigRequirementsToml::default())
            .expect("ConfigLayerStack")
    }

    fn requirements_from_toml(toml_str: &str) -> ConfigRequirements {
        let config: ConfigRequirementsToml = from_str(toml_str).expect("parse requirements toml");
        let mut with_sources = ConfigRequirementsWithSources::default();
        with_sources.merge_unset_fields(RequirementSource::Unknown, config);
        ConfigRequirements::try_from(with_sources).expect("requirements")
    }

    #[test]
    fn parses_single_prefix_rule_from_raw_toml() -> anyhow::Result<()> {
        let toml_str = r#"
prefix_rules = [
    { pattern = [{ token = "rm" }], decision = "forbidden" },
]
"#;

        let parsed: RequirementsExecPolicyToml = from_str(toml_str)?;

        assert_eq!(
            parsed,
            RequirementsExecPolicyToml {
                prefix_rules: vec![RequirementsExecPolicyPrefixRuleToml {
                    canonical_matching: false,
                    pattern: vec![RequirementsExecPolicyPatternTokenToml {
                        token: Some("rm".to_string()),
                        any_of: None,
                    }],
                    decision: Some(RequirementsExecPolicyDecisionToml::Forbidden),
                    justification: None,
                }],
            }
        );

        Ok(())
    }

    #[test]
    fn parses_multiple_prefix_rules_from_raw_toml() -> anyhow::Result<()> {
        let toml_str = r#"
prefix_rules = [
    { pattern = [{ token = "rm" }], decision = "forbidden" },
    { pattern = [{ token = "git" }, { any_of = ["push", "commit"] }], decision = "prompt", justification = "review changes before push or commit" },
]
"#;

        let parsed: RequirementsExecPolicyToml = from_str(toml_str)?;

        assert_eq!(
            parsed,
            RequirementsExecPolicyToml {
                prefix_rules: vec![
                    RequirementsExecPolicyPrefixRuleToml {
                        canonical_matching: false,
                        pattern: vec![RequirementsExecPolicyPatternTokenToml {
                            token: Some("rm".to_string()),
                            any_of: None,
                        }],
                        decision: Some(RequirementsExecPolicyDecisionToml::Forbidden),
                        justification: None,
                    },
                    RequirementsExecPolicyPrefixRuleToml {
                        canonical_matching: false,
                        pattern: vec![
                            RequirementsExecPolicyPatternTokenToml {
                                token: Some("git".to_string()),
                                any_of: None,
                            },
                            RequirementsExecPolicyPatternTokenToml {
                                token: None,
                                any_of: Some(vec!["push".to_string(), "commit".to_string()]),
                            },
                        ],
                        decision: Some(RequirementsExecPolicyDecisionToml::Prompt),
                        justification: Some("review changes before push or commit".to_string()),
                    },
                ],
            }
        );

        Ok(())
    }

    #[test]
    fn converts_rules_toml_into_internal_policy_representation() -> anyhow::Result<()> {
        let toml_str = r#"
prefix_rules = [
    { pattern = [{ token = "rm" }], decision = "forbidden" },
]
"#;

        let parsed: RequirementsExecPolicyToml = from_str(toml_str)?;
        let policy = parsed.to_policy()?;

        assert_eq!(
            policy.check(&tokens(&["rm", "-rf", "/tmp"]), &panic_if_called),
            Evaluation {
                decision: Decision::Forbidden,
                matched_rules: vec![RuleMatch::PrefixRuleMatch {
                    matched_prefix: tokens(&["rm"]),
                    decision: Decision::Forbidden,
                    resolved_program: None,
                    justification: None,
                }],
            }
        );

        Ok(())
    }

    #[test]
    fn head_any_of_expands_into_multiple_program_rules() -> anyhow::Result<()> {
        let toml_str = r#"
prefix_rules = [
    { pattern = [{ any_of = ["git", "hg"] }, { token = "status" }], decision = "prompt" },
]
"#;
        let parsed: RequirementsExecPolicyToml = from_str(toml_str)?;
        let policy = parsed.to_policy()?;

        assert_eq!(
            policy.check(&tokens(&["git", "status"]), &panic_if_called),
            Evaluation {
                decision: Decision::Prompt,
                matched_rules: vec![RuleMatch::PrefixRuleMatch {
                    matched_prefix: tokens(&["git", "status"]),
                    decision: Decision::Prompt,
                    resolved_program: None,
                    justification: None,
                }],
            }
        );
        assert_eq!(
            policy.check(&tokens(&["hg", "status"]), &panic_if_called),
            Evaluation {
                decision: Decision::Prompt,
                matched_rules: vec![RuleMatch::PrefixRuleMatch {
                    matched_prefix: tokens(&["hg", "status"]),
                    decision: Decision::Prompt,
                    resolved_program: None,
                    justification: None,
                }],
            }
        );

        Ok(())
    }

    #[test]
    fn missing_decision_is_rejected() -> anyhow::Result<()> {
        let toml_str = r#"
prefix_rules = [
    { pattern = [{ token = "rm" }] },
]
"#;

        let parsed: RequirementsExecPolicyToml = from_str(toml_str)?;
        let err = parsed.to_policy().expect_err("missing decision");

        assert!(matches!(
            err,
            RequirementsExecPolicyParseError::MissingDecision { rule_index: 0 }
        ));
        Ok(())
    }

    #[test]
    fn allow_decision_is_rejected() -> anyhow::Result<()> {
        let toml_str = r#"
prefix_rules = [
    { pattern = [{ token = "rm" }], decision = "allow" },
]
"#;

        let parsed: RequirementsExecPolicyToml = from_str(toml_str)?;
        let err = parsed.to_policy().expect_err("allow decision not allowed");

        assert!(matches!(
            err,
            RequirementsExecPolicyParseError::AllowDecisionNotAllowed { rule_index: 0 }
        ));
        Ok(())
    }

    #[test]
    fn empty_prefix_rules_is_rejected() -> anyhow::Result<()> {
        let toml_str = r#"
prefix_rules = []
"#;

        let parsed: RequirementsExecPolicyToml = from_str(toml_str)?;
        let err = parsed.to_policy().expect_err("empty prefix rules");

        assert!(matches!(
            err,
            RequirementsExecPolicyParseError::EmptyPrefixRules
        ));
        Ok(())
    }

    #[tokio::test]
    async fn loads_requirements_exec_policy_without_rules_files() -> anyhow::Result<()> {
        let temp_dir = tempdir()?;
        let requirements = requirements_from_toml(
            r#"
                [rules]
                prefix_rules = [
                    { pattern = [{ token = "rm" }], decision = "forbidden" },
                ]
            "#,
        );
        let config_stack =
            config_stack_for_dot_codex_folder_with_requirements(temp_dir.path(), requirements);

        let policy = load_exec_policy(&config_stack).await?;

        assert_eq!(
            policy.check_multiple([vec!["rm".to_string()]].iter(), &panic_if_called),
            Evaluation {
                decision: Decision::Forbidden,
                matched_rules: vec![RuleMatch::PrefixRuleMatch {
                    matched_prefix: vec!["rm".to_string()],
                    decision: Decision::Forbidden,
                    resolved_program: None,
                    justification: None,
                }],
            }
        );

        Ok(())
    }

    #[tokio::test]
    async fn merges_requirements_exec_policy_with_file_rules() -> anyhow::Result<()> {
        let temp_dir = tempdir()?;
        let policy_dir = temp_dir.path().join("rules");
        std::fs::create_dir_all(&policy_dir)?;
        std::fs::write(
            policy_dir.join("deny.rules"),
            r#"prefix_rule(pattern=["rm"], decision="forbidden")"#,
        )?;

        let requirements = requirements_from_toml(
            r#"
                [rules]
                prefix_rules = [
                    { pattern = [{ token = "git" }, { token = "push" }], decision = "prompt" },
                ]
            "#,
        );
        let config_stack =
            config_stack_for_dot_codex_folder_with_requirements(temp_dir.path(), requirements);

        let policy = load_exec_policy(&config_stack).await?;

        assert_eq!(
            policy.check_multiple([vec!["rm".to_string()]].iter(), &panic_if_called),
            Evaluation {
                decision: Decision::Forbidden,
                matched_rules: vec![RuleMatch::PrefixRuleMatch {
                    matched_prefix: vec!["rm".to_string()],
                    decision: Decision::Forbidden,
                    resolved_program: None,
                    justification: None,
                }],
            }
        );
        assert_eq!(
            policy.check_multiple(
                [vec!["git".to_string(), "push".to_string()]].iter(),
                &panic_if_called
            ),
            Evaluation {
                decision: Decision::Prompt,
                matched_rules: vec![RuleMatch::PrefixRuleMatch {
                    matched_prefix: vec!["git".to_string(), "push".to_string()],
                    decision: Decision::Prompt,
                    resolved_program: None,
                    justification: None,
                }],
            }
        );

        Ok(())
    }
}

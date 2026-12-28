use super::*;
use crate::exec_policy::ExecPolicyManager;
use crate::guardian::GUARDIAN_REVIEWER_NAME;
use crate::plugins::plugins_manager_for_config;
use crate::sandboxing::SandboxPermissions;
use crate::session::step_context::StepContext;
use crate::session::tests::update_turn_settings_for_test;
use crate::session::turn_context::NewTurnContextOptions;
use crate::test_support::models_manager_with_provider;
use crate::tools::context::ToolCallSource;
use crate::tools::context::ToolOutput;
use crate::tools::context::ToolPayload;
use codex_config::ConfigLayerEntry;
use codex_config::ConfigLayerSource;
use codex_config::ConfigRequirements;
use codex_config::ConfigRequirementsToml;
use codex_exec_server::EnvironmentManager;
use codex_execpolicy::Decision;
use codex_execpolicy::Evaluation;
use codex_execpolicy::Policy;
use codex_execpolicy::RuleMatch;
use codex_features::Feature;
use codex_model_provider::create_model_provider;
use codex_protocol::config_types::ApprovalsReviewer;
use codex_protocol::models::AdditionalPermissionProfile as PermissionProfile;
use codex_protocol::models::ContentItemKind;
use codex_protocol::models::NetworkPermissions;
use codex_protocol::models::ResponseInputItem;
use codex_protocol::permissions::NetworkSandboxPolicy;
use codex_protocol::protocol::AskForApproval;
use codex_protocol::request_permissions::PermissionGrantScope;
use codex_protocol::request_permissions::RequestPermissionProfile;
use codex_protocol::request_permissions::RequestPermissionsResponse;
use core_test_support::PathExt;
use core_test_support::TempDirExt;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::mount_sse_once;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use pretty_assertions::assert_eq;
use std::fs;
use std::sync::Arc;
use std::time::Duration;
use tempfile::tempdir;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

fn expect_text_output<T>(output: &T) -> String
where
    T: ToolOutput + ?Sized,
{
    let response = output.to_response_item(
        "call-guardian",
        &ToolPayload::Function {
            arguments: "{}".to_string(),
        },
    );
    match response {
        ResponseInputItem::FunctionCallOutput { output, .. }
        | ResponseInputItem::CustomToolCallOutput { output, .. } => {
            output.body.to_text().unwrap_or_default()
        }
        other => panic!("expected function output, got {other:?}"),
    }
}

async fn activate_turn_with_new_review_authority(session: &Arc<Session>) -> Arc<TurnContext> {
    let (current_turn, _) = session
        .new_turn_with_sub_id(
            "current-authority-turn".to_string(),
            SessionSettingsUpdate {
                step_settings: StepSettingsUpdate {
                    approval_policy: Some(AskForApproval::Never),
                    approvals_reviewer: Some(ApprovalsReviewer::AutoReview),
                    ..Default::default()
                },
                permission_profile: Some(codex_protocol::models::PermissionProfile::Disabled),
                ..Default::default()
            },
            NewTurnContextOptions::default(),
        )
        .await
        .expect("next turn should accept different approval authority");
    session
        .start_task(
            current_turn,
            Vec::new(),
            super::NeverEndingTask {
                kind: crate::state::TaskKind::Regular,
                listen_to_cancellation_token: true,
            },
        )
        .await;

    let (active_turn, _, _, _) = session
        .active_turn_context_and_strict_auto_review()
        .await
        .expect("next turn should have active review authority");
    assert_eq!(
        (
            active_turn.approval_policy(),
            active_turn.config.approvals_reviewer
        ),
        (AskForApproval::Never, ApprovalsReviewer::AutoReview)
    );
    active_turn
}

fn captured_step_with_user_reviewer(
    turn: &mut Arc<TurnContext>,
    admitted_policy: AskForApproval,
    captured_policy: AskForApproval,
) -> Arc<StepContext> {
    let config = Arc::make_mut(
        &mut Arc::get_mut(turn)
            .expect("turn should not be shared")
            .config,
    );
    config
        .permissions
        .approval_policy
        .set(admitted_policy)
        .expect("set admitted turn approval policy");
    config.approvals_reviewer = ApprovalsReviewer::AutoReview;

    let mut step = StepContext::for_test(Arc::clone(turn));
    let captured = Arc::get_mut(&mut step).expect("step context should not be shared");
    update_selected_settings_for_test(Arc::make_mut(&mut captured.settings), |selected| {
        selected
            .approval_policy
            .set(captured_policy)
            .expect("set captured approval policy");
        selected.approvals_reviewer = ApprovalsReviewer::User;
    });
    step
}

async fn next_exec_approval(
    events: &async_channel::Receiver<Event>,
) -> codex_protocol::protocol::ExecApprovalRequestEvent {
    timeout(Duration::from_secs(5), async {
        loop {
            if let EventMsg::ExecApprovalRequest(approval) =
                events.recv().await.expect("receive approval event").msg
            {
                break approval;
            }
        }
    })
    .await
    .expect("captured action should request user approval")
}

#[tokio::test]
async fn guardian_allows_exec_command_additional_permissions_requests_past_policy_validation() {
    let server = start_mock_server().await;
    let _request_log = mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-guardian"),
            ev_assistant_message(
                "msg-guardian",
                &serde_json::json!({
                    "risk_level": "low",
                    "user_authorization": "high",
                    "outcome": "allow",
                    "rationale": "The request only widens permissions for a benign local echo command.",
                })
                .to_string(),
            ),
            ev_completed("resp-guardian"),
        ]),
    )
    .await;

    let (mut session, mut turn_context_raw) = make_session_and_context().await;
    Arc::make_mut(&mut turn_context_raw.config)
        .permissions
        .approval_policy
        .set(AskForApproval::OnRequest)
        .expect("test setup should allow updating approval policy");
    session
        .features
        .enable(Feature::ExecPermissionApprovals)
        .expect("test setup should allow enabling request permissions");
    let mut config = (*turn_context_raw.config).clone();
    config
        .permissions
        .set_permission_profile(codex_protocol::models::PermissionProfile::Disabled)
        .expect("test setup should allow disabling the permission profile");
    let TurnEnvironmentState::Ready(environment) =
        &mut turn_context_raw.initial_environments.environments[0]
    else {
        panic!("primary environment should be ready");
    };
    environment.config_mut().permission_profile =
        config.permissions.permission_profile_state().snapshot();
    config
        .features
        .enable(Feature::GuardianApproval)
        .expect("test setup should allow enabling guardian approvals");
    config.model_provider.base_url = Some(format!("{}/v1", server.uri()));
    let config = Arc::new(config);
    let models_manager = models_manager_with_provider(
        config.codex_home.to_path_buf(),
        Arc::clone(&session.services.auth_manager),
        config.model_provider.clone(),
    );
    session.services.models_manager = models_manager;
    crate::guardian::test_host::install(&session, &config);
    turn_context_raw.config = Arc::clone(&config);
    turn_context_raw.provider = create_model_provider(
        config.model_provider.clone(),
        turn_context_raw.auth_manager.clone(),
    );
    let session = Arc::new(session);
    let turn_context = Arc::new(turn_context_raw);

    let handler = crate::tools::handlers::ExecCommandHandler::default();
    #[allow(deprecated)]
    let workdir = Some(turn_context.cwd.to_string_lossy().to_string());
    let step_context = StepContext::for_test(Arc::clone(&turn_context));
    let resp = handler
        .handle(ToolInvocation {
            session: Arc::clone(&session),
            turn: Arc::clone(&turn_context),
            step_context,
            cancellation_token: CancellationToken::new(),
            call_id: "test-call".to_string(),
            tool_name: codex_tools::ToolName::plain("exec_command"),
            source: crate::tools::context::ToolCallSource::Direct,
            native_call: None,
            environments: Default::default(),
            payload: ToolPayload::Function {
                arguments: serde_json::json!({
                    "cmd": "echo hi",
                    "login": false,
                    "workdir": workdir,
                    "sandbox_permissions": SandboxPermissions::WithAdditionalPermissions,
                    "additional_permissions": PermissionProfile {
                        network: Some(NetworkPermissions {
                            enabled: Some(true),
                        }),
                        file_system: None,
                    },
                    "justification": Some("test"),
                })
                .to_string(),
            },
        })
        .await;

    let output = expect_text_output(&resp.expect("expected Ok result"));
    assert!(output.contains("hi"));
}

#[tokio::test]
async fn strict_auto_review_turn_grant_forces_guardian_for_exec_command_policy_skip() {
    let server = start_mock_server().await;
    let guardian_request_log = mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("resp-guardian"),
            ev_assistant_message(
                "msg-guardian",
                &serde_json::json!({
                    "risk_level": "low",
                    "user_authorization": "high",
                    "outcome": "allow",
                    "rationale": "The command stays within the strict turn permission grant.",
                })
                .to_string(),
            ),
            ev_completed("resp-guardian"),
        ]),
    )
    .await;

    let (mut session, mut turn_context_raw) = make_session_and_context().await;
    session.record_granted_request_permissions_for_turn(
        &RequestPermissionsResponse {
            permissions: RequestPermissionProfile {
                network: Some(NetworkPermissions {
                    enabled: Some(true),
                }),
                ..Default::default()
            },
            scope: PermissionGrantScope::Turn,
            strict_auto_review: true,
        },
        codex_exec_server::LOCAL_ENVIRONMENT_ID,
        &turn_context_raw,
    );

    Arc::make_mut(&mut turn_context_raw.config)
        .permissions
        .approval_policy
        .set(AskForApproval::Never)
        .expect("test setup should allow updating approval policy");
    let mut config = (*turn_context_raw.config).clone();
    // Keep Never outside Full Access without requiring an OS sandbox for this routing test.
    config
        .permissions
        .set_permission_profile(codex_protocol::models::PermissionProfile::External {
            network: NetworkSandboxPolicy::Restricted,
        })
        .expect("test setup should allow external sandbox permissions");
    let TurnEnvironmentState::Ready(environment) =
        &mut turn_context_raw.initial_environments.environments[0]
    else {
        panic!("primary environment should be ready");
    };
    environment.config_mut().permission_profile =
        config.permissions.permission_profile_state().snapshot();
    config.approvals_reviewer = ApprovalsReviewer::User;
    config.model_provider.base_url = Some(format!("{}/v1", server.uri()));
    let config = Arc::new(config);
    let models_manager = models_manager_with_provider(
        config.codex_home.to_path_buf(),
        Arc::clone(&session.services.auth_manager),
        config.model_provider.clone(),
    );
    session.services.models_manager = models_manager;
    crate::guardian::test_host::install(&session, &config);
    turn_context_raw.config = Arc::clone(&config);
    turn_context_raw.provider = create_model_provider(
        config.model_provider.clone(),
        turn_context_raw.auth_manager.clone(),
    );
    let session = Arc::new(session);
    let turn_context = Arc::new(turn_context_raw);
    session
        .start_task(
            Arc::clone(&turn_context),
            Vec::new(),
            super::NeverEndingTask {
                kind: crate::state::TaskKind::Regular,
                listen_to_cancellation_token: true,
            },
        )
        .await;

    let handler = crate::tools::handlers::ExecCommandHandler::default();
    #[allow(deprecated)]
    let workdir = Some(turn_context.cwd.to_string_lossy().to_string());
    let step_context = StepContext::for_test(Arc::clone(&turn_context));
    let resp = handler
        .handle(ToolInvocation {
            session: Arc::clone(&session),
            turn: Arc::clone(&turn_context),
            step_context,
            cancellation_token: CancellationToken::new(),
            call_id: "strict-shell-command-call".to_string(),
            tool_name: codex_tools::ToolName::plain("exec_command"),
            source: ToolCallSource::Direct,
            native_call: None,
            environments: Default::default(),
            payload: ToolPayload::Function {
                arguments: serde_json::json!({
                    "cmd": "echo hi",
                    "login": false,
                    "workdir": workdir,
                })
                .to_string(),
            },
        })
        .await;

    let output = expect_text_output(&resp.expect("expected Ok result"));
    assert!(output.contains("hi"));
    let guardian_request = guardian_request_log.single_request();
    assert!(guardian_request.body_contains_text("echo hi"));
}

#[tokio::test]
async fn delayed_exec_command_uses_its_captured_authority_after_next_turn_starts() {
    let (mut session, mut action_turn, events) = make_session_and_context_with_rx().await;
    // Windows can allow safe echo commands without prompting when its sandbox is disabled.
    let mut exec_policy = Policy::empty();
    exec_policy
        .add_prefix_rule(
            &["echo".to_string(), "captured-action-authority".to_string()],
            Decision::Prompt,
        )
        .expect("test command should require approval");
    Arc::get_mut(&mut session)
        .expect("session should not be shared")
        .services
        .exec_policy = Arc::new(ExecPolicyManager::new(Arc::new(exec_policy)));
    let step_context = captured_step_with_user_reviewer(
        &mut action_turn,
        AskForApproval::Never,
        AskForApproval::OnRequest,
    );
    let current_turn = activate_turn_with_new_review_authority(&session).await;
    assert_ne!(action_turn.sub_id, current_turn.sub_id);

    let call_id = "delayed-captured-authority-shell-command";
    let command = "echo captured-action-authority";
    let handler = crate::tools::handlers::ExecCommandHandler::default();
    let invocation = handler.handle(ToolInvocation {
        session: Arc::clone(&session),
        turn: Arc::clone(&action_turn),
        step_context,
        cancellation_token: CancellationToken::new(),
        call_id: call_id.to_string(),
        tool_name: codex_tools::ToolName::plain("exec_command"),
        source: ToolCallSource::Direct,
        native_call: None,
        environments: Default::default(),
        payload: ToolPayload::Function {
            arguments: serde_json::json!({
                "cmd": command,
                "login": false,
                "sandbox_permissions": SandboxPermissions::RequireEscalated,
                "justification": "verify captured action authority",
            })
            .to_string(),
        },
    });
    let approve = async {
        let approval = next_exec_approval(&events).await;
        assert_eq!(approval.call_id, call_id);
        assert_eq!(approval.turn_id, action_turn.sub_id);
        assert!(approval.command.join(" ").contains(command));
        session
            .notify_approval(call_id, ReviewDecision::Approved)
            .await;
    };

    let (output, ()) = tokio::join!(invocation, approve);
    let output = output.expect("approved shell command should succeed");
    assert!(expect_text_output(output.as_ref()).contains("captured-action-authority"));
}

#[tokio::test]
async fn guardian_allows_unified_exec_additional_permissions_requests_past_policy_validation() {
    let (mut session, mut turn_context_raw) = make_session_and_context().await;
    Arc::make_mut(&mut turn_context_raw.config)
        .permissions
        .approval_policy
        .set(AskForApproval::OnRequest)
        .expect("test setup should allow updating approval policy");
    Arc::make_mut(&mut turn_context_raw.config)
        .features
        .enable(Feature::GuardianApproval)
        .expect("test setup should allow enabling guardian approvals");
    session
        .features
        .enable(Feature::ExecPermissionApprovals)
        .expect("test setup should allow enabling request permissions");
    let session = Arc::new(session);
    let turn_context = Arc::new(turn_context_raw);
    let step_context = StepContext::for_test(Arc::clone(&turn_context));

    let handler = ExecCommandHandler::default();
    let resp = handler
        .handle(ToolInvocation {
            session: Arc::clone(&session),
            turn: Arc::clone(&turn_context),
            step_context,
            cancellation_token: CancellationToken::new(),
            call_id: "exec-call".to_string(),
            tool_name: codex_tools::ToolName::plain("exec_command"),
            source: crate::tools::context::ToolCallSource::Direct,
            native_call: None,
            environments: Default::default(),
            payload: ToolPayload::Function {
                arguments: serde_json::json!({
                    "cmd": "echo hi",
                    "sandbox_permissions": SandboxPermissions::WithAdditionalPermissions,
                    "justification": "need additional sandbox permissions",
                })
                .to_string(),
            },
        })
        .await;

    let Err(FunctionCallError::RespondToModel(output)) = resp else {
        panic!("expected validation error result");
    };

    assert_eq!(
        output,
        "missing `additional_permissions`; provide at least one of `network` or `file_system` when using `with_additional_permissions`"
    );
}

#[tokio::test]
async fn compaction_initial_context_preserves_separate_guardian_developer_message() {
    let (session, mut turn_context) = make_session_and_context().await;
    update_turn_settings_for_test(&mut turn_context, |settings| {
        update_selected_settings_for_test(settings, |selected| {
            selected.reasoning_effort = Some(ReasoningEffortConfig::Persistent);
        });
    });
    let guardian_policy = "guardian policy".to_string();
    let guardian_source =
        SessionSource::SubAgent(SubAgentSource::Other(GUARDIAN_REVIEWER_NAME.to_string()));

    {
        let mut state = session.state.lock().await;
        state.session_configuration.session_source = guardian_source.clone();
    }
    turn_context.session_source = guardian_source;
    turn_context.developer_instructions = Some(guardian_policy.clone());
    let turn_context = Arc::new(turn_context);
    let step_context = StepContext::for_test(Arc::clone(&turn_context));
    let world_state = Arc::new(
        session
            .build_world_state_for_step(&step_context, /*new_window*/ true)
            .await
            .expect("world state should build"),
    );
    let (refreshed, _) = session
        .build_initial_context_with_world_state(&step_context, &world_state)
        .await;
    let refreshed = crate::context_manager::updates::merge_world_state_updates(refreshed);

    let developer_messages = refreshed
        .iter()
        .filter_map(|item| match item {
            ResponseItem::Message { role, content, .. } if role == "developer" => {
                crate::content_items_to_text(content).map(|text| {
                    (
                        text,
                        item.executed_tool_call_metadata()
                            .and_then(|metadata| metadata.content_item_kinds.clone()),
                    )
                })
            }
            _ => None,
        })
        .collect::<Vec<_>>();

    assert!(
        !developer_messages
            .iter()
            .any(|(message, _)| message.contains("<persistent_mode>")),
        "guardian context must not inherit persistent-mode proactivity"
    );
    assert!(developer_messages.len() >= 2);
    assert_eq!(
        developer_messages.last(),
        Some(&(
            guardian_policy,
            Some(vec![ContentItemKind("guardian.policy".to_string())]),
        ))
    );
}

#[tokio::test]
#[cfg(unix)]
async fn exec_command_allows_sticky_turn_permissions_without_inline_request_permissions_feature() {
    let (mut session, turn_context_raw) = make_session_and_context().await;
    session
        .features
        .enable(Feature::RequestPermissionsTool)
        .expect("test setup should allow enabling request permissions tool");
    turn_context_raw.record_granted_permissions(
        codex_exec_server::LOCAL_ENVIRONMENT_ID,
        PermissionProfile {
            network: Some(NetworkPermissions {
                enabled: Some(true),
            }),
            ..Default::default()
        },
        /*strict_auto_review*/ false,
    );
    let session = Arc::new(session);
    let turn_context = Arc::new(turn_context_raw);

    let handler = crate::tools::handlers::ExecCommandHandler::default();
    #[allow(deprecated)]
    let workdir = Some(turn_context.cwd.to_string_lossy().to_string());
    let step_context = StepContext::for_test(Arc::clone(&turn_context));
    let resp = handler
        .handle(ToolInvocation {
            session: Arc::clone(&session),
            turn: Arc::clone(&turn_context),
            step_context,
            cancellation_token: CancellationToken::new(),
            call_id: "sticky-turn-grant".to_string(),
            tool_name: codex_tools::ToolName::plain("exec_command"),
            source: crate::tools::context::ToolCallSource::Direct,
            native_call: None,
            environments: Default::default(),
            payload: ToolPayload::Function {
                arguments: serde_json::json!({
                    "cmd": "echo hi",
                    "login": false,
                    "workdir": workdir,
                })
                .to_string(),
            },
        })
        .await;

    match resp {
        Ok(output) => {
            let output = expect_text_output(&output);
            assert!(output.contains("hi"));
        }
        Err(FunctionCallError::RespondToModel(output)) => {
            assert!(
                !output.contains("additional permissions are disabled"),
                "sticky turn permissions should bypass inline validation: {output}"
            );
        }
        Err(err) => panic!("unexpected error: {err:?}"),
    }
}

#[tokio::test]
async fn guardian_subagent_does_not_inherit_parent_exec_policy_rules() {
    let codex_home = tempdir().expect("create codex home");
    let project_dir = tempdir().expect("create project dir");
    let rules_dir = project_dir.path().join("rules");
    fs::create_dir_all(&rules_dir).expect("create rules dir");
    fs::write(
        rules_dir.join("deny.rules"),
        r#"prefix_rule(pattern=["rm"], decision="forbidden")"#,
    )
    .expect("write policy file");

    let mut config = build_test_config(codex_home.path()).await;
    config.cwd = project_dir.abs();
    config.config_layer_stack = ConfigLayerStack::new(
        vec![ConfigLayerEntry::new(
            ConfigLayerSource::Project {
                dot_codex_folder: project_dir.path().abs(),
            },
            toml::Value::Table(Default::default()),
        )],
        ConfigRequirements::default(),
        ConfigRequirementsToml::default(),
    )
    .expect("config layer stack");

    let command = [vec!["rm".to_string()]];
    let parent_exec_policy = ExecPolicyManager::load(&config.config_layer_stack)
        .await
        .expect("load parent exec policy");
    assert_eq!(
        parent_exec_policy
            .current()
            .check_multiple(command.iter(), &|_| Decision::Allow),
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

    let auth_manager = AuthManager::from_auth_for_testing(CodexAuth::from_api_key("Test API Key"));
    let models_manager = models_manager_with_provider(
        config.codex_home.to_path_buf(),
        auth_manager.clone(),
        config.model_provider.clone(),
    );
    let plugins_manager = Arc::new(plugins_manager_for_config(
        &config,
        Arc::clone(&auth_manager),
    ));
    let skills_service = Arc::new(HostSkillsService::new(
        config.codex_home.clone(),
        /*bundled_skills_enabled*/ true,
    ));
    let mcp_manager = Arc::new(McpManager::new(Arc::clone(&plugins_manager)));
    let thread_store = Arc::new(codex_thread_store::LocalThreadStore::new(
        codex_thread_store::LocalThreadStoreConfig::from_config(&config),
        /*state_db*/ None,
    ));

    let mut thread_extension_init = codex_extension_api::ExtensionDataInit::default();
    thread_extension_init.insert(codex_extension_api::SessionIsolation::Isolated);
    let (session, io) = Session::spawn(SessionSpawnArgs {
        attached_thread: false,
        startup: None,
        config,
        request_country: Default::default(),
        prompt_cache_key: PromptCacheKey::default(),
        allow_provider_model_fallback: false,
        instructions: Default::default(),
        installation_id: "11111111-1111-4111-8111-111111111111".to_string(),
        auth_manager,
        runtime_auth: Default::default(),
        models_manager,
        git_root_discovery: Arc::default(),
        environment_manager: Arc::new(EnvironmentManager::default_for_tests()),
        skills_service,
        plugins_manager,
        mcp_manager,
        code_mode_session_provider: Arc::new(codex_code_mode::DisabledCodeModeSessionProvider),
        extensions: codex_extension_api::empty_extension_registry(),
        conversation_history: InitialHistory::New,
        resume_preparation: None,
        history_initialization: HistoryInitialization::New,
        disabled_plugin_ids: None,
        requested_history_mode: None,
        fork_persistence: ForkPersistence::Copied,
        session_source: SessionSource::SubAgent(SubAgentSource::Other(
            GUARDIAN_REVIEWER_NAME.to_string(),
        )),
        forked_from_thread_id: None,
        parent_thread_id: None,
        thread_source: None,
        originator: "test_originator".to_string(),
        agent_control: LocalAgentControl::default().into(),
        dynamic_tools: Vec::new(),
        inherited_environments: None,
        inherited_exec_policy: Some(Arc::new(parent_exec_policy)),
        parent_rollout_thread_trace: codex_rollout_trace::ThreadTraceContext::disabled(),
        user_shell_override: None,
        environment_requests: Vec::new(),
        thread_extension_init,
        turn_extension_init: Default::default(),
        client_mcp_extensions: ClientMcpExtensions::default(),
        reserved_thread_id: None,
        image_store: crate::thread_manager::passthrough_image_store(),
        thread_store,
        attestation_provider: None,
        external_time_provider: None,
        inherited_multi_agent_version: None,
        git_enrichment_policy: GitEnrichmentPolicy::Skip,
    })
    .await
    .expect("spawn guardian subagent");

    assert_eq!(
        session
            .services
            .exec_policy
            .current()
            .check_multiple(command.iter(), &|_| Decision::Allow),
        Evaluation {
            decision: Decision::Allow,
            matched_rules: vec![RuleMatch::HeuristicsRuleMatch {
                command: vec!["rm".to_string()],
                decision: Decision::Allow,
            }],
        }
    );
    drop(io);
}

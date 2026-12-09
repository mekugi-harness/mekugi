use std::sync::Arc;

use codex_analytics::PluginInstallRequestSource;
use codex_analytics::PluginInstallRequested;
use codex_analytics::PluginInstallRequestedPlugin;
use codex_analytics::build_track_events_context;
use codex_config::types::ToolSuggestDisabledTool;
use codex_core_plugins::remote::REMOTE_GLOBAL_MARKETPLACE_NAME;
use codex_mcp::CODEX_APPS_MCP_SERVER_NAME;
use codex_mcp::McpServerKey;
use codex_rmcp_client::ElicitationAction;
use codex_rmcp_client::ElicitationResponse;
use codex_tools::DiscoverableTool;
use codex_tools::DiscoverableToolAction;
use codex_tools::DiscoverableToolType;
use codex_tools::LIST_AVAILABLE_PLUGINS_TO_INSTALL_TOOL_NAME;
use codex_tools::REQUEST_PLUGIN_INSTALL_PERSIST_ALWAYS_VALUE;
use codex_tools::REQUEST_PLUGIN_INSTALL_PERSIST_KEY;
use codex_tools::REQUEST_PLUGIN_INSTALL_TOOL_NAME;
use codex_tools::RequestPluginInstallArgs;
use codex_tools::RequestPluginInstallResult;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use codex_tools::build_request_plugin_install_elicitation_request;
use codex_tools::filter_request_plugin_install_discoverable_tools_for_client;
use rmcp::model::RequestId;
use serde::Deserialize;
use serde_json::Value;
use tracing::warn;

use crate::config::edit::ConfigEdit;
use crate::config::edit::ConfigEditsBuilder;
use crate::function_tool::FunctionCallError;
use crate::tools::context::FunctionToolOutput;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::handlers::parse_arguments;
use crate::tools::handlers::request_plugin_install_spec::create_request_plugin_install_tool;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use crate::tools::router::ToolSuggestPresentation;

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct RecommendedPluginInstallArgs {
    #[serde(alias = "tool_id")]
    plugin_id: String,
    suggest_reason: String,
}

pub struct RequestPluginInstallHandler {
    discoverable_tools: Vec<DiscoverableTool>,
    presentation: ToolSuggestPresentation,
}

impl RequestPluginInstallHandler {
    pub(crate) fn new(
        discoverable_tools: Vec<DiscoverableTool>,
        presentation: ToolSuggestPresentation,
    ) -> Self {
        Self {
            discoverable_tools,
            presentation,
        }
    }
}

impl ToolExecutor<ToolInvocation> for RequestPluginInstallHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain(REQUEST_PLUGIN_INSTALL_TOOL_NAME)
    }

    fn spec(&self) -> ToolSpec {
        create_request_plugin_install_tool(self.presentation)
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        false
    }

    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(self.handle_call(invocation))
    }
}

impl RequestPluginInstallHandler {
    async fn handle_call(
        &self,
        invocation: ToolInvocation,
    ) -> Result<Box<dyn crate::tools::context::ToolOutput>, FunctionCallError> {
        let ToolInvocation {
            payload,
            session,
            step_context,
            call_id,
            ..
        } = invocation;
        let turn = Arc::clone(&step_context.turn);
        let mcp = &step_context.mcp;

        let arguments = match payload {
            ToolPayload::Function { arguments } => arguments,
            _ => {
                return Err(FunctionCallError::Fatal(format!(
                    "{REQUEST_PLUGIN_INSTALL_TOOL_NAME} handler received unsupported payload"
                )));
            }
        };

        if turn.root_capabilities_restricted {
            return Err(FunctionCallError::RespondToModel(
                "request_plugin_install can only be used by the root thread".to_string(),
            ));
        }

        let (requested_tool_id, requested_tool_type, suggest_reason) = match self.presentation {
            ToolSuggestPresentation::ListTool => {
                let args: RequestPluginInstallArgs = parse_arguments(&arguments)?;
                if args.action_type != DiscoverableToolAction::Install {
                    return Err(FunctionCallError::RespondToModel(
                        "plugin install requests currently support only action_type=\"install\""
                            .to_string(),
                    ));
                }
                (args.tool_id, Some(args.tool_type), args.suggest_reason)
            }
            ToolSuggestPresentation::RecommendationContext => {
                let args: RecommendedPluginInstallArgs = parse_arguments(&arguments)?;
                (args.plugin_id, None, args.suggest_reason)
            }
        };
        let suggest_reason = suggest_reason.trim();
        if suggest_reason.is_empty() {
            return Err(FunctionCallError::RespondToModel(
                "suggest_reason must not be empty".to_string(),
            ));
        }
        if (requested_tool_type == Some(DiscoverableToolType::Plugin)
            || self.presentation == ToolSuggestPresentation::RecommendationContext)
            && turn.app_server_client_name.as_deref() == Some("codex-tui")
        {
            return Err(FunctionCallError::RespondToModel(
                "plugin install requests are not available in codex-tui yet".to_string(),
            ));
        }

        let discoverable_tools = filter_request_plugin_install_discoverable_tools_for_client(
            self.discoverable_tools.clone(),
            turn.app_server_client_name.as_deref(),
        );

        let tool = discoverable_tools
            .into_iter()
            .find(|tool| {
                tool.id() == requested_tool_id
                    && match self.presentation {
                        ToolSuggestPresentation::ListTool => {
                            Some(tool.tool_type()) == requested_tool_type
                        }
                        ToolSuggestPresentation::RecommendationContext => {
                            matches!(tool, DiscoverableTool::Plugin(_))
                        }
                    }
            })
            .ok_or_else(|| {
                let (argument_name, source) = match self.presentation {
                    ToolSuggestPresentation::ListTool => (
                        "tool_id",
                        format!(
                            "the discoverable tools returned by {LIST_AVAILABLE_PLUGINS_TO_INSTALL_TOOL_NAME}"
                        ),
                    ),
                    ToolSuggestPresentation::RecommendationContext => (
                        "plugin_id",
                        format!(
                            "the plugins returned by {LIST_AVAILABLE_PLUGINS_TO_INSTALL_TOOL_NAME}"
                        ),
                    ),
                };
                FunctionCallError::RespondToModel(format!(
                    "{argument_name} must match one of {source}"
                ))
            })?;
        let install_auth = match &tool {
            DiscoverableTool::Plugin(plugin) if plugin.remote_plugin_id.is_some() => {
                session.services.auth_manager.auth().await
            }
            DiscoverableTool::Plugin(_) => None,
        };
        let install_auth = install_auth.as_ref();
        let tool = if self.presentation == ToolSuggestPresentation::RecommendationContext {
            let plugin_id = tool.id().to_string();
            let plugins_config = turn.config.plugins_config_input();
            match codex_core_plugins::hydrate_selected_recommended_plugin_install_metadata(
                &session
                    .services
                    .plugins_manager
                    .remote_plugin_service_config(&plugins_config),
                install_auth,
                tool,
            )
            .await
            {
                Ok(Some(tool)) => tool,
                Ok(None) => return Err(recommended_plugins_no_longer_available()),
                Err(err) => {
                    warn!(
                        plugin_id,
                        error = %err,
                        "failed to hydrate selected recommended plugin install metadata"
                    );
                    return Err(recommended_plugin_metadata_retryable());
                }
            }
        } else {
            tool
        };
        let tool_type = tool.tool_type();

        let suggestion_id = format!("request_plugin_install_{call_id}");
        let DiscoverableTool::Plugin(plugin) = &tool;
        let source = match self.presentation {
            ToolSuggestPresentation::ListTool => PluginInstallRequestSource::LegacyDiscovery,
            ToolSuggestPresentation::RecommendationContext => {
                PluginInstallRequestSource::EndpointRecommendation
            }
        };
        session
            .services
            .analytics_events_client
            .track_plugin_install_requested(
                build_track_events_context(
                    step_context.settings.model_info.slug.clone(),
                    session.thread_id.to_string(),
                    turn.sub_id.clone(),
                    turn.originator.clone(),
                    /*turn_metadata*/ None,
                ),
                PluginInstallRequested {
                    suggestion_id: suggestion_id.clone(),
                    plugins: vec![PluginInstallRequestedPlugin {
                        plugin_id: plugin.id.clone(),
                        remote_plugin_id: plugin.remote_plugin_id.clone(),
                        plugin_name: plugin.name.clone(),
                        connector_ids: plugin.app_connector_ids.clone(),
                    }],
                    source,
                },
            );

        let request =
            build_request_plugin_install_elicitation_request(suggest_reason, &tool, &suggestion_id);
        let request_id = RequestId::String(suggestion_id.into());
        let response = session
            .request_mcp_server_elicitation(
                turn.as_ref(),
                McpServerKey::unscoped(CODEX_APPS_MCP_SERVER_NAME),
                request_id,
                request,
            )
            .await;
        if let Some(response) = response.as_ref() {
            maybe_persist_disabled_install_request(&session, &turn, &tool, response).await;
        }
        let user_confirmed = response
            .as_ref()
            .is_some_and(|response| response.action == ElicitationAction::Accept);

        let completed = if user_confirmed {
            let _ = mcp;
            verify_request_plugin_install_completed(&session, &turn, &tool, install_auth).await
        } else {
            false
        };

        if completed {
            // Skills-only installs have no connector tools to refresh. Dirty discovery too,
            // so the next step can see the newly installed plugin and its skills.
            session.request_mcp_runtime_refresh(crate::McpRefreshReason::PluginInstalled);
        }

        let telemetry_tool_type = match tool_type {
            DiscoverableToolType::Connector => "connector",
            DiscoverableToolType::Plugin => "plugin",
        };
        let response_action = match response.as_ref().map(|response| &response.action) {
            Some(ElicitationAction::Accept) => "accept",
            Some(ElicitationAction::Decline) => "decline",
            Some(ElicitationAction::Cancel) => "cancel",
            Some(_) => "unknown",
            None => "unavailable",
        };
        step_context
            .session_telemetry
            .record_plugin_install_suggestion(
                telemetry_tool_type,
                tool.id(),
                tool.name(),
                response_action,
                user_confirmed,
                completed,
            );

        let content = serde_json::to_string(&RequestPluginInstallResult {
            completed,
            user_confirmed,
            tool_type,
            action_type: DiscoverableToolAction::Install,
            tool_id: tool.id().to_string(),
            tool_name: tool.name().to_string(),
            suggest_reason: suggest_reason.to_string(),
        })
        .map_err(|err| {
            FunctionCallError::Fatal(format!(
                "failed to serialize {REQUEST_PLUGIN_INSTALL_TOOL_NAME} response: {err}"
            ))
        })?;

        Ok(boxed_tool_output(FunctionToolOutput::from_text(
            content,
            Some(true),
        )))
    }
}

fn recommended_plugins_no_longer_available() -> FunctionCallError {
    FunctionCallError::RespondToModel(
        "The recommended plugins for this turn are no longer available.".to_string(),
    )
}

fn recommended_plugin_metadata_retryable() -> FunctionCallError {
    FunctionCallError::RespondToModel(
        "The selected recommended plugin could not be verified right now. Retry request_plugin_install with the same plugin_id.".to_string(),
    )
}

impl CoreToolRuntime for RequestPluginInstallHandler {}

async fn maybe_persist_disabled_install_request(
    session: &crate::session::session::Session,
    turn: &crate::session::turn_context::TurnContext,
    tool: &DiscoverableTool,
    response: &ElicitationResponse,
) {
    if !request_plugin_install_response_requests_persistent_disable(response) {
        return;
    }

    if let Err(err) = persist_disabled_install_request(&turn.config.codex_home, tool).await {
        warn!(
            error = %err,
            tool_id = tool.id(),
            "failed to persist disabled tool suggestion"
        );
        return;
    }

    session.reload_user_config_layer().await;
}

fn request_plugin_install_response_requests_persistent_disable(
    response: &ElicitationResponse,
) -> bool {
    if response.action != ElicitationAction::Decline {
        return false;
    }

    response
        .meta
        .as_ref()
        .and_then(Value::as_object)
        .and_then(|meta| meta.get(REQUEST_PLUGIN_INSTALL_PERSIST_KEY))
        .and_then(Value::as_str)
        == Some(REQUEST_PLUGIN_INSTALL_PERSIST_ALWAYS_VALUE)
}

async fn persist_disabled_install_request(
    codex_home: &codex_utils_absolute_path::AbsolutePathBuf,
    tool: &DiscoverableTool,
) -> anyhow::Result<()> {
    ConfigEditsBuilder::new(codex_home)
        .with_edits([ConfigEdit::AddToolSuggestDisabledTool(
            disabled_install_request(tool),
        )])
        .apply()
        .await
}

fn disabled_install_request(tool: &DiscoverableTool) -> ToolSuggestDisabledTool {
    match tool {
        DiscoverableTool::Plugin(plugin) => ToolSuggestDisabledTool::plugin(plugin.id.as_str()),
    }
}

async fn verify_request_plugin_install_completed(
    session: &Arc<crate::session::session::Session>,
    turn: &crate::session::turn_context::TurnContext,
    tool: &DiscoverableTool,
    install_auth: Option<&codex_login::CodexAuth>,
) -> bool {
    let current_auth = session.services.auth_manager.auth().await;
    let auth = current_auth.as_ref();
    match tool {
        DiscoverableTool::Plugin(plugin) => {
            if plugin.remote_plugin_id.is_some() {
                // The client can switch accounts while the install prompt is open.
                session
                    .services
                    .plugins_manager
                    .invalidate_recommendations_for_actors(
                        &turn.config.chatgpt_base_url,
                        install_auth.into_iter().chain(auth),
                    );
                refresh_remote_installed_plugins_cache_after_install(
                    session,
                    turn,
                    auth,
                    plugin.id.as_str(),
                )
                .await;
                return plugin.app_connector_ids.is_empty();
            }

            session.reload_user_config_layer().await;
            let config = session.get_config().await;
            verified_plugin_install_completed(
                plugin.id.as_str(),
                config.as_ref(),
                session.services.plugins_manager.as_ref(),
            )
        }
    }
}

async fn refresh_remote_installed_plugins_cache_after_install(
    session: &crate::session::session::Session,
    turn: &crate::session::turn_context::TurnContext,
    auth: Option<&codex_login::CodexAuth>,
    tool_id: &str,
) {
    let plugins_manager = &session.services.plugins_manager;
    let plugins_config = turn.config.plugins_config_input();
    if let Err(err) = plugins_manager
        .build_and_cache_remote_installed_plugin_marketplaces(
            &plugins_config,
            auth,
            &[REMOTE_GLOBAL_MARKETPLACE_NAME],
            /*on_effective_plugins_changed*/ None,
        )
        .await
    {
        warn!(
            "failed to refresh remote installed plugins cache after plugin install request for {tool_id}: {err:#}"
        );
    }
}

fn verified_plugin_install_completed(
    tool_id: &str,
    config: &crate::config::Config,
    plugins_manager: &codex_core_plugins::PluginsManager,
) -> bool {
    let plugins_input = config.plugins_config_input();
    plugins_manager
        .list_marketplaces_for_config(&plugins_input, &[], /*include_openai_curated*/ true)
        .ok()
        .into_iter()
        .flat_map(|outcome| outcome.marketplaces)
        .flat_map(|marketplace| marketplace.plugins.into_iter())
        .any(|plugin| plugin.id == tool_id && plugin.installed)
}

#[cfg(test)]
#[path = "request_plugin_install_tests.rs"]
mod tests;

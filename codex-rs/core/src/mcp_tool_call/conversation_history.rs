//! Narrow history tools backed by the parent's current MCP connection and authorization.
//! No executable binding or policy snapshot survives between calls. App approval gates fail closed.

use std::sync::Arc;
use std::sync::Weak;

use anyhow::Context;
use codex_features::Feature;
use codex_mcp::CODEX_APPS_MCP_SERVER_NAME;
use codex_mcp::McpBinding;
use codex_mcp::McpServerKey;
use codex_tools::FunctionCallError;
use codex_tools::ResponsesApiNamespace;
use codex_tools::ResponsesApiNamespaceTool;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolCall;
use codex_tools::ToolExecutor;
use codex_tools::ToolExecutorFuture;
use codex_tools::ToolExposure;
use codex_tools::ToolName;
use codex_tools::ToolOutput;
use codex_tools::ToolSpec;
use codex_tools::mcp_tool_to_responses_api_tool;

use crate::CodexThread;
use crate::session::session::Session;

use super::mcp_tool_metadata;

/// Exposes only history search/read. The caller owns exposure and the maximum output budget;
/// each invocation resolves the parent's live client, account, and app/tool policy again.
pub async fn conversation_history_tools(
    parent: &Arc<CodexThread>,
    max_output_tokens: usize,
) -> anyhow::Result<Vec<Arc<dyn for<'call> ToolExecutor<ToolCall<'call>>>>> {
    let binding = history_binding(&parent.session).await?;
    let mut tools = Vec::new();
    for name in ["search_messages", "read_messages"] {
        let raw_name = format!("user_message.{name}");
        let Some(prepared) = binding.prepare_call(
            &McpServerKey::unscoped(CODEX_APPS_MCP_SERVER_NAME),
            &raw_name,
        ) else {
            continue;
        };
        if !prepared.is_host_owned_apps() {
            continue;
        }
        let name = ToolName::namespaced("user_message", name);
        let function = mcp_tool_to_responses_api_tool(
            &name,
            &prepared.tool_info().tool,
            /*schema_max_bytes*/ None,
        )?;
        tools.push(Arc::new(HistoryTool {
            parent: Arc::downgrade(&parent.session),
            function,
            max_output_tokens,
        })
            as Arc<dyn for<'call> ToolExecutor<ToolCall<'call>>>);
    }
    Ok(tools)
}

async fn history_binding(parent: &Arc<Session>) -> anyhow::Result<Arc<McpBinding>> {
    let config = parent.get_config().await;
    anyhow::ensure!(
        config.features.enabled(Feature::Apps)
            && config
                .features
                .enabled(Feature::GuardianConversationHistoryTools),
        "Conversation history is disabled on the parent"
    );
    parent.refresh_mcp_if_dirty().await;
    parent
        .services
        .mcp_runtime
        .current_binding_for_call(&McpServerKey::unscoped(CODEX_APPS_MCP_SERVER_NAME))
        .await
        .context("Parent conversation history is unavailable")
}

struct HistoryTool {
    parent: Weak<Session>,
    function: ResponsesApiTool,
    max_output_tokens: usize,
}

impl<'call> ToolExecutor<ToolCall<'call>> for HistoryTool {
    fn tool_name(&self) -> ToolName {
        ToolName::namespaced("user_message", &self.function.name)
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        true
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec::Namespace(ResponsesApiNamespace {
            name: "user_message".to_owned(),
            description: "Search and read the owner's conversation history.".to_owned(),
            tools: vec![ResponsesApiNamespaceTool::Function(self.function.clone())],
        })
    }

    fn exposure(&self) -> ToolExposure {
        ToolExposure::DirectModelOnly
    }

    fn handle<'a>(&'a self, call: ToolCall<'call>) -> ToolExecutorFuture<'a>
    where
        'call: 'a,
    {
        Box::pin(async move {
            let result: anyhow::Result<Box<dyn ToolOutput>> = async {
                let parent = self.parent.upgrade().context("Parent thread has stopped")?;
                let binding = history_binding(&parent).await?;
                let raw_name = format!("user_message.{}", self.function.name);
                let prepared = binding
                    .prepare_call(
                        &McpServerKey::unscoped(CODEX_APPS_MCP_SERVER_NAME),
                        &raw_name,
                    )
                    .context("History tool is disabled or unavailable on the parent")?;
                anyhow::ensure!(
                    prepared.is_host_owned_apps(),
                    "History requires the parent's hosted Apps connection"
                );
                let arguments = serde_json::from_str(call.function_arguments()?)?;
                let _metadata = mcp_tool_metadata(
                    prepared.tool_info(),
                    prepared.plugin_id(),
                    Some(&arguments),
                )?;
                let _ = (raw_name, self.max_output_tokens);
                anyhow::bail!("MCP tool call blocked by app configuration");
            }
            .await;
            result.map_err(|error| FunctionCallError::RespondToModel(error.to_string()))
        })
    }
}

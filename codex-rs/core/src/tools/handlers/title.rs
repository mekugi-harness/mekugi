use super::multi_agents_common::agent_tool_output;
use super::parse_arguments;
use crate::function_tool::FunctionCallError;
use crate::tools::code_mode_mcp_contract;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use codex_protocol::items::TitleChangeItem;
use codex_protocol::items::TurnItem;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use futures::future::BoxFuture;

/// Thread-scoped host operation that persists and broadcasts a rename.
pub struct ThreadTitleWriter(
    pub Box<dyn Fn(String) -> BoxFuture<'static, Result<Option<String>, String>> + Send + Sync>,
);

pub(crate) struct Title;

impl ToolExecutor<ToolInvocation> for Title {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("title")
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        false
    }

    fn spec(&self) -> ToolSpec {
        code_mode_mcp_contract::title_tool_spec()
    }

    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(async move {
            invocation.session.record_invocations(
                "title",
                &invocation.call_id,
                [("tool.title".into(), 1)].into(),
            );
            let ToolPayload::Function { arguments } = &invocation.payload else {
                return Err(FunctionCallError::RespondToModel(
                    "expected a function call".into(),
                ));
            };
            let name = code_mode_mcp_contract::validate_title_args(parse_arguments(arguments)?)
                .map_err(FunctionCallError::RespondToModel)?;
            let writer = invocation
                .session
                .services
                .thread_extension_data
                .get::<ThreadTitleWriter>()
                .ok_or_else(|| {
                    FunctionCallError::RespondToModel("Thread rename unavailable".into())
                })?;
            let from = (writer.0)(name.clone())
                .await
                .map_err(FunctionCallError::RespondToModel)?;
            let item = TurnItem::TitleChange(TitleChangeItem {
                id: invocation.call_id,
                from,
                to: name,
            });
            invocation
                .session
                .emit_turn_item_started(&invocation.turn, &item)
                .await;
            invocation
                .session
                .emit_turn_item_completed(&invocation.turn, item)
                .await;
            Ok(agent_tool_output("title", "ok"))
        })
    }
}

impl CoreToolRuntime for Title {}

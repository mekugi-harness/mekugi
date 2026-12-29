use super::multi_agents_common::agent_tool_output;
use crate::function_tool::FunctionCallError;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::handlers::parse_arguments;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use codex_code_mode::SEND_MESSAGE_TO_USER_ASYNC_TOOL_NAME as TOOL_NAME;
use codex_code_mode::SendMessageToUserAsyncArgs;
use codex_protocol::items::AgentMessageContent;
use codex_protocol::items::AgentMessageDelivery;
use codex_protocol::items::AgentMessageItem;
use codex_protocol::items::TurnItem;
use codex_protocol::models::MessagePhase;
use codex_tools::ToolName;
use codex_tools::ToolSpec;

pub struct SendMessageToUserAsyncHandler;

impl ToolExecutor<ToolInvocation> for SendMessageToUserAsyncHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain(TOOL_NAME)
    }

    fn spec(&self) -> ToolSpec {
        codex_tools::code_mode_mcp_contract::send_message_to_user_async_tool_spec()
    }

    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(async move {
            let ToolInvocation {
                session,
                turn,
                call_id,
                payload,
                ..
            } = invocation;
            let ToolPayload::Function { arguments } = payload else {
                return Err(FunctionCallError::RespondToModel(format!(
                    "{TOOL_NAME} handler received unsupported payload"
                )));
            };
            let args: SendMessageToUserAsyncArgs = parse_arguments(&arguments)?;
            let (message, counts) = args
                .into_counted_message()
                .map_err(FunctionCallError::RespondToModel)?;

            session.record_invocations("async", &call_id, counts);
            let item = TurnItem::AgentMessage(AgentMessageItem {
                moderation: None,
                id: call_id,
                content: vec![AgentMessageContent::Text { text: message }],
                phase: Some(MessagePhase::FinalAnswer),
                memory_citation: None,
                delivery: Some(AgentMessageDelivery::Async),
                questions: None,
            });
            session.emit_turn_item_started(turn.as_ref(), &item).await;
            session.emit_turn_item_completed(turn.as_ref(), item).await;

            Ok(agent_tool_output(
                TOOL_NAME,
                serde_json::json!({"accepted":true}),
            ))
        })
    }
}

impl CoreToolRuntime for SendMessageToUserAsyncHandler {}

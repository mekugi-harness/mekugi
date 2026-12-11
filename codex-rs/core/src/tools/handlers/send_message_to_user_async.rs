use super::request_user_input_spec::AsyncUserToolNamespace;
use super::request_user_input_spec::SEND_MESSAGE_TO_USER_ASYNC_TOOL_NAME as TOOL_NAME;
use crate::function_tool::FunctionCallError;
use crate::tools::context::FunctionToolOutput;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::handlers::parse_arguments;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use codex_protocol::items::AgentMessageContent;
use codex_protocol::items::AgentMessageDelivery;
use codex_protocol::items::AgentMessageItem;
use codex_protocol::items::TurnItem;
use codex_protocol::models::MessagePhase;
use codex_tools::JsonSchema;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use serde::Deserialize;
use std::collections::BTreeMap;

pub struct SendMessageToUserAsyncHandler {
    namespace: AsyncUserToolNamespace,
}

impl SendMessageToUserAsyncHandler {
    pub(in crate::tools) fn new(namespace: AsyncUserToolNamespace) -> Self {
        Self { namespace }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SendMessageToUserAsyncArgs {
    message: String,
}

impl ToolExecutor<ToolInvocation> for SendMessageToUserAsyncHandler {
    fn tool_name(&self) -> ToolName {
        self.namespace.tool_name(TOOL_NAME)
    }

    fn spec(&self) -> ToolSpec {
        let properties = BTreeMap::from([(
            "message".to_string(),
            JsonSchema::string(Some(
                "The concise update, blocker, or answer to send to the user.".to_string(),
            )),
        )]);

        self.namespace.spec(ResponsesApiTool {
            name: TOOL_NAME.to_string(),
            description: "Send a concise update, critical blocker, direction-changing finding, or brief answer to a mid-turn user question or status request without ending the turn. The tool returns immediately without waiting for a reply. Do not send questions that need a reply (use request_user_input_async instead), and do not put the final answer here."
                .to_string(),
            strict: false,
            defer_loading: None,
            parameters: JsonSchema::object(
                properties,
                Some(vec!["message".to_string()]),
                /*additional_properties*/ Some(false.into()),
            ),
            output_schema: None,
        })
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
            let message = args.message.trim();
            if message.is_empty() {
                return Err(FunctionCallError::RespondToModel(
                    "message must not be empty".to_string(),
                ));
            }

            let item = TurnItem::AgentMessage(AgentMessageItem {
                moderation: None,
                id: call_id,
                content: vec![AgentMessageContent::Text {
                    text: message.to_string(),
                }],
                phase: Some(MessagePhase::FinalAnswer),
                memory_citation: None,
                delivery: Some(AgentMessageDelivery::Async),
                questions: None,
            });
            session.emit_turn_item_started(turn.as_ref(), &item).await;
            session.emit_turn_item_completed(turn.as_ref(), item).await;

            Ok(boxed_tool_output(FunctionToolOutput::from_text(
                r#"{"accepted":true}"#.to_string(),
                /*success*/ Some(true),
            )))
        })
    }
}

impl CoreToolRuntime for SendMessageToUserAsyncHandler {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_omits_commentary_and_requires_message() {
        let ToolSpec::Function(spec) =
            SendMessageToUserAsyncHandler::new(AsyncUserToolNamespace::Functions).spec()
        else {
            panic!("expected function spec");
        };
        assert_eq!(spec.name, "send_message_to_user_async");
        assert!(!spec.description.to_ascii_lowercase().contains("commentary"));
        assert!(spec.description.contains("request_user_input_async"));
    }
}

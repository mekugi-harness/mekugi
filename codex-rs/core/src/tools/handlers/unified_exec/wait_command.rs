use std::collections::HashSet;

use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::LiveActivityEvent;
use codex_protocol::protocol::LiveActivityKind;
use codex_tools::JsonToolOutput;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use serde::Deserialize;

use crate::function_tool::FunctionCallError;
use crate::tools::context::AbortedToolOutput;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::handlers::parse_arguments;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use crate::unified_exec::WaitMode;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitArgs {
    session_ids: Vec<i32>,
    #[serde(default)]
    wait_mode: WaitMode,
    max_output_tokens: Option<usize>,
}

pub struct WaitCommandHandler;

impl ToolExecutor<ToolInvocation> for WaitCommandHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("wait_command")
    }

    fn spec(&self) -> ToolSpec {
        super::super::shell_spec::create_wait_command_tool()
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        true
    }

    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(async move {
            let ToolPayload::Function { arguments } = &invocation.payload else {
                return Err(FunctionCallError::RespondToModel(
                    "Expected shell session IDs".into(),
                ));
            };
            let args: WaitArgs = parse_arguments(arguments)?;
            if args.session_ids.is_empty()
                || args.session_ids.iter().collect::<HashSet<_>>().len() != args.session_ids.len()
            {
                return Err(FunctionCallError::RespondToModel(
                    "Select one or more distinct shell sessions.".into(),
                ));
            }
            let manager = &invocation.session.services.unified_exec_manager;
            invocation
                .session
                .send_event(
                    invocation.step_context.turn.as_ref(),
                    EventMsg::LiveActivity(LiveActivityEvent::Started {
                        activity_id: invocation.call_id.clone(),
                        kind: LiveActivityKind::CommandWait,
                    }),
                )
                .await;
            let wait_result = tokio::select! {
                biased;
                _ = invocation.cancellation_token.cancelled() => {
                    None
                }
                result = manager.wait_commands(&args.session_ids, args.wait_mode, args.max_output_tokens) => {
                    Some(result.map_err(|err| FunctionCallError::RespondToModel(err.to_string())))
                }
            };
            invocation
                .session
                .send_event(
                    invocation.step_context.turn.as_ref(),
                    EventMsg::LiveActivity(LiveActivityEvent::Completed {
                        activity_id: invocation.call_id.clone(),
                    }),
                )
                .await;
            let completed = match wait_result {
                None => {
                    return Ok(boxed_tool_output(AbortedToolOutput {
                        message: "Shell wait interrupted.".into(),
                    }));
                }
                Some(result) => result?,
            };
            let mut results = Vec::with_capacity(completed.len());
            for (terminal, mut result) in completed {
                super::review_completion(
                    &invocation.session,
                    &invocation.step_context,
                    &terminal,
                    &result,
                )
                .await?;
                result.process_id = Some(terminal.process_id);
                results.push(result.command_value());
            }
            Ok(boxed_tool_output(JsonToolOutput::new(
                serde_json::json!({ "results": results }),
            )))
        })
    }
}

impl CoreToolRuntime for WaitCommandHandler {
    fn pauses_cell_deadline(&self) -> bool {
        true
    }
}

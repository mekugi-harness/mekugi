use std::collections::HashSet;

use codex_code_mode::CodeModeToolResult;
use codex_protocol::models::ResponseInputItem;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::LiveActivityEvent;
use codex_protocol::protocol::LiveActivityKind;
use codex_tools::ToolName;
use codex_tools::ToolOutput;
use codex_tools::ToolSpec;
use serde::Deserialize;

use crate::function_tool::FunctionCallError;
use crate::tools::context::AbortedToolOutput;
use crate::tools::context::ToolCallSource;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::handlers::parse_arguments;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use crate::unified_exec::ClaimedOutput;
use crate::unified_exec::CommandSelection;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WaitArgs {
    /// Distinct IDs, including earlier cells. Omit for this cell's uncollected sessions.
    #[schemars(length(min = 1))]
    session_ids: Option<Vec<i32>>,
    /// Combined completed output budget.
    pub(crate) max_output_tokens: Option<usize>,
}

impl WaitArgs {
    pub(crate) fn selection<'a>(
        &'a self,
        cell: Option<&'a str>,
    ) -> Result<CommandSelection<'a>, FunctionCallError> {
        match self.session_ids.as_deref() {
            Some(ids)
                if ids.is_empty() || ids.iter().collect::<HashSet<_>>().len() != ids.len() =>
            {
                Err(FunctionCallError::RespondToModel(
                    "Select one or more distinct shell sessions.".into(),
                ))
            }
            Some(ids) => Ok(CommandSelection::Ids(ids)),
            None => cell.map(CommandSelection::Cell).ok_or_else(|| {
                FunctionCallError::RespondToModel(
                    "Pass session_ids outside a JavaScript cell.".into(),
                )
            }),
        }
    }
}

pub struct WaitCommandHandler;

impl WaitCommandHandler {
    pub(crate) fn spec_with_steering(&self, steering: bool) -> ToolSpec {
        super::super::shell_spec::create_wait_command_tool(steering)
    }
}

impl ToolExecutor<ToolInvocation> for WaitCommandHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("wait_command")
    }

    fn spec(&self) -> ToolSpec {
        self.spec_with_steering(/*steering*/ true)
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
            let selection = args.selection(match &invocation.source {
                ToolCallSource::CodeMode { cell_id, .. } => Some(cell_id),
                _ => None,
            })?;
            let manager = &invocation.session.services.unified_exec_manager;
            let commands = manager.waited_commands(selection).await;
            invocation
                .session
                .send_event(
                    invocation.step_context.turn.as_ref(),
                    EventMsg::LiveActivity(LiveActivityEvent::Started {
                        activity_id: invocation.call_id.clone(),
                        kind: LiveActivityKind::CommandWait,
                        commands,
                    }),
                )
                .await;
            let steer = tokio_util::sync::CancellationToken::new();
            let _input_watch = invocation
                .session
                .input_queue
                .watch_user_input(
                    &invocation.session.active_turn,
                    &invocation.step_context.turn.sub_id,
                    steer.clone(),
                )
                .await;
            let wait_result = tokio::select! {
                biased;
                _ = invocation.cancellation_token.cancelled() => {
                    None
                }
                result = manager.wait_commands(selection, args.max_output_tokens, &steer) => {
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
            let observation =
                match wait_result.filter(|_| !invocation.cancellation_token.is_cancelled()) {
                    None => {
                        return Ok(boxed_tool_output(AbortedToolOutput {
                            message: "Shell wait interrupted.".into(),
                        }));
                    }
                    Some(result) => result?,
                };
            Ok(boxed_tool_output(observation))
        })
    }
}

// Keep the claims alive through PostToolUse. Constructing a hook payload or
// logging the result is not delivery: the hook may still block or be cancelled.
impl<T: ToolOutput> ToolOutput for ClaimedOutput<T> {
    fn log_output(&self) -> String {
        self.output.log_output()
    }

    fn success_for_logging(&self) -> bool {
        self.output.success_for_logging()
    }

    fn post_tool_use_response(
        &self,
        call_id: &str,
        payload: &ToolPayload,
    ) -> Option<serde_json::Value> {
        self.output.post_tool_use_response(call_id, payload)
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        let item = self.output.to_response_item(call_id, payload);
        self.acknowledge();
        item
    }

    fn code_mode_result(&self, payload: &ToolPayload) -> CodeModeToolResult {
        let result = self.output.code_mode_result(payload);
        self.acknowledge();
        result
    }
}

impl CoreToolRuntime for WaitCommandHandler {
    fn pauses_cell_deadline(&self) -> bool {
        true
    }
}

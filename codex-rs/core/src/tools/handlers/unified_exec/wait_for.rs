use crate::tools::handlers::wait_for_reminder;
use chrono::DateTime;
use chrono::Utc;
use codex_tools::code_mode_mcp_contract::validate_wait_reason;
use codex_tools::code_mode_mcp_contract::wait_deadline;
use std::collections::HashSet;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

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
pub(crate) struct WaitForArgs {
    /// Distinct IDs, including earlier cells. Untimed: omit for this cell's uncollected sessions.
    #[schemars(length(min = 1))]
    session_ids: Option<Vec<i32>>,
    /// Combined completed output budget.
    pub(crate) max_output_tokens: Option<usize>,
    /// Delay, e.g. 30s, 5m, 1h, 2d. Use after or at, not both.
    after: Option<String>,
    /// Future RFC 3339 timestamp with offset.
    #[schemars(with = "Option<String>")]
    at: Option<DateTime<Utc>>,
    /// Brief first-person next action (1–512 bytes).
    pub(crate) reason: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitForHandler {
    Commands,
    Reminders,
    Both,
}

pub(crate) enum WaitTarget<'a> {
    Commands(CommandSelection<'a>, Option<Instant>),
    Reminder(DateTime<Utc>),
}

impl WaitForArgs {
    pub(crate) fn target<'a>(
        &'a self,
        handler: WaitForHandler,
        cell: Option<&'a str>,
    ) -> Result<WaitTarget<'a>, FunctionCallError> {
        let now = Utc::now();
        let deadline = if self.after.is_some() || self.at.is_some() {
            let at = wait_deadline(self.after.as_deref(), self.at, self.reason.as_deref(), now)
                .map_err(FunctionCallError::RespondToModel)?;
            if self.session_ids.is_none() {
                if handler == WaitForHandler::Commands {
                    return Err(FunctionCallError::RespondToModel("Time-only reminders require a saved main thread on a managed daemon. Pass session_ids for a command deadline.".into()));
                }
                if self.max_output_tokens.is_some() {
                    return Err(FunctionCallError::RespondToModel(
                        "max_output_tokens requires commands.".into(),
                    ));
                }
                return Ok(WaitTarget::Reminder(at));
            }
            let duration = (at - now)
                .to_std()
                .map_err(|e| FunctionCallError::RespondToModel(e.to_string()))?;
            Some(Instant::now().checked_add(duration).ok_or_else(|| {
                FunctionCallError::RespondToModel("Wait deadline out of range.".into())
            })?)
        } else {
            validate_wait_reason(self.reason.as_deref())
                .map_err(FunctionCallError::RespondToModel)?;
            None
        };
        if handler == WaitForHandler::Reminders {
            return Err(FunctionCallError::RespondToModel(
                "Provide after or at without command arguments.".into(),
            ));
        }
        let selection = match self.session_ids.as_deref() {
            Some(ids)
                if ids.is_empty() || ids.iter().collect::<HashSet<_>>().len() != ids.len() =>
            {
                return Err(FunctionCallError::RespondToModel(
                    "Select one or more distinct shell sessions.".into(),
                ));
            }
            Some(ids) => CommandSelection::Ids(ids),
            None => CommandSelection::Cell(cell.ok_or_else(|| {
                FunctionCallError::RespondToModel(
                    "Pass session_ids outside a JavaScript cell.".into(),
                )
            })?),
        };
        Ok(WaitTarget::Commands(selection, deadline))
    }
}

impl ToolExecutor<ToolInvocation> for WaitForHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("wait_for")
    }

    fn spec(&self) -> ToolSpec {
        super::super::shell_spec::create_wait_for_tool(*self)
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
                    "Expected wait arguments".into(),
                ));
            };
            let args: WaitForArgs = parse_arguments(arguments)?;
            let cell = match &invocation.source {
                ToolCallSource::CodeMode { cell_id, .. } => Some(cell_id.as_str()),
                _ => None,
            };
            let target = args.target(*self, cell)?;
            let session = &invocation.session;
            let manager = &session.services.unified_exec_manager;
            let (kind, commands) = match target {
                WaitTarget::Commands(selection, _) => (
                    LiveActivityKind::CommandWait,
                    manager.waited_commands(selection).await,
                ),
                WaitTarget::Reminder(_) => (LiveActivityKind::ReminderWait, Vec::new()),
            };
            let turn = &invocation.step_context.turn;
            let steer = CancellationToken::new();
            let _input_watch = session
                .input_queue
                .watch_user_input(&session.active_turn, &turn.sub_id, steer.clone())
                .await;
            session
                .send_event(
                    turn,
                    EventMsg::LiveActivity(LiveActivityEvent::Started {
                        activity_id: invocation.call_id.clone(),
                        kind,
                        commands,
                        label: args.reason.clone(),
                    }),
                )
                .await;
            let result = match target {
                WaitTarget::Commands(selection, deadline) => tokio::select! {
                    biased;
                    _ = invocation.cancellation_token.cancelled() => None,
                    wait = manager.wait_commands(
                        selection, args.max_output_tokens, &steer, deadline,
                    ) => Some(wait.map(boxed_tool_output)
                        .map_err(|err| FunctionCallError::RespondToModel(err.to_string()))),
                },
                // Finish registration and publish its receipt together. Only the
                // live waiter is interruptible, not the durable commitment.
                WaitTarget::Reminder(at) if !invocation.cancellation_token.is_cancelled() => {
                    Some(wait_for_reminder(&invocation, at, args.reason.as_deref(), &steer).await)
                }
                WaitTarget::Reminder(_) => None,
            };
            session
                .send_event(
                    turn,
                    EventMsg::LiveActivity(LiveActivityEvent::Completed {
                        activity_id: invocation.call_id.clone(),
                    }),
                )
                .await;
            result
                .filter(|_| !invocation.cancellation_token.is_cancelled())
                .unwrap_or_else(|| {
                    Ok(boxed_tool_output(AbortedToolOutput {
                        message: "Wait interrupted.".into(),
                    }))
                })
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

impl CoreToolRuntime for WaitForHandler {
    fn with_updated_hook_input(
        &self,
        invocation: ToolInvocation,
        updated_input: serde_json::Value,
    ) -> Result<ToolInvocation, FunctionCallError> {
        // Code Mode has already armed the observation policy. A hook can
        // change a duration, but not switch policies or create an alarm.
        if let Some(original) = self.pre_tool_use_payload(&invocation) {
            let timed =
                |args: &serde_json::Value| !args["after"].is_null() || !args["at"].is_null();
            let input = &original.tool_input;
            if timed(input) != timed(&updated_input)
                || (timed(input)
                    && input["session_ids"].is_null() != updated_input["session_ids"].is_null())
            {
                return Err(FunctionCallError::RespondToModel(
                    "PreToolUse cannot switch between ordinary waits, timed command waits and reminders.".into(),
                ));
            }
        }
        crate::tools::registry::with_updated_function_input(invocation, updated_input)
    }

    fn pauses_cell_deadline(&self) -> bool {
        true
    }

    // Let the handler finish publishing a committed reminder's receipt,
    // detach the waiter and close its activity before dispatch returns.
    fn finishes_on_cancellation(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[path = "wait_for_tests.rs"]
mod tests;

use crate::function_tool::FunctionCallError;
use crate::tools::context::AbortedToolOutput;
use crate::tools::context::ToolEnvironments;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::handlers::parse_arguments;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::LiveEnvironmentResolver;
use crate::tools::registry::PostToolUsePayload;
use crate::tools::registry::PreToolUsePayload;
use crate::tools::registry::ToolExecutor;
use crate::tools::sandboxing::ToolError;
use crate::unified_exec::ClaimedOutput;
use crate::unified_exec::UnifiedExecContext;
use crate::unified_exec::UnifiedExecError;
use crate::unified_exec::WriteStdinInteractionEvent;
use crate::unified_exec::WriteStdinRequest;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use serde::Deserialize;

use super::super::shell_spec::create_write_stdin_tool;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteStdinArgs {
    #[serde(rename = "session_id")]
    _session_id: i32,
    chars: String,
    max_output_tokens: Option<usize>,
}

impl WriteStdinArgs {
    fn parse(payload: &ToolPayload) -> Result<Self, FunctionCallError> {
        let ToolPayload::Function { arguments } = payload else {
            return Err(FunctionCallError::RespondToModel(
                "write_stdin handler received unsupported payload".to_string(),
            ));
        };
        let args: Self = parse_arguments(arguments)?;
        if args.chars.is_empty() {
            return Err(FunctionCallError::RespondToModel(
                "Send nonempty chars or use wait_command for completion.".into(),
            ));
        }
        Ok(args)
    }
}

pub struct WriteStdinHandler;

impl ToolExecutor<ToolInvocation> for WriteStdinHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("write_stdin")
    }

    fn spec(&self) -> ToolSpec {
        create_write_stdin_tool()
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        true
    }

    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(self.handle_call(invocation))
    }
}

impl WriteStdinHandler {
    async fn handle_call(
        &self,
        invocation: ToolInvocation,
    ) -> Result<Box<dyn crate::tools::context::ToolOutput>, FunctionCallError> {
        let ToolInvocation {
            session,
            turn,
            step_context,
            cancellation_token,
            call_id,
            payload,
            environments,
            ..
        } = &invocation;

        let ToolEnvironments::Terminal(terminal) = environments else {
            return Err(FunctionCallError::Fatal(
                "write_stdin requires a terminal session".to_string(),
            ));
        };
        let args = WriteStdinArgs::parse(payload)?;
        let context = UnifiedExecContext::new(
            session.clone(),
            step_context.clone(),
            cancellation_token.clone(),
            call_id.clone(),
        );
        let started = std::time::Instant::now();
        // Claim before the write can cause exit. A live batch, error or
        // cancelled call drops the claim without suppressing the notice.
        let claim = terminal.claim_delivery();
        let result = session
            .services
            .unified_exec_manager
            .write_stdin(
                &context,
                WriteStdinRequest {
                    terminal,
                    input: &args.chars,
                    max_output_tokens: args.max_output_tokens,
                    truncation_policy: context
                        .step_context
                        .settings
                        .model_info
                        .truncation_policy
                        .into(),
                    interaction_event: Some(WriteStdinInteractionEvent { session, turn }),
                },
            )
            .await;
        let response = match result {
            Ok(response) => response,
            Err(UnifiedExecError::Cancelled) => {
                let secs = started.elapsed().as_secs_f32().max(0.1);
                return Ok(boxed_tool_output(AbortedToolOutput::user(secs)));
            }
            Err(err) => {
                let message = match err {
                    UnifiedExecError::StdinApproval(ToolError::Rejected(reason)) => {
                        format!("write_stdin rejected: {reason}")
                    }
                    UnifiedExecError::StdinApproval(ToolError::Codex(err)) => {
                        format!("write_stdin approval failed: {err}")
                    }
                    err => format!("write_stdin failed: {err}"),
                };
                return Err(FunctionCallError::RespondToModel(message));
            }
        };

        if response.process_id.is_some() {
            return Ok(boxed_tool_output(response));
        }
        super::review_completion(session, step_context, terminal, &response).await?;
        Ok(boxed_tool_output(ClaimedOutput {
            output: response,
            claims: vec![claim],
        }))
    }
}

impl CoreToolRuntime for WriteStdinHandler {
    fn live_environment_resolver(&self) -> Option<LiveEnvironmentResolver> {
        Some(super::terminal_session_for_input)
    }

    fn matches_kind(&self, payload: &ToolPayload) -> bool {
        matches!(payload, ToolPayload::Function { .. })
    }

    fn pre_tool_use_payload(&self, _invocation: &ToolInvocation) -> Option<PreToolUsePayload> {
        // The original command already ran PreToolUse as Bash.
        None
    }
    fn post_tool_use_payload(
        &self,
        _invocation: &ToolInvocation,
        _result: &dyn crate::tools::context::ToolOutput,
    ) -> Option<PostToolUsePayload> {
        // review_completion shares the original Bash decision with wait_command.
        None
    }
}

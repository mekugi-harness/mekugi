use serde::Deserialize;

use crate::function_tool::FunctionCallError;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolOutput;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::PostToolUsePayload;
use crate::tools::registry::PreToolUsePayload;
use crate::tools::registry::ToolExecutor;
use codex_code_mode::RuntimeResponse;
use codex_extension_api::CodeModeCellTiming;
use codex_tools::ToolName;
use codex_tools::ToolSpec;

use super::DEFAULT_WAIT_YIELD_TIME_MS;
use super::ExecContext;
use super::WAIT_TOOL_NAME;
use super::clamp_code_mode_max_output_tokens;
use super::handle_runtime_response_with_usage;
use super::telemetry::CodeModeToolCallGuard;
use super::telemetry::trace_id;
use super::wait_spec::create_wait_tool;

pub struct CodeModeWaitHandler {
    spec: ToolSpec,
}

#[derive(Debug, Deserialize)]
struct ExecWaitArgs {
    cell_id: String,
    #[serde(default = "default_wait_yield_time_ms")]
    yield_time_ms: u64,
    #[serde(default)]
    max_tokens: Option<usize>,
    #[serde(default)]
    terminate: bool,
}

fn default_wait_yield_time_ms() -> u64 {
    DEFAULT_WAIT_YIELD_TIME_MS
}

fn parse_arguments<T>(arguments: &str) -> Result<T, FunctionCallError>
where
    T: for<'de> Deserialize<'de>,
{
    serde_json::from_str(arguments).map_err(|err| {
        FunctionCallError::RespondToModel(format!("failed to parse function arguments: {err}"))
    })
}

impl ToolExecutor<ToolInvocation> for CodeModeWaitHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain(WAIT_TOOL_NAME)
    }

    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(self.handle_call(invocation))
    }
}

impl CodeModeWaitHandler {
    pub(crate) fn new(
        description_override: Option<&str>,
        parameters_override: Option<&str>,
    ) -> Self {
        Self {
            spec: create_wait_tool(description_override, parameters_override),
        }
    }

    // Default to interrupted if this future is dropped; telemetry::CodeModeToolCallGuard::finish
    // overwrites this handler's captured span on explicit success or failure, including early errors.
    #[tracing::instrument(
        name = "code_mode.handler.wait",
        level = "info",
        skip_all,
        fields(
            conversation.id = %invocation.session.thread_id,
            turn_id = invocation.turn.sub_id.as_str(),
            call_id = trace_id(&invocation.call_id),
            cell.id = tracing::field::Empty,
            outcome = "interrupted",
        )
    )]
    async fn handle_call(
        &self,
        invocation: ToolInvocation,
    ) -> Result<Box<dyn crate::tools::context::ToolOutput>, FunctionCallError> {
        let handler_span = tracing::Span::current();
        let ToolInvocation {
            session,
            turn,
            step_context,
            call_id,
            tool_name,
            payload,
            ..
        } = invocation;

        let mut telemetry = CodeModeToolCallGuard::new(
            &session,
            turn.sub_id.clone(),
            call_id.clone(),
            WAIT_TOOL_NAME,
            handler_span,
        );
        let result = match payload {
            ToolPayload::Function { arguments }
                if tool_name.is_default_namespace()
                    && tool_name.name.as_str() == WAIT_TOOL_NAME =>
            {
                let args: ExecWaitArgs = parse_arguments(&arguments).inspect_err(|_error| {
                    telemetry.finish(/*success*/ false);
                })?;
                let exec = ExecContext { session, turn };
                let service = &exec.session.services.code_mode_service;
                let started_at = std::time::Instant::now();
                telemetry.cell_id = Some(args.cell_id.clone());
                let cell_id = codex_code_mode::CellId::new(args.cell_id);
                let max_output_tokens = clamp_code_mode_max_output_tokens(
                    &step_context.settings.model_info,
                    args.max_tokens,
                    exec.turn.config.code_mode.experimental_show_cell_overhead,
                );
                exec.session
                    .feature_history
                    .count(&exec.turn.sub_id, "wait", 1);
                let wait_response = if args.terminate {
                    service
                        .terminate(codex_code_mode::TerminateRequest {
                            cell_id: cell_id.clone(),
                            max_output_tokens,
                        })
                        .await
                } else {
                    service
                        .wait(
                            codex_code_mode::WaitRequest {
                                cell_id: cell_id.clone(),
                                yield_time_ms: args.yield_time_ms,
                                max_output_tokens,
                            },
                            step_context.preempt.clone(),
                        )
                        .await
                };
                let wait_response = match wait_response {
                    Ok(response) => response,
                    Err(mut error) => {
                        telemetry.finish(/*success*/ false);
                        // A busy wait leaves its cell running. A broken lease
                        // closes the delegate and starts rollback.
                        if service
                            .cell_journal(&cell_id)
                            .is_some_and(|journal| journal.is_settling())
                            && let Some(status) = service.clear_cell_fs(&cell_id).await
                        {
                            error.push('\n');
                            error.push_str(&status);
                        }
                        return Err(FunctionCallError::RespondToModel(error));
                    }
                };
                let mut runs = super::command_runs::Receipts::new();
                if let codex_code_mode::WaitOutcome::LiveCell(response) = &wait_response {
                    // Dispatch already records failed waits. Re-parsing {"cell_id": 5} during
                    // replay used to abort the whole trace, and even a valid string can name
                    // a closed cell. Only the host can confirm which cell this wait reached.
                    let runtime_cell_id = match response {
                        RuntimeResponse::Yielded { cell_id, .. }
                        | RuntimeResponse::Terminated { cell_id, .. }
                        | RuntimeResponse::Result { cell_id, .. } => cell_id,
                    };
                    let cell_trace = exec
                        .session
                        .services
                        .rollout_thread_trace
                        .code_cell_trace_context(
                            exec.turn.sub_id.as_str(),
                            runtime_cell_id.as_str(),
                        );
                    cell_trace.record_wait_target(&call_id);
                    tracing::Span::current().record("cell.id", trace_id(runtime_cell_id.as_str()));
                    telemetry.cell_id = Some(runtime_cell_id.to_string());
                    exec.session
                        .services
                        .executed_tool_calls
                        .register_cell(runtime_cell_id, &call_id);
                    if !matches!(response, RuntimeResponse::Yielded { .. }) {
                        exec.session
                            .services
                            .executed_tool_calls
                            .mark_terminal_capture_output(runtime_cell_id, &call_id);
                        telemetry.record_cell_timing(
                            runtime_cell_id,
                            CodeModeCellTiming::WaitFinished {
                                result_buffered_for: wait_response
                                    .result_buffered_for()
                                    .unwrap_or_default(),
                            },
                        );
                        cell_trace.record_ended(response);
                        service.finish_cell_dispatch(runtime_cell_id);
                    }
                    runs = service.take_run_receipts(runtime_cell_id);
                } else {
                    telemetry.record_cell_timing(&cell_id, CodeModeCellTiming::CellUnavailable);
                }
                if let Some(code_mode_host_duration) = wait_response.code_mode_host_duration() {
                    telemetry.record_code_mode_host_duration(code_mode_host_duration);
                }
                exec.wait_for_elicitations().await;
                let wall_time = wait_response
                    .code_mode_host_duration()
                    .unwrap_or_else(|| started_at.elapsed());
                let response: RuntimeResponse = wait_response.into();
                let recovery_hint = service
                    .recovery
                    .observe(None, &response, || super::recovery_workspace(&step_context));
                let fs_receipt = service.finish_cell_fs(&exec, &response).await;
                super::emit_media_items(&exec, &call_id, &response).await;
                let context_window_id = exec.session.current_window_id().await;
                let cd_nudge_hint = service.finish_cell_cd_nudge(
                    &cell_id,
                    &response,
                    &step_context,
                    &context_window_id,
                );
                step_context.request_cd(&call_id, &response);
                let (output, figure_usage) = handle_runtime_response_with_usage(
                    &step_context.settings.model_info,
                    response,
                    max_output_tokens,
                    service.output_truncation(),
                    wall_time,
                    exec.turn.config.code_mode.experimental_show_cell_overhead,
                    Some(&codex_utils_output_truncation::truncated_output_dir(
                        &crate::exec_env::session_tmp_path(exec.session.session_id()),
                    )),
                    fs_receipt,
                    runs,
                    recovery_hint,
                    cd_nudge_hint,
                );
                super::record_code_mode_figure_use(&exec, &call_id, figure_usage);
                Ok(boxed_tool_output(output))
            }
            _ => Err(FunctionCallError::RespondToModel(format!(
                "{WAIT_TOOL_NAME} expects JSON arguments"
            ))),
        };
        telemetry.finish(
            result
                .as_ref()
                .is_ok_and(codex_tools::ToolOutput::success_for_logging),
        );
        result
    }
}

impl CoreToolRuntime for CodeModeWaitHandler {
    fn pre_tool_use_payload(&self, _invocation: &ToolInvocation) -> Option<PreToolUsePayload> {
        // Code-mode `wait` is runtime control for an existing code cell, not a
        // standalone user action. Tool calls made from code mode still flow
        // through normal dispatch, but hooks should not block or rewrite the
        // wait loop itself.
        None
    }

    fn post_tool_use_payload(
        &self,
        _invocation: &ToolInvocation,
        _result: &dyn ToolOutput,
    ) -> Option<PostToolUsePayload> {
        // The wait result feeds code-mode control flow, so do not let
        // PostToolUse replace it with model-facing hook feedback.
        None
    }
}

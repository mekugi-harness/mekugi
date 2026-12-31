use crate::function_tool::FunctionCallError;
use crate::maybe_emit_implicit_skill_invocation;
use crate::tools::context::ExecCommandToolOutput;
use crate::tools::context::ToolCallSource;
use crate::tools::context::ToolEnvironments;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::handlers::ToolEnvironmentArgs;
use crate::tools::handlers::function_tool_environment;
use crate::tools::handlers::parse_arguments;
use crate::tools::handlers::rewrite_function_string_argument;
use crate::tools::handlers::selected_executor;
use crate::tools::handlers::updated_hook_command;
use crate::tools::hook_names::HookToolName;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::PostToolUsePayload;
use crate::tools::registry::PreToolUsePayload;
use crate::tools::registry::ToolExecutor;
use crate::unified_exec::ExecCommandRequest;
use crate::unified_exec::UnifiedExecContext;
use crate::unified_exec::UnifiedExecError;
use crate::unified_exec::UnifiedExecProcessManager;
use crate::unified_exec::generate_chunk_id;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use codex_utils_path_uri::PathUri;
use codex_utils_string::truncate_middle_chars;

use super::super::shell_spec::create_exec_command_tool;
use super::ExecCommandArgs;
use super::ExecCommandWorkdirArgs;
use super::post_unified_exec_tool_use_payload;
use super::preparation::ExecCommandLifetime;
use super::preparation::ParsedExecCommand;

// A byte limit is a conservative hard token bound even for byte-fallback tokenizers.
const EXEC_COMMAND_REJECTION_MAX_BYTES: usize = 900;

#[derive(Clone, Copy)]
pub(crate) struct ExecCommandHandlerOptions {
    pub(crate) allow_tty: bool,
    pub(crate) include_approval_parameters: bool,
    pub(crate) exec_permission_approvals_enabled: bool,
    pub(crate) include_environment_id: bool,
    pub(crate) include_windows_shell_guidance: bool,
    pub(crate) has_powershell: bool,
}

impl Default for ExecCommandHandlerOptions {
    fn default() -> Self {
        Self {
            allow_tty: false,
            include_approval_parameters: true,
            exec_permission_approvals_enabled: false,
            include_environment_id: false,
            include_windows_shell_guidance: false,
            has_powershell: false,
        }
    }
}

pub struct ExecCommandHandler {
    options: ExecCommandHandlerOptions,
    lifetime: ExecCommandLifetime,
    helper_guidance: String,
    has_turn: bool,
}

impl Default for ExecCommandHandler {
    fn default() -> Self {
        Self {
            lifetime: ExecCommandLifetime::Interactive,
            helper_guidance: String::new(),
            has_turn: true,
            options: ExecCommandHandlerOptions {
                allow_tty: true,
                include_windows_shell_guidance: cfg!(windows),
                has_powershell: crate::shell::default_user_shell().shell_type
                    == crate::shell::ShellType::PowerShell,
                ..Default::default()
            },
        }
    }
}

impl ExecCommandHandler {
    /// No native turn approvals or transcript run links in standalone MCP.
    pub(crate) fn standalone(helper_guidance: &str) -> Self {
        let mut handler = Self::default().with_helper_guidance(helper_guidance.into());
        handler.options.include_approval_parameters = false;
        handler.has_turn = false;
        handler
    }

    pub(crate) fn new(options: ExecCommandHandlerOptions) -> Self {
        Self {
            options,
            lifetime: ExecCommandLifetime::Interactive,
            helper_guidance: String::new(),
            has_turn: true,
        }
    }

    pub(crate) fn one_shot(options: ExecCommandHandlerOptions) -> Self {
        Self {
            options,
            lifetime: ExecCommandLifetime::OneShot,
            helper_guidance: String::new(),
            has_turn: true,
        }
    }

    pub(crate) fn with_helper_guidance(mut self, guidance: String) -> Self {
        self.helper_guidance = guidance;
        self
    }
}

impl ToolExecutor<ToolInvocation> for ExecCommandHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("exec_command")
    }

    fn spec(&self) -> ToolSpec {
        let mut spec = create_exec_command_tool(self.options, self.lifetime);
        if let ToolSpec::Function(spec) = &mut spec {
            if self.has_turn {
                spec.description.push_str(
                    "\nRuns report status even if silent. `[r7:2]` = link ID `r7`, second exec_command launched in that cell (first: `[r7]`). Print labeled plain output with `text(r.output)` or `text.lines(r.output, first, last?)` (1-based inclusive within returned output).",
                );
            } else if let Some(workdir) = spec
                .parameters
                .properties
                .as_mut()
                .and_then(|fields| fields.get_mut("workdir"))
            {
                workdir.description = Some(
                    "Command directory. Defaults and relative paths use the cell `workdir` or session cwd.".into(),
                );
            }
            spec.description.push_str(&self.helper_guidance);
        }
        spec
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

impl ExecCommandHandler {
    async fn handle_call(
        &self,
        invocation: ToolInvocation,
    ) -> Result<Box<dyn crate::tools::context::ToolOutput>, FunctionCallError> {
        let ToolInvocation {
            environments,
            session,
            step_context,
            cancellation_token,
            call_id,
            payload,
            ..
        } = invocation;

        let arguments = match payload {
            ToolPayload::Function { arguments } => arguments,
            _ => {
                return Err(FunctionCallError::RespondToModel(
                    "exec_command handler received unsupported payload".to_string(),
                ));
            }
        };

        let manager: &UnifiedExecProcessManager = &session.services.unified_exec_manager;
        let context = UnifiedExecContext::new(
            session.clone(),
            step_context.clone(),
            cancellation_token,
            call_id.clone(),
        );
        let turn_environment = selected_executor(&environments, &step_context.environments)?;
        let parsed = ParsedExecCommand::parse(&arguments, &session, turn_environment)?;
        let explicit_workdir = parsed
            .args
            .workdir
            .as_deref()
            .is_some_and(|workdir| !workdir.is_empty());
        let raw_cmd = parsed.args.cmd.clone();
        maybe_emit_implicit_skill_invocation(
            &session,
            &step_context,
            &parsed.args.cmd,
            &parsed.cwd,
            parsed.native_cwd.as_ref(),
            &turn_environment.selection.environment_id,
        )
        .await;
        let prepared = parsed.prepare(&step_context, self.lifetime)?;
        let max_output_tokens = prepared.max_output_tokens;
        let fs = prepared.turn_environment.environment().get_filesystem();
        crate::tools::lifecycle::notify_command_start(
            context.session.as_ref(),
            context.step_context.turn.as_ref(),
            &context.call_id,
            &prepared.resolved.command,
            &prepared.cwd,
            fs.as_ref(),
        )
        .await;
        // Preparation can be cancelled. Reserve a process only once it is done.
        let reservation = manager.reserve_process_id().await;
        let hook_command = prepared.hook_command.clone();
        let tool_cwd =
            (!prepared.turn_environment.environment().is_remote()).then(|| prepared.cwd.clone());
        let code_mode_cell_id = match invocation.source {
            ToolCallSource::CodeMode { cell_id, .. } => Some(cell_id),
            ToolCallSource::Direct | ToolCallSource::DirectPlaintextMessage => None,
        };
        let request = ExecCommandRequest {
            cell_id: code_mode_cell_id.clone(),
            prepared,
            reservation,
        };
        let result = match request.prepared.completion_timeout {
            Some(timeout) => {
                UnifiedExecProcessManager::exec_command_to_completion(request, &context, timeout)
                    .await
            }
            None => manager.exec_command(request, &context).await,
        };
        match result {
            Ok(response) => {
                if let (Some(cell_id), Some(cmd_cwd)) = (
                    code_mode_cell_id.as_ref(),
                    tool_cwd.as_ref().and_then(|cwd| cwd.to_abs_path().ok()),
                ) {
                    session.services.code_mode_service.record_exec_command_cwd(
                        cell_id.as_str(),
                        explicit_workdir.then(|| cmd_cwd.to_path_buf()),
                        &raw_cmd,
                        cmd_cwd.as_path(),
                        response.exit_code == Some(0),
                    );
                }
                Ok(boxed_tool_output(response))
            }
            Err(UnifiedExecError::SandboxDenied { output, exit_code }) => {
                Ok(boxed_tool_output(ExecCommandToolOutput {
                    handoff_reason: None,
                    details: Default::default(),
                    event_call_id: context.call_id.clone(),
                    chunk_id: generate_chunk_id(),
                    wall_time: std::time::Duration::ZERO,
                    raw_output: output,
                    truncation_policy: step_context.settings.model_info.truncation_policy.into(),
                    max_output_tokens,
                    // Sandbox denial is terminal, so there is no live
                    // process to wait on.
                    process_id: None,
                    exit_code: Some(exit_code),
                    hook_command: Some(hook_command),
                    tool_cwd,
                    truncated_output_dir: Some(
                        codex_utils_output_truncation::truncated_output_dir(
                            &crate::exec_env::session_tmp_path(context.session.session_id()),
                        ),
                    ),
                }))
            }
            Err(UnifiedExecError::Rejected(reason)) => Err(FunctionCallError::RespondToModel(
                truncate_middle_chars(&reason, EXEC_COMMAND_REJECTION_MAX_BYTES),
            )),
            Err(err) => {
                let message = format!("exec_command failed: {err:?}");
                Err(FunctionCallError::RespondToModel(truncate_middle_chars(
                    &message,
                    EXEC_COMMAND_REJECTION_MAX_BYTES,
                )))
            }
        }
    }
}

impl CoreToolRuntime for ExecCommandHandler {
    fn pauses_cell_deadline(&self) -> bool {
        true
    }

    fn environments_for_input(
        &self,
        invocation: &ToolInvocation,
    ) -> Result<ToolEnvironments, FunctionCallError> {
        function_tool_environment(invocation, |args: ToolEnvironmentArgs| args.environment_id)
    }

    fn matches_kind(&self, payload: &ToolPayload) -> bool {
        matches!(payload, ToolPayload::Function { .. })
    }

    fn pre_tool_use_payload(&self, invocation: &ToolInvocation) -> Option<PreToolUsePayload> {
        let ToolPayload::Function { arguments } = &invocation.payload else {
            return None;
        };

        parse_arguments::<ExecCommandArgs>(arguments)
            .ok()
            .map(|args| PreToolUsePayload {
                tool_name: HookToolName::bash(),
                tool_input: serde_json::json!({ "command": args.cmd }),
            })
    }

    fn pre_tool_use_cwd(
        &self,
        invocation: &ToolInvocation,
    ) -> Result<Option<PathUri>, FunctionCallError> {
        let ToolPayload::Function { arguments } = &invocation.payload else {
            return Ok(None);
        };
        let args: ExecCommandWorkdirArgs = parse_arguments(arguments)?;
        let environment = selected_executor(
            &invocation.environments,
            &invocation.step_context.environments,
        )?;
        let cwd = args.resolve_cwd(environment)?;
        // Hook scripts execute on the host. Remote command paths cannot replace
        // the host cwd in hook input, even when both machines use the same OS.
        Ok((!environment.environment().is_remote()).then_some(cwd))
    }

    fn with_updated_hook_input(
        &self,
        mut invocation: ToolInvocation,
        updated_input: serde_json::Value,
    ) -> Result<ToolInvocation, FunctionCallError> {
        let ToolPayload::Function { arguments } = invocation.payload else {
            return Err(FunctionCallError::RespondToModel(
                "hook input rewrite received unsupported exec_command payload".to_string(),
            ));
        };
        invocation.payload = ToolPayload::Function {
            arguments: rewrite_function_string_argument(
                &arguments,
                "exec_command",
                "cmd",
                updated_hook_command(&updated_input)?,
            )?,
        };
        Ok(invocation)
    }

    fn post_tool_use_payload(
        &self,
        invocation: &ToolInvocation,
        result: &dyn crate::tools::context::ToolOutput,
    ) -> Option<PostToolUsePayload> {
        post_unified_exec_tool_use_payload(invocation, result)
    }
}

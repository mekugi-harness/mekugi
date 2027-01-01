use crate::function_tool::FunctionCallError;
use crate::sandboxing::SandboxPermissions;
use crate::session::turn_context::TurnEnvironment;
use crate::shell::Shell;
use crate::shell::ShellInvocation;
use crate::shell::get_shell_by_model_provided_path;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolOutput;
use crate::tools::context::ToolPayload;
use crate::tools::hook_names::HookToolName;
use crate::tools::registry::PostToolUsePayload;
use codex_protocol::models::AdditionalPermissionProfile;
use codex_shell_command::shell_detect::detect_shell_type;
use codex_utils_path_uri::PathUri;
use schemars::JsonSchema;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;

mod exec_command;
pub(crate) mod preparation;
mod wait_for;
pub(crate) use wait_for::WaitForArgs;
pub(crate) use wait_for::WaitForHandler;
pub(crate) use wait_for::WaitTarget;

pub use exec_command::ExecCommandHandler;
pub(crate) use exec_command::ExecCommandHandlerOptions;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExecCommandArgs {
    // Resolved separately before command preparation.
    /// One-off working directory for this command. Defaults to the turn cwd; call `cd(path)` to switch thread cwd for multi-step work.
    pub(crate) workdir: Option<String>,
    /// Environment id from <environment_context>. Omit for the primary environment.
    environment_id: Option<String>,
    /// Shell command to execute.
    pub(crate) cmd: String,
    /// Shell binary. Defaults to the user's shell.
    shell: Option<String>,
    /// Request login-shell startup. Omit to inherit.
    login: Option<bool>,
    /// Open a PTY. Output arrives in batches. No stdin.
    #[serde(default)]
    pub(crate) tty: bool,
    /// Return a session_id immediately after launch.
    #[serde(default)]
    pub(crate) background: bool,
    /// Hard runtime limit in milliseconds. Expiry terminates the process group.
    pub(crate) timeout_ms: Option<u64>,
    /// Output token budget (default 10000, subject to policy).
    pub(crate) max_output_tokens: Option<usize>,
    /// Approval override. Omit for the default. Use `require_escalated` to request approval.
    sandbox_permissions: Option<SandboxPermissions>,
    /// Filesystem or network access, only with `with_additional_permissions`.
    additional_permissions: Option<AdditionalPermissionProfile>,
    /// User-facing approval question for `require_escalated`; omit otherwise.
    justification: Option<String>,
    /// Reusable approval prefix for `cmd`, only with `require_escalated`, e.g. ["git", "pull"].
    prefix_rule: Option<Vec<String>>,
}

impl ExecCommandArgs {
    pub(crate) fn local_command(&self) -> Result<ResolvedCommand, String> {
        if self.environment_id.is_some()
            || self.sandbox_permissions.is_some()
            || self.additional_permissions.is_some()
            || self.justification.is_some()
            || self.prefix_rule.is_some()
        {
            return Err(
                "Environment selection and permission overrides require a native turn.".into(),
            );
        }
        get_command(
            self,
            Arc::new(crate::shell::default_user_shell()),
            /*allow_login_shell*/ true,
        )
    }
}

#[derive(Debug, Deserialize)]
struct ExecCommandWorkdirArgs {
    // Keep this raw until after environment selection; relative paths must be
    // resolved against the selected environment cwd, not the process cwd.
    #[serde(default)]
    workdir: Option<String>,
}

impl ExecCommandWorkdirArgs {
    /// Share cwd resolution between hooks and execution after environment selection.
    fn resolve_cwd(&self, environment: &TurnEnvironment) -> Result<PathUri, FunctionCallError> {
        self.workdir
            .as_deref()
            .filter(|workdir| !workdir.is_empty())
            .map_or_else(
                || Ok(environment.cwd().clone()),
                |workdir| environment.cwd().join(workdir),
            )
            .map_err(|err| FunctionCallError::RespondToModel(err.to_string()))
    }
}

#[derive(Debug)]
pub(crate) struct ResolvedCommand {
    pub(crate) command: Vec<String>,
    pub(crate) shell: ShellInvocation,
}

fn post_unified_exec_tool_use_payload(
    invocation: &ToolInvocation,
    result: &dyn ToolOutput,
) -> Option<PostToolUsePayload> {
    let ToolPayload::Function { .. } = &invocation.payload else {
        return None;
    };

    let tool_input = result.post_tool_use_input(&invocation.payload)?;
    let tool_use_id = result.post_tool_use_id(&invocation.call_id);
    let tool_response = result.post_tool_use_response(&tool_use_id, &invocation.payload)?;
    Some(PostToolUsePayload {
        tool_cwd: result.post_tool_use_cwd(),
        tool_name: HookToolName::bash(),
        tool_use_id,
        tool_input,
        tool_response,
    })
}

/// Apply the same Bash PostToolUse decision to notifications, stdin and waits.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) async fn review_completion(
    session: &Arc<crate::session::session::Session>,
    step_context: &crate::session::step_context::StepContext,
    terminal: &crate::unified_exec::TerminalSession,
    output: &crate::tools::context::ExecCommandToolOutput,
) -> Result<(), FunctionCallError> {
    if output.process_id.is_some() {
        return Ok(());
    }
    terminal
        .completion_review()
        .get_or_init(|| async {
            // A final stdin batch can win the race with the exit watcher.
            // Review the same retained transcript in either case.
            let output = terminal.completion_for_review().await;
            let Some(tool_response) = output.completed_command_response() else {
                return Ok(());
            };
            let payload = PostToolUsePayload {
                tool_cwd: output.tool_cwd.clone(),
                tool_name: HookToolName::bash(),
                tool_use_id: output.event_call_id.clone(),
                tool_input: serde_json::json!({"command": output.hook_command}),
                tool_response,
            };
            let outcome = crate::hook_runtime::run_post_tool_use_hooks(
                session,
                step_context,
                payload,
                &[&terminal.environment_id],
            )
            .await;
            crate::hook_runtime::record_additional_contexts(
                session,
                &step_context.turn,
                outcome.additional_contexts,
            )
            .await;
            if outcome.should_block {
                return Err(outcome
                    .feedback_message
                    .unwrap_or_else(|| "PostToolUse hook blocked the tool result".into()));
            }
            Ok(())
        })
        .await
        .clone()
        .map_err(FunctionCallError::RespondToModel)
}

pub(crate) fn get_command(
    args: &ExecCommandArgs,
    session_shell: Arc<Shell>,
    allow_login_shell: bool,
) -> Result<ResolvedCommand, String> {
    let use_login_shell = match args.login {
        Some(true) if !allow_login_shell => {
            return Err(
                "login shell is disabled by config; omit `login` or set it to false.".to_string(),
            );
        }
        Some(use_login_shell) => use_login_shell,
        None => allow_login_shell,
    };

    let shell = match args.shell.as_deref() {
        Some(requested) if detect_shell_type(requested) != Some(session_shell.shell_type) => {
            get_shell_by_model_provided_path(&PathBuf::from(requested))
        }
        _ => Arc::unwrap_or_clone(session_shell),
    };
    Ok(ResolvedCommand {
        command: shell.derive_exec_args(&args.cmd, use_login_shell),
        shell: ShellInvocation {
            shell,
            use_login_shell,
        },
    })
}

#[cfg(test)]
#[path = "unified_exec_tests.rs"]
mod tests;

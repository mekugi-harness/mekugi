//! Local launch inputs for a standalone Code Mode MCP session. There is no
//! Codex turn, approval orchestrator, or event stream on this transport.

use super::ExecRequest;
use super::TerminateProcessOutcome;
use super::UnifiedExecProcessManager;
use super::process::Launch;
use super::process_manager::ManagedCommand;
use super::process_manager::apply_unified_exec_env;
use crate::codex_thread::BackgroundTerminalInfo;
use crate::tools::context::ToolPayload;
use crate::tools::handlers::unified_exec::ExecCommandArgs;
use crate::tools::handlers::unified_exec::WaitForArgs;
use crate::tools::handlers::unified_exec::WaitForHandler;
use crate::tools::handlers::unified_exec::WaitTarget;
use codex_code_mode::CellId;
use codex_tools::ToolOutput;
use codex_utils_path_uri::PathUri;
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub struct McpShell {
    manager: UnifiedExecProcessManager,
    logs: tokio::sync::OnceCell<tempfile::TempDir>,
    shutdown: CancellationToken,
}

impl McpShell {
    pub fn new(foreground_wait: Duration) -> Self {
        Self {
            manager: UnifiedExecProcessManager {
                foreground_wait,
                ..Default::default()
            },
            logs: tokio::sync::OnceCell::new(),
            shutdown: CancellationToken::new(),
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub async fn exec_command(
        &self,
        cell_id: CellId,
        input: &Value,
        workdir: &Path,
        cancellation: CancellationToken,
    ) -> Result<Value, String> {
        let args = ExecCommandArgs::deserialize(input).map_err(|err| err.to_string())?;
        let timeout = args.timeout_ms.map(Duration::from_millis);
        let manager = &self.manager;
        let _active = manager.command_writes.token();
        manager
            .check_launch(timeout)
            .map_err(|err| err.to_string())?;
        let resolved = args.local_command()?;
        // PathUri normalizes lexically. Resolve parent hops through the
        // filesystem first so a symlink/.. cannot redirect the command.
        let mut path = workdir.join(args.workdir.as_deref().unwrap_or_default());
        if path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        {
            path = tokio::fs::canonicalize(path)
                .await
                .map_err(|err| err.to_string())?;
        }
        let cwd = PathUri::from_host_native_path(path).map_err(|err| err.to_string())?;
        let logs = self
            .logs
            .get_or_try_init(|| async {
                tokio::task::spawn_blocking(|| {
                    let mut builder = tempfile::Builder::new();
                    builder.prefix("mekugi-shell-");
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        builder.permissions(std::fs::Permissions::from_mode(0o700));
                    }
                    builder.tempdir()
                })
                .await
                .map_err(|err| err.to_string())?
                .map_err(|err| err.to_string())
            })
            .await?;
        let mut env = apply_unified_exec_env(std::env::vars().collect());
        env.remove("MEKUGI_CODE_MODE_MCP_TOKEN");
        env.insert(
            crate::exec_env::SESSION_TMP_ENV_VAR.into(),
            logs.path().to_string_lossy().into_owned(),
        );
        let request = ExecRequest {
            command: resolved.command,
            cwd,
            env,
            exec_server_env_config: None,
            shell_snapshot: None,
        };
        let launch = Launch {
            log_dir: Some(logs.path().to_owned()),
            max_output_tokens: args.max_output_tokens,
            timeout,
            background: args.background,
            interactive: args.tty,
        };
        let reservation = manager.reserve_process_id().await;
        let mut process = tokio::select! {
            biased;
            _ = self.shutdown.cancelled() => return Err("session shutting down".into()),
            _ = cancellation.cancelled() => return Err("command cancelled".into()),
            result = UnifiedExecProcessManager::open_local(&request, args.tty, launch) => result.map_err(|err|err.to_string())?,
        };
        process.delivery.cell_id = Some(cell_id.to_string());
        process.mark_managed();
        let command = ManagedCommand {
            turn: None,
            cancellation: &cancellation,
            // No turn run-link identity on this transport.
            call_id: "",
            reservation: &reservation,
            cwd: request.cwd,
            hook_command: &args.cmd,
            background: args.background,
        };
        let (output, guard) = manager
            .manage_process(process, command, None)
            .await
            .map_err(|err| err.to_string())?;
        guard.accept(&cancellation).map_err(|err| err.to_string())?;
        Ok(output.command_value())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub async fn wait_for(
        &self,
        cell_id: &CellId,
        input: &Value,
        cancellation: CancellationToken,
    ) -> Result<Value, String> {
        let args = WaitForArgs::deserialize(input).map_err(|err| err.to_string())?;
        let target = args
            .target(WaitForHandler::Both, Some(cell_id.as_str()))
            .map_err(|err| err.to_string())?;
        let (selection, deadline) = match target {
            WaitTarget::Commands(selection, deadline) => (selection, deadline),
            // ACP has no native turn. Its owner schedules from the cell receipt.
            WaitTarget::Reminder(at) => {
                let id = uuid::Uuid::now_v7().to_string();
                return Ok(serde_json::json!(super::WaitCommandsOutput::reminder(
                    &id,
                    at.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
                    tokio::time::Instant::now(),
                    super::WakeReason::Scheduled,
                )));
            }
        };
        let steer = CancellationToken::new();
        let result = tokio::select! {
            biased;
            _ = self.shutdown.cancelled() => return Err("session shutting down".into()),
            _ = cancellation.cancelled() => return Err("Shell wait interrupted.".into()),
            result = self.manager.wait_commands(selection, args.max_output_tokens, &steer, deadline) => result.map_err(|err|err.to_string())?,
        };
        Ok(result
            .code_mode_result(&ToolPayload::Function {
                arguments: input.to_string(),
            })
            .into_json())
    }

    pub async fn list_processes(&self) -> Vec<BackgroundTerminalInfo> {
        self.manager.list_processes().await
    }

    pub async fn stop_process(&self, id: i32) -> bool {
        matches!(
            self.manager.terminate_process(id, None, async || {}).await,
            Ok(TerminateProcessOutcome::Terminated)
        )
    }

    pub async fn shutdown_all(&self) {
        self.shutdown.cancel();
        self.manager.command_writes.close();
        self.manager.terminate_all_processes(false).await;
        self.manager.command_writes.wait().await;
    }
}

use std::collections::HashMap;

use crate::process_telemetry::ProcessTelemetry;
use codex_exec_server_protocol::JSONRPCErrorError;
use codex_utils_path_uri::PathUri;
use codex_utils_pty::SpawnOptions;
use codex_utils_pty::SpawnRequest;
use codex_utils_pty::SpawnedProcess;

use crate::ExecServerRuntimeOptions;
use crate::process_telemetry::trace_process_id;
use crate::protocol::ExecParams;
use crate::rpc::invalid_params;

/// Prepared unsandboxed command ready to spawn via `codex-utils-pty`.
#[derive(Clone, Debug)]
pub(crate) struct PreparedCommand {
    pub(crate) command: Vec<String>,
    pub(crate) cwd: PathUri,
    pub(crate) env: HashMap<String, String>,
    pub(crate) arg0: Option<String>,
}

impl PreparedCommand {
    pub(crate) fn native(
        command: Vec<String>,
        cwd: PathUri,
        env: HashMap<String, String>,
        arg0: Option<String>,
    ) -> std::io::Result<Self> {
        if command.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "command must not be empty",
            ));
        }
        Ok(Self {
            command,
            cwd,
            env,
            arg0,
        })
    }

    pub(crate) fn program_and_args(&self) -> Option<(&str, &[String])> {
        let (program, args) = self.command.split_first()?;
        Some((program.as_str(), args))
    }

    pub(crate) async fn spawn(&self, options: SpawnOptions<'_>) -> std::io::Result<SpawnedProcess> {
        let (program, args) = self.command.split_first().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "command must not be empty",
            )
        })?;
        let cwd = self.cwd.to_abs_path().map_err(|err| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, err.to_string())
        })?;
        codex_utils_pty::spawn_process(SpawnRequest {
            program: std::ffi::OsStr::new(program),
            args,
            cwd: cwd.as_path(),
            env: &self.env,
            arg0: &self.arg0,
            tty: options.tty,
            stdin_open: options.stdin_open,
            inherited_fds: options.inherited_fds,
        })
        .await
        .map_err(|err| {
            if let Some(io_err) = err
                .chain()
                .find_map(|cause| cause.downcast_ref::<std::io::Error>())
            {
                std::io::Error::new(io_err.kind(), err.to_string())
            } else {
                std::io::Error::other(err.to_string())
            }
        })
    }

    #[cfg(unix)]
    pub(crate) fn supports_shell_snapshot(&self, original_argv: &[String]) -> bool {
        self.command == original_argv && self.command.len() == 3
    }

    #[cfg(unix)]
    pub(crate) fn shell_snapshot_replay_mut(
        &mut self,
        original_argv: &[String],
    ) -> Option<(&mut String, &mut String, &mut HashMap<String, String>)> {
        if !self.supports_shell_snapshot(original_argv) {
            return None;
        }
        let [_program, flag, script] = self.command.as_mut_slice() else {
            return None;
        };
        Some((flag, script, &mut self.env))
    }

    #[cfg(unix)]
    pub(crate) fn shell_snapshot_capture_command(
        &self,
        original_argv: &[String],
        capture_script: &str,
    ) -> Option<std::process::Command> {
        if !self.supports_shell_snapshot(original_argv) {
            return None;
        }
        let [program, flag, _script] = self.command.as_slice() else {
            return None;
        };
        let cwd = self.cwd.to_abs_path().ok()?;
        let mut command = std::process::Command::new(program);
        command.arg(flag).arg(capture_script);
        command.current_dir(cwd.as_path());
        command.env_clear();
        command.envs(&self.env);
        Some(command)
    }
}

#[tracing::instrument(
    name = "codex.exec_server.process_prepare",
    skip_all,
    fields(process.id = trace_process_id(params.process_id.as_str())),
)]
pub(crate) async fn prepare_exec_request_with_telemetry(
    params: &ExecParams,
    env: HashMap<String, String>,
    _runtime_paths: Option<&ExecServerRuntimeOptions>,
    _telemetry: &ProcessTelemetry,
) -> Result<PreparedCommand, JSONRPCErrorError> {
    validate_native_cwd(&params.cwd)?;
    let prepared = PreparedCommand::native(
        params.argv.clone(),
        params.cwd.clone(),
        env,
        params.arg0.clone(),
    )
    .map_err(|err| invalid_params(err.to_string()))?;
    Ok(prepared)
}

pub(crate) fn validate_native_cwd(cwd: &PathUri) -> Result<(), JSONRPCErrorError> {
    cwd.to_abs_path().map_err(|err| {
        invalid_params(format!(
            "cwd URI `{cwd}` is not valid on this exec-server host: {err}"
        ))
    })?;
    Ok(())
}

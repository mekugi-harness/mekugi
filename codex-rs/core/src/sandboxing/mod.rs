/*
Module: sandboxing

Core keeps the prepared execution request with its options until the local or
remote launcher executes it. OS-level sandboxing has been removed; auto-review
(guardian) and human approvals remain the active guardrails.
*/

use crate::exec::ExecCapturePolicy;
use crate::exec::ExecExpiration;
use crate::exec::StdoutStream;
use crate::exec::capture_sandbox_request;
use crate::spawn::CODEX_SANDBOX_NETWORK_DISABLED_ENV_VAR;
use codex_file_system::FileSystemSandboxContext;
use codex_network_proxy::ManagedNetworkSandboxContext;
use codex_network_proxy::NetworkProxy;
use codex_network_proxy::RemoteNetworkProxyLaunchConfig;
use codex_protocol::config_types::WindowsSandboxLevel;
use codex_protocol::exec_output::ExecToolCallOutput;
use codex_protocol::models::AdditionalPermissionProfile;
use codex_protocol::models::PermissionProfile;
pub use codex_protocol::models::SandboxPermissions;
use codex_protocol::sandbox::SandboxOverride;
use codex_protocol::sandbox::SandboxType;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::PathUri;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::ffi::OsString;

#[derive(Debug)]
pub(crate) struct ExecOptions {
    pub(crate) expiration: ExecExpiration,
    pub(crate) capture_policy: ExecCapturePolicy,
}

#[derive(Clone, Debug)]
pub(crate) struct ExecServerEnvConfig {
    pub(crate) policy: codex_exec_server::ExecEnvPolicy,
    pub(crate) local_policy_env: HashMap<String, String>,
}

#[derive(Debug)]
pub struct SandboxCommand {
    pub program: OsString,
    pub args: Vec<String>,
    pub cwd: PathUri,
    pub env: HashMap<String, String>,
    pub managed_network: Option<ManagedNetworkSandboxContext>,
    pub additional_permissions: Option<AdditionalPermissionProfile>,
}

#[derive(Debug)]
pub struct SandboxExecRequest {
    pub command: Vec<String>,
    pub cwd: PathUri,
    pub env: HashMap<String, String>,
    pub network: Option<NetworkProxy>,
    pub network_environment_id: Option<String>,
    pub sandbox_policy_cwd: PathUri,
    pub permission_profile: PermissionProfile,
    pub arg0: Option<String>,
    pub sandbox_override: SandboxOverride,
}

impl SandboxExecRequest {
    pub fn program_and_args(&self) -> Option<(&OsStr, &[String])> {
        let (program, args) = self.command.split_first()?;
        Some((OsStr::new(program), args))
    }
}

#[derive(Debug)]
pub struct ExecRequest {
    launch: SandboxExecRequest,
    pub(crate) exec_server_env_config: Option<ExecServerEnvConfig>,
    pub(crate) exec_server_shell_snapshot: Option<codex_exec_server::ShellSnapshotRequest>,
    pub expiration: ExecExpiration,
    pub capture_policy: ExecCapturePolicy,
    pub(crate) exec_server_sandbox: Option<FileSystemSandboxContext>,
    pub(crate) exec_server_enforce_managed_network: bool,
    pub(crate) exec_server_managed_network: Option<ManagedNetworkSandboxContext>,
    pub(crate) exec_server_network_proxy: Option<RemoteNetworkProxyLaunchConfig>,
}

/// A prepared workload ready to spawn directly.
pub struct DirectSandboxCommand<'a> {
    pub program: &'a OsStr,
    pub args: &'a [String],
    pub cwd: &'a PathUri,
    pub env: &'a HashMap<String, String>,
    pub arg0: &'a Option<String>,
}

/// A prepared local command launch.
#[derive(Debug)]
pub struct PreparedLocalExecRequest(ExecRequest);

impl PreparedLocalExecRequest {
    pub fn new(request: ExecRequest) -> Self {
        Self(request)
    }

    /// Borrow the prepared command for a caller that owns its terminal and output streams.
    pub fn direct_command(&self) -> Option<DirectSandboxCommand<'_>> {
        let launch = &self.0.launch;
        let (program, args) = launch.program_and_args()?;
        Some(DirectSandboxCommand {
            program,
            args,
            arg0: &launch.arg0,
            cwd: &launch.cwd,
            env: &launch.env,
        })
    }

    pub fn into_exec_request(self) -> ExecRequest {
        self.0
    }
}

impl AsRef<ExecRequest> for PreparedLocalExecRequest {
    fn as_ref(&self) -> &ExecRequest {
        &self.0
    }
}

impl ExecRequest {
    /// Borrow the host executable and arguments for a local launch.
    pub(crate) fn program_and_args(&self) -> Option<(&OsStr, &[String])> {
        self.launch.program_and_args()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        command: Vec<String>,
        cwd: AbsolutePathBuf,
        env: HashMap<String, String>,
        expiration: ExecExpiration,
        capture_policy: ExecCapturePolicy,
        _sandbox: SandboxType,
        _windows_sandbox_workspace_roots: Vec<AbsolutePathBuf>,
        _windows_sandbox_level: WindowsSandboxLevel,
        permission_profile: PermissionProfile,
        arg0: Option<String>,
    ) -> Self {
        let cwd = PathUri::from_abs_path(&cwd);
        let sandbox_policy_cwd = cwd.clone();
        Self {
            launch: SandboxExecRequest {
                command,
                cwd,
                env,
                network: None,
                network_environment_id: None,
                sandbox_policy_cwd,
                permission_profile,
                arg0,
                sandbox_override: SandboxOverride::NoOverride,
            },
            expiration,
            capture_policy,
            exec_server_env_config: None,
            exec_server_shell_snapshot: None,
            exec_server_sandbox: None,
            exec_server_enforce_managed_network: false,
            exec_server_managed_network: None,
            exec_server_network_proxy: None,
        }
    }

    pub fn sandbox(&self) -> SandboxType {
        SandboxType::None
    }

    pub(crate) fn argv(&self) -> &[String] {
        &self.launch.command
    }

    pub(crate) fn cwd(&self) -> &PathUri {
        &self.launch.cwd
    }

    pub(crate) fn env(&self) -> &HashMap<String, String> {
        &self.launch.env
    }

    pub(crate) fn arg0(&self) -> &Option<String> {
        &self.launch.arg0
    }

    #[cfg(test)]
    pub(crate) fn sandbox_policy_cwd(&self) -> &PathUri {
        &self.launch.sandbox_policy_cwd
    }

    #[cfg(test)]
    pub(crate) fn has_network_proxy(&self) -> bool {
        self.launch.network.is_some()
    }

    pub(crate) fn from_sandbox_exec_request(
        mut request: SandboxExecRequest,
        options: ExecOptions,
    ) -> Self {
        let network_sandbox_policy = request.permission_profile.network_sandbox_policy();
        if !network_sandbox_policy.is_enabled() {
            request.env.insert(
                CODEX_SANDBOX_NETWORK_DISABLED_ENV_VAR.to_string(),
                "1".to_string(),
            );
        }
        Self {
            launch: request,
            expiration: options.expiration,
            capture_policy: options.capture_policy,
            exec_server_env_config: None,
            exec_server_shell_snapshot: None,
            exec_server_sandbox: None,
            exec_server_enforce_managed_network: false,
            exec_server_managed_network: None,
            exec_server_network_proxy: None,
        }
    }
}

pub async fn execute_env(
    exec_request: ExecRequest,
    stdout_stream: Option<StdoutStream>,
) -> codex_protocol::error::Result<ExecToolCallOutput> {
    execute_exec_request_with_after_spawn(exec_request, stdout_stream, /*after_spawn*/ None).await
}

pub async fn execute_exec_request_with_after_spawn(
    exec_request: ExecRequest,
    stdout_stream: Option<StdoutStream>,
    after_spawn: Option<Box<dyn FnOnce() + Send>>,
) -> codex_protocol::error::Result<ExecToolCallOutput> {
    capture_sandbox_request(
        exec_request.launch,
        ExecOptions {
            expiration: exec_request.expiration,
            capture_policy: exec_request.capture_policy,
        },
        stdout_stream,
        after_spawn,
    )
    .await
}

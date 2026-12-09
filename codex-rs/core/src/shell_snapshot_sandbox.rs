use crate::exec::ExecCapturePolicy;
use crate::exec::ExecExpiration;
use crate::sandboxing::ExecOptions;
use crate::sandboxing::ExecRequest;
use crate::sandboxing::SandboxExecRequest;
use crate::sandboxing::execute_env;
use crate::tools::policy_transforms::effective_permission_profile;
use crate::tools::policy_transforms::merge_permission_profiles;
use crate::tools::sandboxing::SandboxAttempt;
use anyhow::Context;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codex_network_proxy::NetworkProxy;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::error::SandboxErr;
use codex_protocol::models::AdditionalPermissionProfile;
use codex_protocol::models::FileSystemPermissions;
use codex_protocol::models::PermissionProfile;
use codex_protocol::sandbox::SandboxOverride;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::PathUri;
use std::collections::HashMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub(crate) struct ShellSnapshotSandbox {
    // Launch observation only. Snapshot reuse depends on the effective policy below.
    sandbox_override: SandboxOverride,
    permissions: PermissionProfile,
    enforce_managed_network: bool,
    sandbox_policy_cwd: PathUri,
    workspace_roots: Vec<PathUri>,
    network: Option<NetworkProxy>,
    environment_id: String,
    additional_permissions: Option<AdditionalPermissionProfile>,
    network_denial_cancellation_token: Option<CancellationToken>,
}

pub(crate) fn snapshot_read_permissions(
    snapshot_path: &AbsolutePathBuf,
    permissions: &PermissionProfile,
    sandbox_cwd: &PathUri,
) -> Option<AdditionalPermissionProfile> {
    if let Ok(cwd) = sandbox_cwd.to_abs_path()
        && permissions
            .file_system_sandbox_policy()
            .can_read_local_path_with_cwd(snapshot_path.as_path(), cwd.as_path())
    {
        return None;
    }
    Some(AdditionalPermissionProfile {
        network: None,
        file_system: Some(FileSystemPermissions::from_read_write_roots(
            Some(vec![snapshot_path.clone()]),
            /*write*/ None,
        )),
    })
}

impl ShellSnapshotSandbox {
    pub(crate) fn new(
        attempt: &SandboxAttempt<'_>,
        network: Option<&NetworkProxy>,
        environment_id: &str,
        additional_permissions: Option<&AdditionalPermissionProfile>,
    ) -> Self {
        Self {
            sandbox_override: attempt.sandbox_override,
            permissions: attempt.permissions.clone(),
            enforce_managed_network: attempt.enforce_managed_network,
            sandbox_policy_cwd: attempt.sandbox_cwd.clone(),
            workspace_roots: attempt.workspace_roots.to_vec(),
            network: network.cloned(),
            environment_id: environment_id.to_string(),
            additional_permissions: additional_permissions.cloned(),
            network_denial_cancellation_token: attempt.network_denial_cancellation_token.clone(),
        }
    }

    pub(crate) fn cache_key(&self) -> Result<String> {
        serde_json::to_string(&(
            &self.permissions,
            self.enforce_managed_network,
            &self.sandbox_policy_cwd,
            &self.workspace_roots,
            self.network
                .as_ref()
                .map(|network| (network.http_addr(), network.socks_addr())),
            &self.environment_id,
            &self.additional_permissions,
        ))
        .context("failed to serialize shell snapshot sandbox policy")
    }

    pub(crate) async fn run(
        &self,
        args: Vec<String>,
        cwd: &AbsolutePathBuf,
        mut env: HashMap<String, String>,
        snapshot_timeout: Duration,
        shell_name: &str,
        snapshot_read_path: Option<&AbsolutePathBuf>,
    ) -> Result<String> {
        if let Some(network) = self.network.as_ref() {
            let prepared = network
                .prepare_for_optional_environment(env, Some(&self.environment_id))
                .context("failed to prepare managed network for shell snapshot")?;
            env = prepared.env;
        };
        if args.is_empty() {
            bail!("shell snapshot command is empty");
        }
        let cancellation = self
            .network_denial_cancellation_token
            .as_ref()
            .map_or_else(CancellationToken::new, CancellationToken::child_token);
        let _cancel_on_drop = cancellation.clone().drop_guard();
        let expiration = ExecExpiration::TimeoutOrCancellation {
            timeout: snapshot_timeout,
            cancellation,
        };
        let snapshot_permissions = snapshot_read_path.and_then(|path| {
            snapshot_read_permissions(
                path,
                &self
                    .permissions
                    .clone()
                    .materialize_project_roots_with_path_uris(&self.workspace_roots),
                &self.sandbox_policy_cwd,
            )
        });
        let additional_permissions = merge_permission_profiles(
            self.additional_permissions.as_ref(),
            snapshot_permissions.as_ref(),
        );
        let permission_profile =
            effective_permission_profile(&self.permissions, additional_permissions.as_ref());
        let request = ExecRequest::from_sandbox_exec_request(
            SandboxExecRequest {
                command: args,
                cwd: PathUri::from_abs_path(cwd),
                env,
                network: self.network.clone(),
                network_environment_id: Some(self.environment_id.clone()),
                sandbox_policy_cwd: self.sandbox_policy_cwd.clone(),
                permission_profile,
                arg0: None,
                sandbox_override: self.sandbox_override,
            },
            ExecOptions {
                expiration,
                capture_policy: ExecCapturePolicy::SensitiveFullBuffer,
            },
        );
        // Caller cancellation must leave execution alive long enough to clean up its process group.
        let output = tokio::spawn(execute_env(request, /*stdout_stream*/ None))
            .await
            .context("shell snapshot execution task failed")?
            .map_err(|err| match err.details() {
                // Startup output can contain credentials, even when execution fails.
                CodexErrorDetails::Sandbox(SandboxErr::Denied { output, .. }) => anyhow!(
                    "Snapshot command was denied by sandbox with status {}",
                    output.exit_code
                ),
                CodexErrorDetails::Sandbox(SandboxErr::Timeout { .. }) => {
                    anyhow!("Snapshot command timed out")
                }
                _ => anyhow::Error::new(err)
                    .context(format!("Failed to execute sandboxed {shell_name}")),
            })?;

        if output.exit_code != 0 {
            bail!("Snapshot command exited with status {}", output.exit_code);
        }

        Ok(output.stdout.text)
    }
}

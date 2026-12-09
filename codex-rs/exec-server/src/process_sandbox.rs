use std::collections::HashMap;
use std::sync::Arc;

use crate::process_telemetry::ProcessTelemetry;
use codex_exec_server_protocol::JSONRPCErrorError;
use codex_network_proxy::ManagedNetworkSandboxContext;
use codex_network_proxy::ManagedProxyRouting;
use codex_network_proxy::NetworkPolicyAuditObserver;
use codex_network_proxy::NetworkPolicyDecider;
use codex_network_proxy::NetworkProxy;
use codex_network_proxy::NetworkProxyHandle;
use codex_network_proxy::NetworkProxyState;
use codex_network_proxy::RemoteCredentialBrokerCache;
use codex_network_proxy::ShellStartupCredentials;
use codex_utils_path_uri::PathUri;
use codex_utils_pty::SpawnOptions;
use codex_utils_pty::SpawnRequest;
use codex_utils_pty::SpawnedProcess;

use crate::ExecServerRuntimeOptions;
use crate::process_telemetry::trace_process_id;
use crate::protocol::ExecParams;
use crate::rpc::internal_error;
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
    runtime_paths: Option<&ExecServerRuntimeOptions>,
    network_policy_decider: Option<Arc<dyn NetworkPolicyDecider>>,
    network_policy_audit_observer: Option<NetworkPolicyAuditObserver>,
    credential_brokers: &RemoteCredentialBrokerCache,
    telemetry: &ProcessTelemetry,
) -> Result<(PreparedCommand, Option<NetworkProxyHandle>), JSONRPCErrorError> {
    let (env, _managed_network, proxy_handle) = prepare_managed_network(
        params,
        credential_brokers,
        runtime_paths,
        env,
        network_policy_decider,
        network_policy_audit_observer,
        telemetry,
    )
    .await?;
    validate_native_cwd(&params.cwd)?;
    let prepared = PreparedCommand::native(
        params.argv.clone(),
        params.cwd.clone(),
        env,
        params.arg0.clone(),
    )
    .map_err(|err| invalid_params(err.to_string()))?;
    Ok((prepared, proxy_handle))
}

async fn prepare_managed_network(
    params: &ExecParams,
    credential_brokers: &RemoteCredentialBrokerCache,
    runtime_paths: Option<&ExecServerRuntimeOptions>,
    env: HashMap<String, String>,
    network_policy_decider: Option<Arc<dyn NetworkPolicyDecider>>,
    network_policy_audit_observer: Option<NetworkPolicyAuditObserver>,
    telemetry: &ProcessTelemetry,
) -> Result<
    (
        HashMap<String, String>,
        Option<ManagedNetworkSandboxContext>,
        Option<NetworkProxyHandle>,
    ),
    JSONRPCErrorError,
> {
    let without_executor_proxy = |env| {
        if (params.enforce_managed_network || params.managed_network.is_some())
            && runtime_paths.is_some_and(|paths| paths.tcp_upstream_proxy.is_some())
        {
            return Err(invalid_params(
                "a mandatory TCP upstream requires an executor-local managed proxy".to_string(),
            ));
        }
        Ok((env, params.managed_network.clone(), None))
    };
    let Some(launch) = &params.network_proxy else {
        return without_executor_proxy(env);
    };
    let routing = ManagedProxyRouting::default();
    let mut state = NetworkProxyState::from_remote_launch_config(
        launch.clone(),
        codex_utils_path_uri::Platform::native(),
        credential_brokers,
        &env,
    )
    .map_err(|err| invalid_params(format!("invalid network proxy config: {err}")))?;
    let credential_masking = state
        .current_cfg()
        .await
        .map_err(|err| {
            internal_error(format!(
                "failed to read executor network proxy config: {err}"
            ))
        })?
        .credential_broker;
    if let Some(paths) = runtime_paths {
        state.set_proxy_private_ips_via_upstream(paths.proxy_private_ips_via_upstream);
        if let Some(proxy) = &paths.tcp_upstream_proxy {
            state.set_tcp_upstream_proxy(proxy.clone());
        }
    }
    if let Some(observer) = network_policy_audit_observer {
        state.set_policy_audit_observer(observer);
    }
    if let Some(launch_context) = &telemetry.launch_context {
        state.set_launch_span_context(launch_context.clone());
    }
    state.set_process_log_metadata(codex_network_proxy::NetworkProxyProcessLogMetadata {
        thread_id: telemetry.thread_id.clone(),
        tool_call_id: telemetry.tool_call_id.clone(),
        executor_identity: telemetry
            .executor_registration
            .as_ref()
            .map(|registration| codex_network_proxy::ExecutorLogIdentity {
                environment_id: registration.environment_id.clone(),
                registration_id: registration.executor_registration_id.clone(),
            }),
    });
    let (proxy, handle) = NetworkProxy::start_managed(
        state,
        routing,
        network_policy_decider,
        /*blocked_request_observer*/ None,
    )
    .await
    .map_err(|err| internal_error(err.to_string()))?;
    let credentials = credential_masking.then(|| {
        ShellStartupCredentials::for_command(
            &params.argv,
            params.arg0.as_deref(),
            params
                .shell_snapshot
                .as_ref()
                .map(|snapshot| (snapshot.shell.name.as_str(), snapshot.shell.path.as_str())),
            &env,
        )
    });
    let mut prepared = proxy
        .prepare_for_optional_environment(env, /*environment_id*/ None)
        .map_err(|err| {
            internal_error(format!("failed to prepare executor network proxy: {err}"))
        })?;
    if let Some(credentials) = credentials {
        if matches!(credentials, ShellStartupCredentials::UnmaskedCommand) {
            tracing::warn!(
                "Credential masking is unavailable for this shell startup; preserving shell profiles and snapshots and running with unmasked credentials."
            );
        }
        credentials
            .apply(&proxy, &mut prepared.env)
            .map_err(|err| invalid_params(err.to_string()))?;
    }
    Ok((prepared.env, Some(prepared.sandbox_context), Some(handle)))
}

pub(crate) fn validate_native_cwd(cwd: &PathUri) -> Result<(), JSONRPCErrorError> {
    cwd.to_abs_path().map_err(|err| {
        invalid_params(format!(
            "cwd URI `{cwd}` is not valid on this exec-server host: {err}"
        ))
    })?;
    Ok(())
}

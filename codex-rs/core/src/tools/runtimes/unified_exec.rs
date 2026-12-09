/*
Runtime: unified exec

Handles approval + sandbox orchestration for unified exec requests, delegating to
the process manager to spawn PTYs once an ExecRequest is prepared.
*/
use crate::exec::ExecCapturePolicy;
use crate::exec::ExecExpiration;
use crate::plugins::metrics::sidecar_for_command;
use crate::sandboxing::ExecOptions;
use crate::sandboxing::ExecServerEnvConfig;
use crate::sandboxing::SandboxCommand;
use crate::sandboxing::SandboxPermissions;
use crate::session::turn_context::TurnEnvironment;
use crate::shell::ShellType;
use crate::shell_snapshot::ShellSnapshotSandbox;
use crate::tools::handlers::unified_exec::preparation::PreparedExecCommand;
use crate::tools::policy_transforms::merge_permission_profiles;
use crate::tools::runtimes::RuntimePathPrepends;
use crate::tools::runtimes::exec_env_for_sandbox_permissions;
use crate::tools::runtimes::maybe_wrap_shell_lc_with_snapshot;
use crate::tools::runtimes::prepare_powershell_command_for_windows_sandbox;
use crate::tools::sandboxing::Approvable;
use crate::tools::sandboxing::ApprovalAction;
use crate::tools::sandboxing::ExecApprovalRequirement;
use crate::tools::sandboxing::SandboxAttempt;
use crate::tools::sandboxing::Sandboxable;
use crate::tools::sandboxing::SandboxablePreference;
use crate::tools::sandboxing::ToolCtx;
use crate::tools::sandboxing::ToolError;
use crate::tools::sandboxing::ToolRuntime;
use crate::tools::sandboxing::executor_windows_sandbox_selection;
use crate::tools::sandboxing::sandbox_permissions_preserving_denied_reads;
use crate::unified_exec::TerminalPermissions;
use crate::unified_exec::TerminalSandboxSource;
use crate::unified_exec::UnifiedExecProcess;
use crate::unified_exec::UnifiedExecProcessManager;
use codex_core_plugins::PluginMetricsSidecar;
use codex_features::Feature;
use codex_file_system::WindowsSandboxSelection;
use codex_protocol::models::AdditionalPermissionProfile;
use codex_shell_command::powershell::prefix_powershell_script_with_utf8;
use codex_utils_path_uri::PathUri;
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

mod launch;
mod snapshot_metrics;

use launch::with_launch_failure_events;

/// Request payload used by the unified-exec runtime after approvals and
/// sandbox preferences have been resolved for the current turn.
#[derive(Clone, Debug)]
pub struct UnifiedExecRequest<'a> {
    pub(crate) prepared: &'a PreparedExecCommand,
    pub process_id: i32,
    pub env: HashMap<String, String>,
    pub exec_server_env_config: Option<ExecServerEnvConfig>,
    pub shell_snapshot: Option<codex_exec_server::ShellSnapshotRequest>,
    pub explicit_env_overrides: HashMap<String, String>,
    pub exec_approval_requirement: ExecApprovalRequirement,
}

/// Cache key for approval decisions that can be reused across equivalent
/// unified-exec launches.
#[derive(serde::Serialize, Clone, Debug, Eq, PartialEq, Hash)]
pub struct UnifiedExecApprovalKey {
    pub environment_id: String,
    pub executable: Option<String>,
    pub command: Vec<String>,
    pub cwd: PathUri,
    pub tty: bool,
    pub sandbox_permissions: SandboxPermissions,
    pub additional_permissions: Option<AdditionalPermissionProfile>,
}

/// Runtime adapter that keeps policy and sandbox orchestration on the
/// unified-exec side while delegating process startup to the manager.
pub struct UnifiedExecRuntime<'a> {
    manager: &'a UnifiedExecProcessManager,
    pub(crate) reported_launch_failure: bool,
}

pub(crate) struct UnifiedExecAttempt {
    pub(crate) process: UnifiedExecProcess,
    pub(crate) metrics_sidecar: Option<PluginMetricsSidecar>,
    pub(crate) permissions: TerminalPermissions,
}

fn unified_exec_options(
    network_denial_cancellation_token: Option<CancellationToken>,
) -> ExecOptions {
    let mut expiration = ExecExpiration::DefaultTimeout;
    if let Some(cancellation) = network_denial_cancellation_token {
        expiration = expiration.with_cancellation(cancellation);
    }
    ExecOptions {
        expiration,
        capture_policy: ExecCapturePolicy::ShellTool,
    }
}

impl<'a> UnifiedExecRuntime<'a> {
    /// Creates a runtime bound to the shared unified-exec process manager.
    pub fn new(manager: &'a UnifiedExecProcessManager) -> Self {
        Self {
            manager,
            reported_launch_failure: false,
        }
    }
}

impl Sandboxable for UnifiedExecRuntime<'_> {
    fn sandbox_preference(&self) -> SandboxablePreference {
        SandboxablePreference::Auto
    }

    fn escalate_on_failure(&self) -> bool {
        true
    }
}

impl Approvable<UnifiedExecRequest<'_>> for UnifiedExecRuntime<'_> {
    fn approval_action(
        &self,
        req: &UnifiedExecRequest<'_>,
        call_id: &str,
    ) -> std::io::Result<ApprovalAction> {
        Ok(req
            .prepared
            .approval_action(call_id, &req.exec_approval_requirement))
    }

    fn exec_approval_requirement(
        &self,
        req: &UnifiedExecRequest<'_>,
    ) -> Option<ExecApprovalRequirement> {
        Some(req.exec_approval_requirement.clone())
    }

    fn sandbox_permissions(&self, req: &UnifiedExecRequest<'_>) -> SandboxPermissions {
        req.prepared.permissions.sandbox_permissions
    }
}

impl<'a> ToolRuntime<UnifiedExecRequest<'_>, UnifiedExecAttempt> for UnifiedExecRuntime<'a> {
    fn turn_environment<'b>(&self, req: &'b UnifiedExecRequest<'_>) -> &'b TurnEnvironment {
        &req.prepared.turn_environment
    }

    fn uses_executor_managed_process_sandbox(&self, req: &UnifiedExecRequest<'_>) -> bool {
        req.prepared.turn_environment.environment().is_remote() || req.shell_snapshot.is_some()
    }

    fn sandbox_cwd<'b>(&self, req: &'b UnifiedExecRequest<'_>) -> Option<&'b PathUri> {
        Some(req.prepared.turn_environment.cwd())
    }

    async fn run(
        &mut self,
        req: &UnifiedExecRequest<'_>,
        attempt: &SandboxAttempt<'_>,
        ctx: &ToolCtx,
    ) -> Result<UnifiedExecAttempt, ToolError> {
        let prepared = req.prepared;
        let base_command = &prepared.resolved.command;
        let requested_shell = &prepared.resolved.shell.shell;
        let windows_sandbox_proxy_settings_mode = ctx.session.windows_sandbox_proxy_settings_mode;
        let session_shell = ctx.session.user_shell();
        let environment_shell = prepared
            .turn_environment
            .shell
            .as_ref()
            .unwrap_or(session_shell.as_ref());
        let (file_system_sandbox_policy, _) = attempt.permissions.to_runtime_permissions();
        let launch_sandbox_permissions = sandbox_permissions_preserving_denied_reads(
            prepared.permissions.sandbox_permissions,
            &file_system_sandbox_policy,
        );
        let environment_is_remote = prepared.turn_environment.environment().is_remote();
        let shell = environment_shell;
        let snapshot_metrics =
            snapshot_metrics::SnapshotMetrics::start(req, &ctx.step_context.turn.config);
        let shell_snapshot = if environment_is_remote {
            None
        } else {
            // TODO(anp): Make shell snapshot lookup accept PathUri.
            let native_cwd = prepared
                .cwd
                .to_abs_path()
                .map_err(|err| ToolError::Rejected(err.to_string()))?;
            prepared
                .turn_environment
                .shell_snapshot(
                    &native_cwd,
                    base_command,
                    shell,
                    &ctx.step_context.turn.config,
                    Some(ShellSnapshotSandbox::new(
                        attempt,
                        &prepared.turn_environment.selection.environment_id,
                        prepared.permissions.additional_permissions.as_ref(),
                    )),
                )
                .await
        };
        let snapshot_wait = snapshot_metrics
            .as_ref()
            .map(|metrics| metrics.started_at.elapsed());
        let shell_snapshot_location = shell_snapshot.as_ref().map(|snapshot| snapshot.path());
        let mut env = exec_env_for_sandbox_permissions(&req.env, launch_sandbox_permissions);
        let explicit_env_overrides = req.explicit_env_overrides.clone();
        let metrics_sidecar = sidecar_for_command(
            ctx,
            &prepared.resolved.command,
            &prepared.cwd,
            prepared.turn_environment.environment().as_ref(),
        )
        .await;
        if let Some(sidecar) = metrics_sidecar.as_ref() {
            sidecar.install_output_env(&mut env);
        }
        #[cfg(unix)]
        let arg0_path_dir = (!environment_is_remote)
            .then(crate::tools::runtimes::arg0_path_dir_from_env)
            .flatten();
        #[cfg(unix)]
        let guard = if crate::shell_guard::active(&ctx.step_context.turn, environment_is_remote) {
            let guard =
                crate::shell_guard::GuardLaunch::prepare(&ctx.session, arg0_path_dir.as_deref())
                    .await
                    .map_err(|err| {
                        ToolError::Rejected(format!("failed to start shell guard: {err}"))
                    })?;
            guard.set_environment(&mut env);
            Some(guard)
        } else {
            env.remove(codex_shell_guard::SOCKET_ENV_VAR);
            env.remove(codex_shell_guard::VCS_DIR_ENV_VAR);
            env.remove(codex_shell_guard::SUDO_DIR_ENV_VAR);
            None
        };
        #[cfg(unix)]
        let runtime_path_prepends = {
            let mut runtime_path_prepends = RuntimePathPrepends::default();
            if !environment_is_remote {
                crate::tools::runtimes::apply_runtime_path_prepends(
                    &mut env,
                    &mut runtime_path_prepends,
                    arg0_path_dir.as_deref(),
                );
                if let Some(guard) = &guard {
                    runtime_path_prepends.prepend(&mut env, &guard.sudo_dir);
                    runtime_path_prepends.prepend(&mut env, &guard.vcs_dir);
                }
                runtime_path_prepends.append(
                    &mut env,
                    &crate::exec_env::session_tmp_path(ctx.session.session_id()),
                );
            }
            runtime_path_prepends
        };
        #[cfg(not(unix))]
        let runtime_path_prepends = RuntimePathPrepends::default();
        // Restore the executor's PATH directories inside the shell so nested commands can
        // still find bundled tools even if login startup clears the inherited PATH.
        // `base_command` already carries the requested login mode; keep it if setup is unavailable.
        // `hook_command` is the raw script the helper needs to prepend setup inside that same shell.
        let mut command = base_command.to_vec();
        // Use the same image for PATH and explicit dispatch. The guard may pin
        // a copy on another filesystem rather than hard-link the app-server.
        let skill_helper = guard.as_ref().map(|guard| guard.helper.as_path()).or(ctx
            .step_context
            .turn
            .config
            .codex_self_exe
            .as_deref());
        let skill_read_receipt = if cfg!(unix)
            && !environment_is_remote
            && let [_, flag, _, ..] = command.as_slice()
            && matches!(flag.as_str(), "-c" | "-lc")
            && prepared.cwd.to_abs_path().is_ok()
            && requested_shell.is_posix()
            && prepared.hook_command.contains("skills-mgr")
            && let Some(helper) = skill_helper
            && let Some(skills) = ctx
                .session
                .services
                .thread_extension_data
                .get::<codex_skills_extension::SkillsThreadState>()
        {
            crate::unified_exec::skill_read_receipt::SkillReadReceipt::prepare(
                &crate::exec_env::session_tmp_path(ctx.session.session_id()),
                skills,
                helper,
            )
            .ok()
        } else {
            None
        };
        #[cfg(unix)]
        let effective_hook_command = if let [_, flag, script, ..] = command.as_mut_slice()
            && matches!(flag.as_str(), "-c" | "-lc")
        {
            let receipt = skill_read_receipt
                .as_ref()
                .map(crate::unified_exec::skill_read_receipt::SkillReadReceipt::path);
            let rewritten = if let Some(guard) = &guard {
                Some(guard.rewrite(
                    &prepared.hook_command,
                    &ctx.session.thread_id.to_string(),
                    &ctx.call_id,
                    prepared.resolved.shell.is_posix_login(),
                    receipt,
                ))
            } else if let (Some(receipt), Some(helper)) = (receipt, skill_helper) {
                Some(codex_shell_guard::rewrite_script(
                    &prepared.hook_command,
                    &codex_shell_guard::RewriteConfig {
                        helper_exe: helper,
                        socket_path: None,
                        skill_read_receipt: Some(receipt),
                        vcs_dir: None,
                        sudo_dir: None,
                        thread_id: "",
                        item_id: "",
                        force_rewrite_bare: false,
                    },
                ))
            } else {
                None
            };
            if let Some(rewritten) = rewritten {
                *script = rewritten;
                script.clone()
            } else {
                prepared.hook_command.clone()
            }
        } else {
            prepared.hook_command.clone()
        };
        #[cfg(not(unix))]
        let effective_hook_command = prepared.hook_command.clone();
        if prepared.resolved.shell.is_posix_login() && !explicit_env_overrides.contains_key("PATH")
        {
            let package_path_enabled = ctx.session.enabled(Feature::LoginShellPackagePath);
            let package_dirs = if package_path_enabled {
                prepared
                    .turn_environment
                    .environment()
                    .info()
                    .await
                    .map(|info| info.prepend_path_dirs)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            #[cfg(unix)]
            let prepend_dirs = crate::tools::runtimes::login_shell_prepend_path_dirs(
                package_path_enabled,
                &package_dirs,
                arg0_path_dir.as_deref(),
            );
            #[cfg(not(unix))]
            let prepend_dirs = package_dirs;
            if !prepend_dirs.is_empty()
                && let Some(command_with_path_prepends) = prepared
                    .resolved
                    .shell
                    .derive_exec_args_with_path_prepends(&effective_hook_command, &prepend_dirs)
            {
                command = command_with_path_prepends;
            }
        }
        let mut snapshot_used = false;
        if !environment_is_remote {
            let wrapped = maybe_wrap_shell_lc_with_snapshot(
                &command,
                shell,
                shell_snapshot_location.as_ref(),
                &explicit_env_overrides,
                &env,
                &runtime_path_prepends,
            );
            snapshot_used = wrapped != command;
            command = wrapped;
        }
        if let Some(metrics) = snapshot_metrics
            && let Some(wait) = snapshot_wait
        {
            let outcome = if snapshot_used { "used" } else { "fallback" };
            metrics.record(&ctx.step_context.session_telemetry, wait, outcome);
        }
        if req.shell_snapshot.is_some()
            || (!snapshot_used && prepared.resolved.shell.is_posix_login())
        {
            let exports =
                runtime_path_prepends.shell_exports_after_snapshot(&explicit_env_overrides);
            if !exports.is_empty()
                && let Some(script) = command.get_mut(2)
            {
                *script = format!("{exports}\n{script}");
            }
        }
        // The executor selection is Disabled for non-Windows target paths, so this
        // preparation is a no-op for PowerShell on other platforms.
        let windows_sandbox = executor_windows_sandbox_selection(
            codex_protocol::sandbox::SandboxType::None,
            codex_protocol::config_types::WindowsSandboxLevel::Disabled,
            attempt.sandbox_cwd,
        );
        let mut command = prepare_powershell_command_for_windows_sandbox(
            &command,
            Some(&requested_shell.shell_type),
            attempt.sandbox_requested,
            windows_sandbox,
            environment_is_remote,
        );
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut command = if matches!(requested_shell.shell_type, ShellType::PowerShell) {
            if attempt.sandbox_requested
                && windows_sandbox == WindowsSandboxSelection::Mxc
                && let [_, .., flag, script] = command.as_mut_slice()
                && flag.eq_ignore_ascii_case("-Command")
            {
                // Temporary workaround for https://github.com/PowerShell/PowerShell/issues/27899.
                // Remove the prefix once supported PowerShell versions initialize $PWD under a denied ancestor.
                script.insert_str(0, include_str!("../../../assets/tools/mxc_pwsh_cwd.ps1"));
            }
            prefix_powershell_script_with_utf8(&command)
        } else {
            command
        };
        let sidecar_permissions = metrics_sidecar
            .as_ref()
            .map(PluginMetricsSidecar::additional_permissions);
        let internal_permissions = sidecar_permissions;
        let skill_read_permissions = skill_read_receipt.as_ref().and_then(
            crate::unified_exec::skill_read_receipt::SkillReadReceipt::additional_permissions,
        );
        let internal_permissions = merge_permission_profiles(
            internal_permissions.as_ref(),
            skill_read_permissions.as_ref(),
        );
        let additional_permissions = merge_permission_profiles(
            prepared.permissions.additional_permissions.as_ref(),
            internal_permissions.as_ref(),
        );
        let executor_managed = self.uses_executor_managed_process_sandbox(req);
        let permissions = TerminalPermissions::for_launch(
            &prepared.turn_environment,
            &ctx.step_context.turn,
            if executor_managed {
                TerminalSandboxSource::Executor
            } else {
                TerminalSandboxSource::Native
            },
            if attempt.is_escalated() {
                SandboxPermissions::RequireEscalated
            } else {
                SandboxPermissions::UseDefault
            },
            prepared.permissions.additional_permissions.as_ref(),
            internal_permissions.as_ref(),
        );
        let baseline_file_system = prepared
            .turn_environment
            .permission_profile()
            .file_system_sandbox_policy();
        let permissions = if baseline_file_system.has_denied_read_restrictions()
            && attempt.exec_server_permissions.file_system_sandbox_policy() != baseline_file_system
        {
            permissions.with_filesystem_escalation()
        } else {
            permissions
        };

        let Some((program, args)) = command.split_first() else {
            return Err(ToolError::Rejected(
                "missing command line for PTY".to_string(),
            ));
        };
        let options = unified_exec_options(attempt.network_denial_cancellation_token.clone());
        #[cfg(target_os = "macos")]
        let runtime_socket = guard
            .as_ref()
            .map(|guard| PathUri::from_host_native_path(&guard.socket))
            .transpose()
            .map_err(|err| ToolError::Rejected(format!("invalid shell guard socket: {err}")))?;
        #[cfg(not(target_os = "macos"))]
        let runtime_socket = None;
        let request = if executor_managed {
            let mut request = attempt
                .env_for_exec_server(
                    command,
                    prepared.cwd.clone(),
                    env,
                    additional_permissions.as_ref(),
                    options,
                )
                .await
                .map_err(ToolError::Codex)?;
            if let Some(sandbox) = request.exec_server_sandbox.as_mut() {
                sandbox.runtime_socket = runtime_socket;
            }
            request
        } else {
            let command = SandboxCommand {
                program: program.as_str().into(),
                args: args.to_vec(),
                cwd: prepared.cwd.clone(),
                env,
                additional_permissions,
            };
            attempt
                .env_for(command, options, runtime_socket.as_ref())
                .await
                .map_err(ToolError::Codex)?
        };
        let process = self
            .manager
            .open_session_with_exec_env(
                req.process_id,
                ctx,
                request,
                req.exec_server_env_config.clone(),
                req.shell_snapshot.clone(),
                windows_sandbox_proxy_settings_mode,
                prepared.tty,
                prepared.turn_environment.environment().as_ref(),
            )
            .await;
        self.reported_launch_failure = matches!(&process, Err(ToolError::Rejected(_)));
        let mut process = with_launch_failure_events(process, prepared, ctx).await?;
        *process
            .skill_read_receipt
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = skill_read_receipt;
        process._shell_snapshot = shell_snapshot;
        Ok(UnifiedExecAttempt {
            process,
            metrics_sidecar,
            permissions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PermissionProfileSnapshot;
    use crate::environment_selection::EnvironmentConfigOrigin;
    use crate::exec::DEFAULT_EXEC_COMMAND_TIMEOUT_MS;
    use crate::shell::Shell;
    use crate::shell::ShellInvocation;
    use crate::tools::handlers::EffectiveAdditionalPermissions;
    use crate::tools::handlers::unified_exec::ResolvedCommand;
    use crate::tools::sandboxing::ToolRuntime;
    use codex_exec_server::Environment;
    use codex_exec_server::LOCAL_ENVIRONMENT_ID;
    use codex_protocol::config_types::WindowsSandboxLevel;
    use codex_protocol::models::PermissionProfile;
    use codex_protocol::protocol::EnvironmentConfig;
    use codex_protocol::protocol::EnvironmentConfigState;
    use codex_protocol::protocol::TurnEnvironmentSelection;
    use codex_utils_absolute_path::AbsolutePathBuf;
    use codex_utils_path_uri::PathUri;
    use pretty_assertions::assert_eq;
    use std::sync::Arc;
    use std::time::Duration;
    use tempfile::tempdir;

    fn test_turn_environment(cwd: PathUri) -> TurnEnvironment {
        TurnEnvironment::new(
            TurnEnvironmentSelection {
                selected_capability_roots: Default::default(),
                environment_id: LOCAL_ENVIRONMENT_ID.to_string(),
                cwd,
                workspace_roots: Vec::new(),
                config: EnvironmentConfigState::Ready(EnvironmentConfig {
                    environment_hooks: Default::default(),
                    allow_login_shell: true,
                    workspace_roots: Vec::new(),
                    windows_sandbox_level: WindowsSandboxLevel::Disabled,
                    windows_sandbox_type: codex_protocol::sandbox::SandboxType::None,
                    use_legacy_landlock: false,
                    permission_profile: PermissionProfileSnapshot::legacy(
                        PermissionProfile::read_only(),
                    ),
                    shell_environment_policy: Default::default(),
                    exec_policy: None,
                    mcp_policy: None,
                    selected_capability_roots: Vec::new(),
                }),
            },
            EnvironmentConfigOrigin::Thread,
            Arc::new(Environment::default_for_tests()),
            /*shell*/ None,
        )
    }

    #[test]
    fn unified_exec_options_combines_default_timeout_with_network_denial_cancellation() {
        let cancellation = CancellationToken::new();
        let options = unified_exec_options(Some(cancellation.clone()));

        assert_eq!(options.capture_policy, ExecCapturePolicy::ShellTool);
        match options.expiration {
            ExecExpiration::TimeoutOrCancellation {
                timeout,
                cancellation: actual,
            } => {
                assert_eq!(
                    timeout,
                    Duration::from_millis(DEFAULT_EXEC_COMMAND_TIMEOUT_MS)
                );
                cancellation.cancel();
                assert!(actual.is_cancelled());
            }
            other => panic!("expected timeout-or-cancellation expiration, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn session_approval_is_scoped_to_the_exec_environment() {
        use crate::session::tests::make_session_and_context_with_rx;
        use crate::tools::ApprovalContext;
        use codex_protocol::protocol::ReviewDecision;

        let (session, turn, events) = make_session_and_context_with_rx().await;
        *session.active_turn.lock().await = Some(crate::state::ActiveTurn::default());
        let manager = UnifiedExecProcessManager::default();
        let runtime = UnifiedExecRuntime::new(&manager);
        let mut prepared = test_prepared_command();

        for (id, environment_id, expect_prompt) in [
            ("first", "remote", true),
            ("second", "other", true),
            ("third", "remote", false),
        ] {
            prepared.turn_environment.selection.environment_id = environment_id.to_string();
            let action = runtime
                .approval_action(&test_request(&prepared), id)
                .unwrap();
            let context = ApprovalContext {
                exec_requirement: None,
                review_context: (&turn).into(),
                cancellation_token: None,
                call_id: id.to_string(),
                tool_name: codex_tools::ToolName::plain("exec_command"),
                strict_auto_review: false,
                approval_reason: None,
                retry_reason: None,
                network_approval_context: None,
            };

            let approval = session.request_user_approval(&action, &context);
            tokio::pin!(approval);
            let resolution = tokio::select! {
                resolution = &mut approval => {
                    assert!(!expect_prompt, "approval reused across environments");
                    resolution
                }
                request = async {
                    loop {
                        if let EventMsg::ExecApprovalRequest(request) = events.recv().await.unwrap().msg {
                            break request;
                        }
                    }
                } => {
                    assert!(expect_prompt, "expected the session approval to be reused");
                    assert_eq!(request.environment_id.as_deref(), Some(environment_id));
                    session.notify_approval(
                        &request.call_id,
                        ReviewDecision::ApprovedForSession,
                    ).await;
                    approval.await
                }
            };
            assert_eq!(resolution.decision, ReviewDecision::ApprovedForSession);
        }
    }

    #[tokio::test]
    async fn unified_exec_uses_the_trusted_sandbox_cwd() {
        let cwd_dir = tempdir().expect("create process temp dir");
        let sandbox_dir = tempdir().expect("create sandbox temp dir");
        let cwd =
            AbsolutePathBuf::try_from(cwd_dir.path().to_path_buf()).expect("absolute temp dir");
        let sandbox_cwd = AbsolutePathBuf::try_from(sandbox_dir.path().to_path_buf())
            .expect("absolute sandbox temp dir");
        let manager = UnifiedExecProcessManager::default();
        let runtime = UnifiedExecRuntime::new(&manager);
        let mut prepared = test_prepared_command();
        prepared.cwd = cwd.into();
        prepared.turn_environment = test_turn_environment(sandbox_cwd.clone().into());
        let request = test_request(&prepared);

        assert_eq!(
            runtime.sandbox_cwd(&request),
            Some(&PathUri::from_abs_path(&sandbox_cwd))
        );
    }

    fn test_prepared_command() -> PreparedExecCommand {
        let cwd = AbsolutePathBuf::try_from(std::env::current_dir().unwrap())
            .expect("current dir is absolute");
        PreparedExecCommand {
            resolved: ResolvedCommand {
                command: vec!["zsh".to_string(), "-c".to_string(), "echo hi".to_string()],
                shell: ShellInvocation {
                    shell: Shell {
                        shell_type: ShellType::Zsh,
                        shell_path: "zsh".into(),
                    },
                    use_login_shell: false,
                },
            },
            hook_command: "echo hi".to_string(),
            turn_environment: test_turn_environment(cwd.clone().into()),
            cwd: cwd.into(),
            permissions: EffectiveAdditionalPermissions {
                sandbox_permissions: SandboxPermissions::UseDefault,
                additional_permissions: None,
                permissions_preapproved: false,
            },
            justification: None,
            prefix_rule: None,
            tty: false,
            yield_time_ms: 10_000,
            max_output_tokens: None,
            completion_timeout: None,
        }
    }

    fn test_request(prepared: &PreparedExecCommand) -> UnifiedExecRequest<'_> {
        UnifiedExecRequest {
            prepared,
            process_id: 1000,
            env: HashMap::new(),
            exec_server_env_config: None,
            shell_snapshot: None,
            explicit_env_overrides: HashMap::new(),
            network: None,
            exec_approval_requirement: ExecApprovalRequirement::Skip {
                bypass_sandbox: false,
                proposed_execpolicy_amendment: None,
            },
        }
    }
}

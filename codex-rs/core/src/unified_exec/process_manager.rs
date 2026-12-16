use crate::unified_exec::output::CapturedStream;
use rand::Rng;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use tokio::sync::watch;
use tokio::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;
use uuid::Uuid;

use super::oneshot::Completion;
use super::process::OutputDrainPolicy;

use super::command_log::CommandStatus;
use super::command_log::HandoffReason;
use crate::codex_thread::BackgroundTerminalInfo;
use crate::exec_env::CODEX_PERMISSION_PROFILE_ENV_VAR;
use crate::exec_env::CODEX_THREAD_ID_ENV_VAR;
use crate::exec_env::CODEX_VERSION_ENV_VAR;
use crate::exec_env::MEKUGI_CHANGE_HISTORY_DIR_ENV_VAR;
use crate::exec_env::SESSION_TMP_ENV_VAR;
use crate::exec_env::create_env;
use crate::exec_env::inject_permission_profile_env;
use crate::exec_env::inject_session_env;
use crate::exec_env::set_tool_call_id_env_var;
use crate::guardian::GuardianReviewContext;
use crate::tools::ApprovalContext;
use crate::tools::context::ExecCommandToolOutput;
use crate::tools::events::ToolEmitter;
use crate::tools::events::ToolEventCtx;
use crate::tools::events::ToolEventFailure;
use crate::tools::events::ToolEventStage;
use crate::tools::orchestrator::ToolOrchestrator;
use crate::tools::runtimes::unified_exec::UnifiedExecAttempt;
use crate::tools::runtimes::unified_exec::UnifiedExecRequest as UnifiedExecToolRequest;
use crate::tools::runtimes::unified_exec::UnifiedExecRuntime;
use crate::tools::sandboxing::ToolError;
use crate::unified_exec::ExecCommandRequest;
use crate::unified_exec::ExecRequest;
use crate::unified_exec::ExecServerEnvConfig;
use crate::unified_exec::INTERACTIVE_BATCH;
use crate::unified_exec::MAX_UNIFIED_EXEC_PROCESSES;
use crate::unified_exec::ProcessEntry;
use crate::unified_exec::ProcessStore;
use crate::unified_exec::TerminalSession;
use crate::unified_exec::UnifiedExecContext;
use crate::unified_exec::UnifiedExecError;
use crate::unified_exec::UnifiedExecProcessManager;
use crate::unified_exec::WriteStdinInteractionEvent;
use crate::unified_exec::WriteStdinRequest;
use crate::unified_exec::async_watcher::emit_exec_end_for_unified_exec;
use crate::unified_exec::async_watcher::emit_failed_exec_end_for_unified_exec;
use crate::unified_exec::async_watcher::spawn_exit_watcher;
use crate::unified_exec::async_watcher::start_streaming_output;
use crate::unified_exec::generate_chunk_id;
use crate::unified_exec::process::OutputBuffers;
use crate::unified_exec::process::OutputHandles;
use crate::unified_exec::process::UnifiedExecProcess;
use crate::unified_exec::shell_snapshot::shell_snapshot_request;
use crate::unified_exec::trace_id;
use codex_core_plugins::PLUGIN_METRICS_OUTPUT_ENV_VAR;
use codex_core_plugins::PluginCommandAttribution;
use codex_core_plugins::strip_output_env;
use codex_protocol::config_types::ShellEnvironmentPolicy;
use codex_protocol::error::CodexErr;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::error::SandboxErr;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::ExecCommandSource;
use codex_protocol::protocol::ExecCommandStatus;
use codex_protocol::protocol::TerminalInteractionEvent;
use codex_protocol::shell_environment::is_non_inheritable_tool_env_var;
use codex_utils_head_tail_buffer::HeadTailBuffer;
use codex_utils_output_truncation::approx_tokens_from_byte_count;
use codex_utils_path_uri::PathUri;

const UNIFIED_EXEC_ENV: [(&str, &str); 10] = [
    ("NO_COLOR", "1"),
    ("TERM", "dumb"),
    ("LANG", "C.UTF-8"),
    ("LC_CTYPE", "C.UTF-8"),
    ("LC_ALL", "C.UTF-8"),
    ("COLORTERM", ""),
    ("PAGER", "cat"),
    ("GIT_PAGER", "cat"),
    ("GH_PAGER", "cat"),
    ("CODEX_CI", "1"),
];
const MAX_STDIN_APPROVAL_BYTES: usize = 8_000;
const INTERRUPT: &str = "\u{3}";

/// Test-only override for deterministic unified exec process IDs.
///
/// In production builds this value should remain at its default (`false`) and
/// must not be toggled.
static FORCE_DETERMINISTIC_PROCESS_IDS: AtomicBool = AtomicBool::new(false);

pub(super) fn set_deterministic_process_ids_for_tests(enabled: bool) {
    FORCE_DETERMINISTIC_PROCESS_IDS.store(enabled, Ordering::Relaxed);
}

fn deterministic_process_ids_forced_for_tests() -> bool {
    FORCE_DETERMINISTIC_PROCESS_IDS.load(Ordering::Relaxed)
}

pub(super) fn should_use_deterministic_process_ids() -> bool {
    cfg!(test) || deterministic_process_ids_forced_for_tests()
}

pub(super) fn apply_unified_exec_env(mut env: HashMap<String, String>) -> HashMap<String, String> {
    for (key, value) in UNIFIED_EXEC_ENV {
        env.insert(key.to_string(), value.to_string());
    }
    env
}

pub(crate) fn exec_env_policy_from_shell_policy(
    policy: &ShellEnvironmentPolicy,
) -> codex_exec_server::ExecEnvPolicy {
    let mut exclude = policy
        .exclude
        .iter()
        .map(std::string::ToString::to_string)
        .collect::<Vec<_>>();
    exclude.extend([
        CODEX_PERMISSION_PROFILE_ENV_VAR.to_string(),
        CODEX_VERSION_ENV_VAR.to_string(),
        PLUGIN_METRICS_OUTPUT_ENV_VAR.to_string(),
    ]);
    let mut r#set = if policy.caller_environment.is_some() {
        create_env(policy, None)
    } else {
        policy.r#set.clone()
    };
    r#set.retain(|key, _| {
        ![
            CODEX_PERMISSION_PROFILE_ENV_VAR,
            CODEX_VERSION_ENV_VAR,
            PLUGIN_METRICS_OUTPUT_ENV_VAR,
        ]
        .iter()
        .any(|runtime_key| key.eq_ignore_ascii_case(runtime_key))
            && !is_non_inheritable_tool_env_var(key)
    });
    codex_exec_server::ExecEnvPolicy {
        inherit: if policy.caller_environment.is_some() {
            codex_protocol::config_types::ShellEnvironmentPolicyInherit::None
        } else {
            policy.inherit.clone()
        },
        ignore_default_excludes: policy.ignore_default_excludes,
        exclude,
        r#set,
        include_only: policy
            .include_only
            .iter()
            .map(std::string::ToString::to_string)
            .collect(),
    }
}

fn env_overlay_for_exec_server(
    request_env: &HashMap<String, String>,
    local_policy_env: &HashMap<String, String>,
) -> HashMap<String, String> {
    request_env
        .iter()
        .filter(|(key, value)| {
            !is_non_inheritable_tool_env_var(key)
                && (matches!(
                    key.as_str(),
                    CODEX_PERMISSION_PROFILE_ENV_VAR
                        | CODEX_VERSION_ENV_VAR
                        | MEKUGI_CHANGE_HISTORY_DIR_ENV_VAR
                        | SESSION_TMP_ENV_VAR
                ) || local_policy_env.get(*key) != Some(*value))
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn exec_server_env_for_request(
    request: &ExecRequest<'_>,
) -> (
    Option<codex_exec_server::ExecEnvPolicy>,
    HashMap<String, String>,
) {
    if let Some(exec_server_env_config) = request.exec_server_env_config {
        let mut env =
            env_overlay_for_exec_server(&request.env, &exec_server_env_config.local_policy_env);
        if request.shell_snapshot.is_some()
            && !exec_server_env_config.policy.r#set.contains_key("PATH")
        {
            env.remove("PATH");
        }
        (Some(exec_server_env_config.policy.clone()), env)
    } else {
        (None, request.env.clone())
    }
}

fn exec_server_params_for_request(
    process_id: i32,
    request: ExecRequest<'_>,
    tool_ctx: Option<&UnifiedExecContext>,
    tty: bool,
) -> codex_exec_server::ExecParams {
    let (env_policy, env) = exec_server_env_for_request(&request);
    // Threads sharing an executor and sandbox retries can reuse a public handle
    // while the executor still retains its previous process.
    let exec_server_process_id = format!("{process_id}-{}", Uuid::new_v4());
    codex_exec_server::ExecParams {
        process_id: exec_server_process_id.into(),
        metadata: tool_ctx.map(|ctx| codex_exec_server::ExecMetadata {
            thread_id: Some(ctx.session.thread_id()),
            tool_call_id: Some(ctx.call_id.clone()),
        }),
        argv: request.command,
        cwd: request.cwd,
        env_policy,
        shell_snapshot: request.shell_snapshot.cloned(),
        env,
        tty,
        pipe_stdin: false,
        arg0: None,
        sandbox: None,
    }
}

/// Borrowed process state prepared for a `write_stdin` operation.
struct PreparedProcessHandles {
    process: Arc<UnifiedExecProcess>,
    output: OutputHandles,
    pause_state: Option<watch::Receiver<bool>>,
    call_id: String,
    hook_command: String,
    tool_cwd: Option<PathUri>,
    process_id: i32,
    tty: bool,
}

pub(super) struct InitialExecCommandGuard {
    active: Option<Arc<AtomicBool>>,
    foreground: Option<Arc<UnifiedExecProcess>>,
    collection_finished: CancellationToken,
}

impl InitialExecCommandGuard {
    fn accept(mut self, token: &CancellationToken) -> Result<(), UnifiedExecError> {
        if let Some(process) = &self.foreground {
            if token.is_cancelled() {
                return Err(UnifiedExecError::Cancelled);
            }
            process.background.store(true, Ordering::Release);
            self.foreground = None;
        }
        Ok(())
    }
}

impl Drop for InitialExecCommandGuard {
    fn drop(&mut self) {
        if let Some(active) = self.active.as_ref() {
            active.store(false, Ordering::Release);
        }
        if let Some(process) = self.foreground.take() {
            process.cancel_foreground.cancel();
        }
        self.collection_finished.cancel();
    }
}

#[allow(clippy::too_many_arguments)]
async fn emit_failed_initial_exec_end_if_unstored(
    process_stored: bool,
    sandbox_type: Option<codex_protocol::sandbox::SandboxType>,
    context: &UnifiedExecContext,
    request: &ExecCommandRequest,
    cwd: PathUri,
    plugin_attribution: Option<PluginCommandAttribution>,
    output_buffer: Arc<tokio::sync::Mutex<OutputBuffers>>,
    fallback_output: String,
    message: String,
    wall_time: Duration,
) {
    if process_stored {
        return;
    }

    emit_failed_exec_end_for_unified_exec(
        sandbox_type,
        Arc::clone(&context.session),
        Arc::clone(&context.step_context.turn),
        context.call_id.clone(),
        request.prepared.resolved.command.clone(),
        cwd,
        Some(request.process_id.to_string()),
        plugin_attribution,
        output_buffer,
        fallback_output,
        message,
        wall_time,
    )
    .await;
}

impl TerminalSession {
    #[tracing::instrument(level = "trace", skip_all)]
    pub(super) async fn completed_result(&self, budget: usize) -> ExecCommandToolOutput {
        let process = &self.process;
        let (original_token_count, mut raw_output) = {
            let buffers = process.output_handles().output_buffer.lock().await;
            let original_token_count = usize::try_from(approx_tokens_from_byte_count(
                buffers.transcript.total_bytes(),
            ))
            .unwrap_or(usize::MAX);
            let raw_output = CapturedStream::from(&buffers.transcript);
            (original_token_count, raw_output)
        };
        let details = process.result_details(&mut raw_output, Some(budget)).await;
        ExecCommandToolOutput {
            details,
            event_call_id: self.call_id.clone(),
            chunk_id: generate_chunk_id(),
            wall_time: process
                .elapsed
                .get()
                .copied()
                .unwrap_or_else(|| process.started_at.elapsed()),
            raw_output,
            truncation_policy: codex_utils_output_truncation::TruncationPolicy::Tokens(budget),
            max_output_tokens: Some(budget),
            process_id: None,
            exit_code: process.exit_code(),
            original_token_count: Some(original_token_count),
            hook_command: Some(self.hook_command.clone()),
            tool_cwd: self.tool_cwd.clone(),
            truncated_output_dir: None,
        }
    }
}

impl UnifiedExecProcessManager {
    pub(crate) async fn allocate_process_id(&self) -> i32 {
        loop {
            let mut store = self.process_store.lock().await;

            let process_id = if should_use_deterministic_process_ids() {
                // test or deterministic mode
                store
                    .reserved_process_ids
                    .iter()
                    .copied()
                    .max()
                    .map(|m| std::cmp::max(m, 999) + 1)
                    .unwrap_or(1000)
            } else {
                // production mode → random
                rand::rng().random_range(1_000..100_000)
            };

            if store.reserved_process_ids.contains(&process_id) {
                continue;
            }

            store.reserved_process_ids.insert(process_id);
            return process_id;
        }
    }

    pub(crate) async fn release_process_id(&self, process_id: i32) {
        self.release_process(process_id, /*expected_process*/ None)
            .await;
    }

    pub(super) async fn release_process(
        &self,
        process_id: i32,
        expected_process: Option<&Arc<UnifiedExecProcess>>,
    ) {
        let removed = {
            let mut store = self.process_store.lock().await;
            if let Some(expected) = expected_process
                && !store
                    .processes
                    .get(&process_id)
                    .is_some_and(|entry| Arc::ptr_eq(&entry.process, expected))
            {
                return;
            }
            store.remove(process_id)
        };
        drop(removed);
    }

    #[tracing::instrument(
        name = "unified_exec.exec_command",
        level = "info",
        skip_all,
        fields(
            conversation.id = %context.session.thread_id,
            turn_id = trace_id(&context.step_context.turn.sub_id),
            call_id = trace_id(&context.call_id),
            unified_exec_process_id = request.process_id,
            mode = "resumable",
            outcome = tracing::field::Empty,
        )
    )]
    pub(crate) async fn exec_command(
        &self,
        request: ExecCommandRequest,
        context: &UnifiedExecContext,
    ) -> Result<ExecCommandToolOutput, UnifiedExecError> {
        // The dispatcher may disappear halfway through publishing an item.
        // Cancellation stops startup or collection, never a partial history write.
        let child = UnifiedExecContext::new(
            Arc::clone(&context.session),
            Arc::clone(&context.step_context),
            context.cancellation_token.child_token(),
            context.call_id.clone(),
        );
        let _cancel_on_drop = child.cancellation_token.clone().drop_guard();
        let task = async move {
            child
                .session
                .services
                .unified_exec_manager
                .exec_command_inner(request, &child, /*completion*/ None)
                .await
        };
        let result = self
            .command_writes
            .spawn(task.in_current_span())
            .await
            .map_err(|err| UnifiedExecError::process_failed(err.to_string()))?
            .and_then(|(output, guard)| {
                // A detached task may finish building details after its caller is gone.
                // Only the caller receiving the ID may release foreground ownership.
                guard.accept(&context.cancellation_token)?;
                Ok(output)
            });
        let outcome = match &result {
            Ok(output) if output.process_id.is_some() => "yielded",
            Ok(_) => "exited",
            Err(_) if context.cancellation_token.is_cancelled() => "cancelled",
            Err(_) => "failed",
        };
        tracing::Span::current().record("outcome", outcome);
        result
    }

    pub(super) async fn exec_command_inner(
        &self,
        request: ExecCommandRequest,
        context: &UnifiedExecContext,
        mut completion: Option<&mut Completion<'_>>,
    ) -> Result<(ExecCommandToolOutput, InitialExecCommandGuard), UnifiedExecError> {
        let prepared = &request.prepared;
        let command = &prepared.resolved.command;
        let cwd = prepared.cwd.clone();
        if prepared
            .timeout
            .is_some_and(|timeout| Instant::now().checked_add(timeout).is_none())
        {
            self.release_process_id(request.process_id).await;
            return Err(UnifiedExecError::process_failed(
                "timeout_ms is too large".into(),
            ));
        }
        if self.command_writes.is_closed() {
            self.release_process_id(request.process_id).await;
            return Err(UnifiedExecError::process_failed(
                "session shutting down".into(),
            ));
        }
        let start = async {
            let watch = self.shell_roots.watch(&request, context).await;
            let process = self.open_session_with_approval(&request, context).await;
            (watch, process)
        };
        let (watch, process) = tokio::select! {
            biased;
            _ = context.cancellation_token.cancelled(), if completion.is_none() => {
                self.release_process_id(request.process_id).await;
                return Err(UnifiedExecError::process_failed("command cancelled".into()));
            }
            result = start => result,
        };
        let attempt = match process {
            Ok(attempt) => attempt,
            Err(err) => {
                self.release_process_id(request.process_id).await;
                return Err(err);
            }
        };
        let UnifiedExecAttempt {
            mut process,
            permissions,
        } = attempt;
        // The startup grace honors both deadlines. One-shot execution owns
        // its own timeout and cancellation after launch.
        if completion.is_some() {
            process.deadline = None;
        }
        // From here the tracked task completes publication even if its caller drops.
        process.mark_managed();
        process.capture_shell_exit(watch, &self.publications, context);
        let output_receiver = process.take_output_receiver();
        let process = Arc::new(process);
        if let Some(completion) = completion.as_ref() {
            let _ = completion.process.set(Arc::clone(&process));
        }

        let output_buffer = Arc::clone(&process.output_handles().output_buffer);
        let model_context = context.step_context.model_context();
        let mut event_ctx = ToolEventCtx::new(
            context.session.as_ref(),
            context.step_context.turn.as_ref(),
            &context.call_id,
        );
        event_ctx.model_context = Some(&model_context);
        let plugin_attribution = if prepared.turn_environment.environment().is_remote() {
            let file_system = prepared.turn_environment.environment().get_filesystem();
            tokio::select! {
                biased;
                _ = context.cancellation_token.cancelled() => None,
                attribution = context.step_context.turn
                    .plugin_attribution_for_executor_command(command, &cwd, file_system.as_ref()) => attribution,
            }
        } else {
            cwd.to_abs_path().ok().and_then(|cwd| {
                context
                    .step_context
                    .turn
                    .plugin_attribution_for_command(command, &cwd)
            })
        };
        let emitter = ToolEmitter::unified_exec(
            command,
            cwd.clone(),
            ExecCommandSource::UnifiedExecStartup,
            Some(request.process_id.to_string()),
            plugin_attribution.clone(),
        );
        emitter.emit(event_ctx, ToolEventStage::Begin).await;
        // Serialize remote collection with terminal input and final transcript publication.
        let _interaction_guard =
            if process.output_handles().drain_policy == OutputDrainPolicy::WaitForOutputClosure {
                Some(process.interaction_lock().lock_owned().await)
            } else {
                None
            };
        start_streaming_output(&process, context, output_receiver);
        let start = process.started_at;
        // Persist live sessions and remote output that remains pending after an early exit.
        let process_stored = prepared.background
            || (!process.has_exited() && process.exit_code().is_none())
            || (process.output_handles().drain_policy == OutputDrainPolicy::WaitForOutputClosure
                && !process.output_handles().output_closed.is_cancelled());
        let mut initial_exec_command_guard = InitialExecCommandGuard {
            active: None,
            foreground: completion.is_none().then(|| Arc::clone(&process)),
            collection_finished: process.output_handles().collection_finished.clone(),
        };
        if process_stored {
            let initial_exec_command_active = Arc::new(AtomicBool::new(true));
            initial_exec_command_guard.active = Some(Arc::clone(&initial_exec_command_active));
            self.store_process(
                Arc::clone(&process),
                context,
                command,
                prepared.hook_command.clone(),
                cwd.clone(),
                prepared.turn_environment.selection.environment_id.clone(),
                permissions,
                plugin_attribution.clone(),
                start,
                request.process_id,
                prepared.tty,
                None,
                Arc::clone(&output_buffer),
                Arc::clone(&initial_exec_command_active),
            )
            .await?;
        }
        let wait = if let Some(completion) = completion.as_ref() {
            completion.timeout
        } else if prepared.background {
            Duration::ZERO
        } else if prepared.tty {
            INTERACTIVE_BATCH
        } else {
            self.foreground_wait
        };
        let deadline = start
            .checked_add(wait)
            .ok_or_else(|| UnifiedExecError::process_failed("timeout_ms is too large".into()))?;
        let resumable = completion.is_none();
        let collect = async {
            if let Some(completion) = completion.as_mut() {
                Self::collect_one_shot_output(
                    &process,
                    &context.session.services.elicitations,
                    deadline,
                    completion,
                )
                .await
            } else if prepared.background {
                HeadTailBuffer::default()
            } else {
                Self::collect_output_until_deadline(
                    process.output_handles(),
                    Some(context.session.subscribe_elicitation_pause_state()),
                    deadline,
                )
                .await
            }
        };
        let mut collected_output = tokio::select! {
            biased;
            _ = context.cancellation_token.cancelled() => {
                if process_stored && resumable {
                    // The watcher now owns terminal publication. Dropping the initial
                    // guard stops only this still-foreground command, not an earlier handoff.
                    return Err(UnifiedExecError::process_failed("command cancelled".into()));
                }
                // Do not wait on another tool's approval to persist an interrupted command.
                HeadTailBuffer::default()
            }
            output = collect => output,
        };
        let mut original_token_count = usize::try_from(approx_tokens_from_byte_count(
            collected_output.total_bytes(),
        ))
        .unwrap_or(usize::MAX);
        let mut output_omitted_bytes = NonZeroUsize::new(collected_output.omitted_bytes());
        let mut collected = CapturedStream::from(&collected_output);
        let wall_time = Instant::now().saturating_duration_since(start);
        if !process_stored {
            // Without an exit watcher, this call owns terminal publication.
            process.output_drained_notify().notified().await;
        }

        let chunk_id = generate_chunk_id();
        if let Some(message) = process.failure_message() {
            emit_failed_initial_exec_end_if_unstored(
                process_stored,
                process.sandbox_type(),
                context,
                &request,
                cwd.clone(),
                plugin_attribution.clone(),
                Arc::clone(&output_buffer),
                collected.text,
                message.clone(),
                wall_time,
            )
            .await;
            self.release_process_id(request.process_id).await;
            return Err(UnifiedExecError::process_failed(message));
        }
        let process_id = request.process_id;
        let (response_process_id, exit_code) = if prepared.background {
            (Some(process_id), None)
        } else if process_stored {
            let retention = if completion.is_some() {
                OutputRetention::UntilExit
            } else {
                OutputRetention::UntilCollected
            };
            match self
                .refresh_process_state(process_id, &process, retention)
                .await
            {
                ProcessStatus::Alive { process_id, .. } => (Some(process_id), None),
                ProcessStatus::Exited { exit_code } => {
                    process.cancellation_token().cancel();
                    let trailing = std::mem::take(&mut output_buffer.lock().await.pending);
                    if trailing.retained_bytes() > 0 || trailing.omitted_bytes() > 0 {
                        collected_output.push_buffer(trailing);
                        original_token_count = usize::try_from(approx_tokens_from_byte_count(
                            collected_output.total_bytes(),
                        ))
                        .unwrap_or(usize::MAX);
                        output_omitted_bytes = NonZeroUsize::new(collected_output.omitted_bytes());
                        collected = CapturedStream::from(&collected_output);
                    }
                    if !completion
                        .as_ref()
                        .is_some_and(|completion| completion.timed_out)
                    {
                        process
                            .check_for_sandbox_denial_with_text(&collected.text)
                            .await
                            .map_err(|err| {
                                err.with_output_collection_metadata(
                                    original_token_count,
                                    output_omitted_bytes,
                                )
                            })?;
                    }
                    process.record_skill_reads();
                    (None, exit_code)
                }
                ProcessStatus::Unknown => {
                    return Err(UnifiedExecError::UnknownProcessId { process_id });
                }
            }
        } else {
            // Short-lived command: emit the completed command item immediately
            // using the same helper as the background watcher.
            let exit_code = process.exit_code();
            let exit = exit_code.unwrap_or(-1);
            process.wait_for_evidence().await;
            process.record_skill_reads();
            emit_exec_end_for_unified_exec(
                process.sandbox_type(),
                Arc::clone(&context.session),
                Arc::clone(&context.step_context.turn),
                context.call_id.clone(),
                command.clone(),
                cwd.clone(),
                Some(process_id.to_string()),
                plugin_attribution.clone(),
                Arc::clone(&output_buffer),
                &collected.text,
                exit,
                wall_time,
                process.timed_out(),
            )
            .await;

            self.release_process_id(request.process_id).await;
            process
                .check_for_sandbox_denial_with_text(&collected.text)
                .await
                .map_err(|err| {
                    err.with_output_collection_metadata(original_token_count, output_omitted_bytes)
                })?;
            (None, exit_code)
        };

        if response_process_id.is_none() {
            process.wait_for_evidence().await;
        }
        let mut details = if prepared.background {
            Default::default()
        } else {
            process
                .result_details(&mut collected, prepared.max_output_tokens)
                .await
        };
        if response_process_id.is_some() {
            details.status = if prepared.background {
                CommandStatus::Backgrounded(HandoffReason::Requested)
            } else if prepared.tty {
                CommandStatus::Interactive
            } else {
                CommandStatus::Backgrounded(HandoffReason::ForegroundWaitElapsed)
            };
        } else {
            initial_exec_command_guard.foreground = None;
        }
        let response = ExecCommandToolOutput {
            details,
            event_call_id: context.call_id.clone(),
            chunk_id,
            wall_time,
            raw_output: collected,
            truncation_policy: context
                .step_context
                .settings
                .model_info
                .truncation_policy
                .into(),
            max_output_tokens: prepared.max_output_tokens,
            process_id: response_process_id,
            exit_code,
            original_token_count: Some(original_token_count),
            hook_command: Some(prepared.hook_command.clone()),
            tool_cwd: (!prepared.turn_environment.environment().is_remote())
                .then(|| prepared.cwd.clone()),
            truncated_output_dir: Some(codex_utils_output_truncation::truncated_output_dir(
                &crate::exec_env::session_tmp_path(context.session.session_id()),
            )),
        };

        Ok((response, initial_exec_command_guard))
    }

    #[tracing::instrument(
        name = "unified_exec.write_stdin",
        level = "info",
        skip_all,
        fields(
            conversation.id = %context.session.thread_id,
            turn_id = trace_id(&context.step_context.turn.sub_id),
            call_id = trace_id(&context.call_id),
            original_exec_call_id = tracing::field::Empty,
            unified_exec_process_id = request.terminal.process_id,
            interaction = "write",
            outcome = tracing::field::Empty,
        )
    )]
    pub(crate) async fn write_stdin(
        &self,
        context: &UnifiedExecContext,
        request: WriteStdinRequest<'_>,
    ) -> Result<ExecCommandToolOutput, UnifiedExecError> {
        let result = self.write_stdin_inner(context, request).await;
        let outcome = match &result {
            Err(UnifiedExecError::Cancelled) => "cancelled",
            Ok(output) if output.process_id.is_some() => "yielded",
            Ok(_) => "exited",
            Err(_) if context.cancellation_token.is_cancelled() => "cancelled",
            Err(_) => "failed",
        };
        tracing::Span::current().record("outcome", outcome);
        result
    }

    async fn write_stdin_inner(
        &self,
        context: &UnifiedExecContext,
        request: WriteStdinRequest<'_>,
    ) -> Result<ExecCommandToolOutput, UnifiedExecError> {
        let process_id = request.terminal.process_id;
        let locked_process = &request.terminal.process;
        if let Some(call_id) = trace_id(&request.terminal.call_id) {
            tracing::Span::current().record("original_exec_call_id", call_id);
        }
        if request.input.is_empty() {
            return Err(UnifiedExecError::process_failed(
                "stdin requires nonempty input".into(),
            ));
        }
        // Serialize writes on the original terminal.
        let _interaction_guard = locked_process.interaction_lock().lock_owned().await;
        // A queued write must observe strict review enabled while it was waiting.
        let strict_auto_review = context.step_context.turn.strict_auto_review_enabled();
        let approval = {
            let store = self.process_store.lock().await;
            let entry = store
                .processes
                .get(&process_id)
                .filter(|entry| Arc::ptr_eq(&entry.process, locked_process))
                .ok_or(UnifiedExecError::UnknownProcessId { process_id })?;
            entry.stdin_approval(context, request.input, strict_auto_review)?
        };
        if let Some((approval, approval_reason)) = approval {
            let unreviewable_input_error = || {
                UnifiedExecError::StdinApproval(ToolError::Rejected(
                    "terminal input and permission details are too large to review safely; use a smaller input or start a new terminal with fewer grants".to_string(),
                ))
            };
            let mut reviewed = codex_guardian_reviewer::guardian_approval_request_to_json(
                &approval
                    .clone()
                    .into_guardian_request(/*exec_command_cwd_convention*/ None)
                    .map_err(|err| {
                        UnifiedExecError::StdinApproval(ToolError::Rejected(err.to_string()))
                    })?,
            )
            .map_err(|_| unreviewable_input_error())?;
            // Launch context uses Guardian's normal request budget, not the stdin limit.
            if let Some(fields) = reviewed.as_object_mut() {
                fields.remove("original_command");
            }
            let reviewed =
                serde_json::to_string_pretty(&reviewed).map_err(|_| unreviewable_input_error())?;
            // Bound the input and permission details plus their reason, including
            // JSON escaping. Reject, never execute an unreviewed tail.
            let oversized =
                reviewed.len().saturating_add(approval_reason.len()) > MAX_STDIN_APPROVAL_BYTES;
            if oversized {
                return Err(unreviewable_input_error());
            }
            let approval_context = ApprovalContext {
                exec_requirement: None,
                review_context: GuardianReviewContext::from(&context.step_context),
                cancellation_token: Some(context.cancellation_token.clone()),
                call_id: context.call_id.clone(),
                strict_auto_review,
                approval_reason: Some(approval_reason),
                retry_reason: None,
                network_approval_context: None,
            };
            context
                .session
                .request_approval(approval, approval_context)
                .await
                .result
                .map_err(UnifiedExecError::StdinApproval)?;
        }

        // Revalidate the identity after approval: a removed process ID can be reused.
        let PreparedProcessHandles {
            process,
            output,
            pause_state,
            call_id,
            hook_command,
            tool_cwd,
            process_id,
            tty,
        } = self
            .prepare_process_handles(process_id, locked_process)
            .await?;
        context
            .session
            .services
            .rollout_thread_trace
            .record_stdin_target(
                &context.step_context.turn.sub_id,
                &context.call_id,
                &call_id,
            );
        // Approval can outlive the originating turn. Do not write to the terminal or
        // consume pending remote output on behalf of an interrupted call.
        if context.cancellation_token.is_cancelled()
            || context.step_context.turn_cancellation.is_cancelled()
        {
            return Err(UnifiedExecError::Cancelled);
        }
        let remote_exited =
            process.has_exited() && output.drain_policy == OutputDrainPolicy::WaitForOutputClosure;
        // A write racing with remote exit still collects the final output.
        if !remote_exited {
            if !tty {
                if request.input == INTERRUPT {
                    process.interrupt().await?;
                } else {
                    return Err(UnifiedExecError::StdinClosed);
                }
            } else {
                match process.write(request.input.as_bytes()).await {
                    Ok(()) => {}
                    Err(err) => {
                        if !process.has_exited() {
                            if matches!(err, UnifiedExecError::ProcessFailed { .. }) {
                                process.terminate();
                                self.release_process(process_id, Some(locked_process)).await;
                            }
                            return Err(err);
                        }
                    }
                }
            }
        }

        let start = Instant::now();
        let deadline = start + INTERACTIVE_BATCH;
        let mut collected_output =
            Self::collect_output_until_deadline(&output, pause_state, deadline).await;
        let wall_time = process.started_at.elapsed();

        let mut original_token_count = usize::try_from(approx_tokens_from_byte_count(
            collected_output.total_bytes(),
        ))
        .unwrap_or(usize::MAX);
        let mut collected = CapturedStream::from(&collected_output);
        let chunk_id = generate_chunk_id();
        if let Some(message) = process.failure_message() {
            self.release_process(process_id, Some(locked_process)).await;
            return Err(UnifiedExecError::process_failed(message));
        }

        // Only finalize remote sessions after both process exit and output collection.
        let status = self
            .refresh_process_state(process_id, locked_process, OutputRetention::UntilCollected)
            .await;
        let (process_id, exit_code, event_call_id) = match status {
            ProcessStatus::Alive {
                call_id,
                process_id,
            } => (Some(process_id), None, call_id),
            ProcessStatus::Exited { exit_code } => {
                process.cancellation_token().cancel();
                let trailing = std::mem::take(&mut output.output_buffer.lock().await.pending);
                if trailing.retained_bytes() > 0 || trailing.omitted_bytes() > 0 {
                    collected_output.push_buffer(trailing);
                    original_token_count = usize::try_from(approx_tokens_from_byte_count(
                        collected_output.total_bytes(),
                    ))
                    .unwrap_or(usize::MAX);
                    collected = CapturedStream::from(&collected_output);
                }
                process.record_skill_reads();
                (None, exit_code, call_id)
            }
            ProcessStatus::Unknown => {
                if process.has_exited() {
                    process.record_skill_reads();
                    (None, process.exit_code(), call_id)
                } else {
                    return Err(UnifiedExecError::UnknownProcessId { process_id });
                }
            }
        };

        if process_id.is_none() {
            process.wait_for_evidence().await;
        }
        let mut details = process
            .result_details(&mut collected, request.max_output_tokens)
            .await;
        if process_id.is_some() {
            details.status = CommandStatus::Interactive;
        }
        let response = ExecCommandToolOutput {
            details,
            event_call_id,
            chunk_id,
            wall_time,
            raw_output: collected,
            truncation_policy: request.truncation_policy,
            max_output_tokens: request.max_output_tokens,
            process_id,
            exit_code,
            original_token_count: Some(original_token_count),
            hook_command: Some(hook_command),
            tool_cwd,
            truncated_output_dir: Some(codex_utils_output_truncation::truncated_output_dir(
                &crate::exec_env::session_tmp_path(context.session.session_id()),
            )),
        };

        if let Some(WriteStdinInteractionEvent { session, turn }) = request.interaction_event {
            let interaction = TerminalInteractionEvent {
                call_id: response.event_call_id.clone(),
                process_id: response
                    .process_id
                    .unwrap_or(request.terminal.process_id)
                    .to_string(),
                stdin: request.input.to_string(),
            };
            session
                .send_event(turn.as_ref(), EventMsg::TerminalInteraction(interaction))
                .await;
        }

        Ok(response)
    }

    async fn refresh_process_state(
        &self,
        process_id: i32,
        expected_process: &Arc<UnifiedExecProcess>,
        retention: OutputRetention,
    ) -> ProcessStatus {
        let mut store = self.process_store.lock().await;
        let Some(entry) = store
            .processes
            .get_mut(&process_id)
            .filter(|entry| Arc::ptr_eq(&entry.process, expected_process))
        else {
            return ProcessStatus::Unknown;
        };

        let process_id = entry.process_id;

        if entry.process.has_exited() {
            let output = entry.process.output_handles();
            // Never wait for output under the shared process-store lock. Retain busy output
            // for the exit watcher; closed, empty output cannot grow again.
            if retention == OutputRetention::UntilCollected
                && output.drain_policy == OutputDrainPolicy::WaitForOutputClosure
                && !entry.process.termination_requested.load(Ordering::Acquire)
                && (!output.output_closed.is_cancelled()
                    || output
                        .output_buffer
                        .try_lock()
                        .map_or(true, |buffer| buffer.pending.total_bytes() > 0))
            {
                return ProcessStatus::Alive {
                    call_id: entry.call_id.clone(),
                    process_id,
                };
            }
            let exit_code = entry.process.exit_code();
            if !entry.process.background.load(Ordering::Acquire) {
                store.remove(process_id);
            }
            ProcessStatus::Exited { exit_code }
        } else {
            ProcessStatus::Alive {
                call_id: entry.call_id.clone(),
                process_id,
            }
        }
    }

    async fn prepare_process_handles(
        &self,
        process_id: i32,
        expected_process: &Arc<UnifiedExecProcess>,
    ) -> Result<PreparedProcessHandles, UnifiedExecError> {
        let mut store = self.process_store.lock().await;
        let entry = store
            .processes
            .get_mut(&process_id)
            .ok_or(UnifiedExecError::UnknownProcessId { process_id })?;
        if !Arc::ptr_eq(&entry.process, expected_process) {
            return Err(UnifiedExecError::UnknownProcessId { process_id });
        }
        entry.last_used = Instant::now();
        let output = entry.process.output_handles().clone();
        let pause_state = entry
            .session
            .upgrade()
            .map(|session| session.subscribe_elicitation_pause_state());
        Ok(PreparedProcessHandles {
            process: Arc::clone(&entry.process),
            output,
            pause_state,
            call_id: entry.call_id.clone(),
            hook_command: entry.hook_command.clone(),
            // Capture the original process's locality before it can be removed
            // from the store. A later turn may select a different environment.
            tool_cwd: (entry.environment_id == codex_exec_server::LOCAL_ENVIRONMENT_ID)
                .then(|| entry.cwd.clone()),
            process_id: entry.process_id,
            tty: entry.tty,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn store_process(
        &self,
        process: Arc<UnifiedExecProcess>,
        context: &UnifiedExecContext,
        command: &[String],
        hook_command: String,
        cwd: PathUri,
        environment_id: String,
        permissions: super::TerminalPermissions,
        plugin_attribution: Option<PluginCommandAttribution>,
        started_at: Instant,
        process_id: i32,
        tty: bool,
        network_denial_monitor: Option<tokio::task::JoinHandle<()>>,
        output_buffer: Arc<tokio::sync::Mutex<OutputBuffers>>,
        initial_exec_command_active: Arc<AtomicBool>,
    ) -> Result<(), UnifiedExecError> {
        let entry = ProcessEntry {
            process: Arc::clone(&process),
            call_id: context.call_id.clone(),
            turn_id: context.step_context.turn.sub_id.clone(),
            process_id,
            cwd: cwd.clone(),
            initial_exec_command_active,
            hook_command,
            tty,
            environment_id,
            permissions,
            session: Arc::downgrade(&context.session),
            last_used: started_at,
        };
        let (registered, pruned_entry) = {
            let mut store = self.process_store.lock().await;
            // Shutdown closes admission before taking this same lock to drain the store.
            if self.command_writes.is_closed() {
                (false, None)
            } else {
                let pruned_entry = Self::prune_processes_if_needed(&mut store);
                store.processes.insert(process_id, entry);
                (true, pruned_entry)
            }
        };
        spawn_exit_watcher(
            Arc::clone(&process),
            context,
            command.to_vec(),
            cwd,
            process_id,
            plugin_attribution,
            output_buffer,
            started_at,
            network_denial_monitor,
        );
        if !registered {
            process.terminate();
            return Err(UnifiedExecError::process_failed(
                "session shutting down".into(),
            ));
        }
        // Install the watcher before cancellable cleanup, and outside the process-store lock.
        if let Some(pruned_entry) = pruned_entry {
            pruned_entry.process.terminate();
        }
        context
            .session
            .send_event(
                context.step_context.turn.as_ref(),
                EventMsg::BackgroundTerminalRegistered,
            )
            .await;
        Ok(())
    }

    pub(crate) async fn open_session_with_exec_env(
        &self,
        process_id: i32,
        tool_ctx: &UnifiedExecContext,
        request: ExecRequest<'_>,
        prepared: &crate::tools::handlers::unified_exec::preparation::PreparedExecCommand,
    ) -> Result<UnifiedExecProcess, ToolError> {
        self.open_session_with_prepared_exec_env(
            process_id,
            request,
            Some(tool_ctx),
            prepared.tty,
            super::process::Launch {
                log_dir: Some(crate::exec_env::session_tmp_path(
                    tool_ctx.session.session_id(),
                )),
                max_output_tokens: prepared.max_output_tokens,
                timeout: prepared.completion_timeout.or(prepared.timeout),
                background: prepared.background,
                interactive: prepared.tty,
            },
            prepared.turn_environment.environment().as_ref(),
        )
        .await
        .map_err(|err| match err {
            UnifiedExecError::SandboxDenied { output, .. } => {
                ToolError::Codex(CodexErr::Sandbox(SandboxErr::Denied {
                    output: Box::new(output),
                }))
            }
            other => ToolError::Rejected(other.to_string()),
        })
    }

    pub(super) async fn open_session_with_prepared_exec_env(
        &self,
        process_id: i32,
        request: ExecRequest<'_>,
        tool_ctx: Option<&UnifiedExecContext>,
        tty: bool,
        launch: super::process::Launch,
        environment: &codex_exec_server::Environment,
    ) -> Result<UnifiedExecProcess, UnifiedExecError> {
        if environment.is_remote() || request.shell_snapshot.is_some() {
            let backend = environment.get_exec_backend();
            let params = exec_server_params_for_request(process_id, request, tool_ctx, tty);
            // Sandbox retries can reuse the public ID for a new executor process.
            tracing::event!(
                name: "codex.unified_exec.process_start_requested",
                target: "codex_otel.trace_safe",
                tracing::Level::INFO,
                event.name = "codex.unified_exec.process_start_requested",
                unified_exec_process_id = process_id,
                process.id = params.process_id.as_str(),
            );
            let started = backend
                .start(params)
                .await
                .map_err(|err| UnifiedExecError::create_process(err.to_string()))?;
            let output_drain_policy = if environment.is_remote() {
                OutputDrainPolicy::WaitForOutputClosure
            } else {
                OutputDrainPolicy::BoundedAfterExit
            };
            return UnifiedExecProcess::from_exec_server_started(
                started,
                output_drain_policy,
                launch,
            )
            .await;
        }

        // TODO(anp): Keep PathUri through the local PTY/process launch boundary.
        let native_cwd = request
            .cwd
            .to_abs_path()
            .map_err(|_| UnifiedExecError::ForeignPath {
                path: request.cwd.clone(),
            })?;

        let (program, args) = request
            .command
            .split_first()
            .ok_or(UnifiedExecError::MissingCommandLine)?;
        let spawn_result = codex_utils_pty::spawn_process(codex_utils_pty::SpawnRequest {
            program: program.as_ref(),
            args,
            cwd: native_cwd.as_path(),
            env: &request.env,
            arg0: &None,
            tty,
            stdin_open: tty,
            inherited_fds: codex_utils_pty::ChildFds::Inherited(&[]),
        })
        .await;
        let spawned =
            spawn_result.map_err(|err| UnifiedExecError::create_process(err.to_string()))?;
        UnifiedExecProcess::from_spawned(spawned, launch).await
    }

    #[tracing::instrument(
        name = "unified_exec.open_session",
        level = "info",
        skip_all,
        fields(outcome = tracing::field::Empty)
    )]
    pub(super) async fn open_session_with_approval(
        &self,
        request: &ExecCommandRequest,
        context: &UnifiedExecContext,
    ) -> Result<UnifiedExecAttempt, UnifiedExecError> {
        let prepared = &request.prepared;
        let shell_environment_policy = prepared.turn_environment.shell_environment_policy();
        let local_policy_env = create_env(shell_environment_policy, /*thread_id*/ None);
        let mut env = local_policy_env.clone();
        #[cfg(windows)]
        env.retain(|name, _| !name.eq_ignore_ascii_case(CODEX_THREAD_ID_ENV_VAR));
        env.insert(
            CODEX_THREAD_ID_ENV_VAR.to_string(),
            context.session.thread_id.to_string(),
        );
        set_tool_call_id_env_var(&mut env, Some(&context.call_id));
        inject_session_env(
            &mut env,
            context.session.session_id(),
            context.session.change_history_dir(),
        );
        let active_permission_profile = prepared.turn_environment.active_permission_profile();
        inject_permission_profile_env(&mut env, active_permission_profile.as_ref());
        let mut env = apply_unified_exec_env(env);
        strip_output_env(&mut env);
        let mut explicit_env_overrides = shell_environment_policy.r#set.clone();
        explicit_env_overrides.insert(
            SESSION_TMP_ENV_VAR.to_string(),
            crate::exec_env::session_tmp_path(context.session.session_id())
                .to_string_lossy()
                .into_owned(),
        );
        explicit_env_overrides.insert(
            MEKUGI_CHANGE_HISTORY_DIR_ENV_VAR.to_string(),
            context
                .session
                .change_history_dir()
                .to_string_lossy()
                .into_owned(),
        );
        strip_output_env(&mut explicit_env_overrides);
        let exec_server_env_config = ExecServerEnvConfig {
            policy: exec_env_policy_from_shell_policy(shell_environment_policy),
            local_policy_env,
        };
        let shell_snapshot = shell_snapshot_request(prepared, context);
        let mut orchestrator = ToolOrchestrator::new();
        let mut runtime = UnifiedExecRuntime::new(self);
        let exec_approval_requirement = prepared
            .approval_requirement(&context.session, &context.step_context)
            .await;
        let req = UnifiedExecToolRequest {
            prepared,
            process_id: request.process_id,
            env,
            exec_server_env_config: Some(exec_server_env_config),
            shell_snapshot,
            explicit_env_overrides,
            exec_approval_requirement,
        };
        let result = orchestrator.run(&mut runtime, &req, context).await;
        if let Err(ToolError::Rejected(reason)) = &result
            && !runtime.reported_launch_failure
        {
            // Approval can reject the invocation before a process or its exit watcher
            // exists. Publish the same native rejection result as other exec tools.
            let mut event_ctx = ToolEventCtx::new(
                context.session.as_ref(),
                context.step_context.turn.as_ref(),
                &context.call_id,
            );
            let model_context = context.step_context.model_context();
            event_ctx.model_context = Some(&model_context);
            // Match the prompt's trusted roots, never metadata from the reply.
            let plugin_attribution = orchestrator.command_rejection.as_ref().and_then(|_| {
                let cwd = prepared.cwd.to_abs_path().ok()?;
                context
                    .step_context
                    .turn
                    .plugin_attribution_for_command(&prepared.resolved.command, &cwd)
            });
            ToolEmitter::unified_exec(
                &prepared.resolved.command,
                prepared.cwd.clone(),
                ExecCommandSource::UnifiedExecStartup,
                /*process_id*/ None,
                plugin_attribution,
            )
            .emit(
                event_ctx,
                ToolEventStage::Failure(
                    if orchestrator.command_rejection == Some(ExecCommandStatus::Failed) {
                        ToolEventFailure::Message(reason.clone())
                    } else {
                        ToolEventFailure::Rejected(reason.clone())
                    },
                ),
            )
            .await;
        }
        let result = result.map_err(|err| match err {
            ToolError::Codex(err) => match err.details() {
                CodexErrorDetails::Sandbox(SandboxErr::Denied { output, .. }) => {
                    let output = output.as_ref().clone();
                    let message = if output.aggregated_output.text.is_empty() {
                        let exit_code = output.exit_code;
                        format!("Process exited with code {exit_code}")
                    } else {
                        output.aggregated_output.text.clone()
                    };
                    UnifiedExecError::sandbox_denied(message, output)
                }
                _ => UnifiedExecError::create_process(format!("{err:?}")),
            },
            ToolError::Rejected(reason) => UnifiedExecError::Rejected(reason),
        });
        let outcome = match &result {
            Ok(_) => "completed",
            Err(_) if context.cancellation_token.is_cancelled() => "cancelled",
            Err(_) => "failed",
        };
        tracing::Span::current().record("outcome", outcome);
        result
    }

    #[tracing::instrument(
        name = "unified_exec.collect_output",
        level = "info",
        skip_all,
        fields(
            outcome = tracing::field::Empty,
            stop_reason = tracing::field::Empty,
            exit_signaled = tracing::field::Empty,
            output_closed = tracing::field::Empty,
        )
    )]
    pub(super) async fn collect_output_until_deadline<const MAX_BYTES: usize>(
        output: &OutputHandles<MAX_BYTES>,
        mut pause_state: Option<watch::Receiver<bool>>,
        mut deadline: Instant,
    ) -> HeadTailBuffer<MAX_BYTES> {
        const POST_EXIT_CLOSE_WAIT_CAP: Duration = Duration::from_millis(50);

        enum StopReason {
            OutputClosed,
            Deadline,
            PostExitDeadline,
        }

        let OutputHandles {
            output_buffer,
            output_notify,
            output_closed,
            cancellation_token,
            ..
        } = output;
        let mut collected = HeadTailBuffer::default();
        let mut post_exit_deadline: Option<Instant> = None;
        let stop_reason = loop {
            Self::extend_deadlines_while_paused(
                &mut pause_state,
                &mut deadline,
                &mut post_exit_deadline,
            )
            .await;
            // Subscribe before draining. If closure races the drain, wake and
            // drain again so the last chunk cannot land between an empty read and exit.
            let notified = output_notify.notified();
            let closed = output_closed.is_cancelled();
            let drained_output = std::mem::take(&mut output_buffer.lock().await.pending);
            if drained_output.total_bytes() == 0 {
                let exit_signal_received = cancellation_token.is_cancelled();
                if exit_signal_received && closed {
                    break StopReason::OutputClosed;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining == Duration::ZERO {
                    break StopReason::Deadline;
                }

                if exit_signal_received {
                    let now = Instant::now();
                    let close_wait_deadline = *post_exit_deadline
                        .get_or_insert_with(|| now + remaining.min(POST_EXIT_CLOSE_WAIT_CAP));
                    let close_wait_remaining = close_wait_deadline.saturating_duration_since(now);
                    if close_wait_remaining == Duration::ZERO {
                        break StopReason::PostExitDeadline;
                    }
                    tokio::select! {
                        _ = notified => {}
                        _ = output_closed.cancelled() => {}
                        _ = tokio::time::sleep(close_wait_remaining) => break StopReason::PostExitDeadline,
                        _ = Self::wait_for_pause_change(pause_state.as_ref()) => {}
                    }
                    continue;
                }

                tokio::select! {
                    _ = notified => {}
                    _ = cancellation_token.cancelled() => {}
                    _ = tokio::time::sleep(remaining) => break StopReason::Deadline,
                    _ = Self::wait_for_pause_change(pause_state.as_ref()) => {}
                }
                continue;
            }

            collected.push_buffer(drained_output);

            if Instant::now() >= deadline {
                break StopReason::Deadline;
            }
        };

        // Perform one final drain after observing closure/exit or deadline so a
        // chunk arriving between the last empty drain and loop exit is not dropped.
        let final_drained = std::mem::take(&mut output_buffer.lock().await.pending);
        if final_drained.retained_bytes() > 0 || final_drained.omitted_bytes() > 0 {
            collected.push_buffer(final_drained);
        }

        let span = tracing::Span::current();
        span.record(
            "stop_reason",
            match stop_reason {
                StopReason::OutputClosed => "output_closed",
                StopReason::Deadline => "deadline",
                StopReason::PostExitDeadline => "post_exit_deadline",
            },
        );
        span.record("exit_signaled", cancellation_token.is_cancelled());
        span.record("output_closed", output_closed.is_cancelled());
        span.record("outcome", "completed");
        collected
    }

    async fn collect_one_shot_output(
        process: &UnifiedExecProcess,
        elicitations: &crate::elicitation::ElicitationService,
        deadline: Instant,
        completion: &mut Completion<'_>,
    ) -> HeadTailBuffer<{ super::UNIFIED_EXEC_OUTPUT_MAX_BYTES }> {
        // Result delivery can stay blocked after a decision. Keep the same collector
        // and terminal alive, but enforce runtime limits independently of that hold.
        let collect = Self::collect_output_until_deadline(
            process.output_handles(),
            Some(elicitations.subscribe()),
            deadline,
        );
        let runtime_limit = async {
            let mut deadline = deadline;
            let mut pause = Some(elicitations.command_timeouts.subscribe());
            loop {
                Self::extend_deadlines_while_paused(&mut pause, &mut deadline, &mut None).await;
                tokio::select! {
                    biased;
                    _ = Self::wait_for_pause_change(pause.as_ref()) => {}
                    _ = tokio::time::sleep_until(deadline) => break,
                }
            }
        };
        tokio::pin!(collect);
        let output = tokio::select! {
            biased;
            output = &mut collect => Some(output),
            _ = runtime_limit => None,
        };
        // A remote shell may exit before retained output finishes replaying.
        if !process.has_exited() && process.exit_code().is_none() {
            completion.timed_out = true;
            process.mark_timed_out();
            if let Err(err) = process.terminate_confirmed().await {
                process.fail_and_terminate(err.to_string());
            }
        }
        match output {
            Some(output) => output,
            None => collect.await,
        }
    }

    async fn extend_deadlines_while_paused(
        pause_state: &mut Option<watch::Receiver<bool>>,
        deadline: &mut Instant,
        post_exit_deadline: &mut Option<Instant>,
    ) {
        let Some(receiver) = pause_state.as_mut() else {
            return;
        };
        if !*receiver.borrow_and_update() {
            return;
        }

        let paused_at = Instant::now();
        while *receiver.borrow() {
            if receiver.changed().await.is_err() {
                break;
            }
        }

        let paused_for = paused_at.elapsed();
        *deadline += paused_for;
        if let Some(post_exit_deadline) = post_exit_deadline.as_mut() {
            *post_exit_deadline += paused_for;
        }
    }

    async fn wait_for_pause_change(pause_state: Option<&watch::Receiver<bool>>) {
        match pause_state {
            Some(pause_state) => {
                let mut receiver = pause_state.clone();
                let _ = receiver.changed().await;
            }
            None => std::future::pending::<()>().await,
        }
    }

    fn prune_processes_if_needed(store: &mut ProcessStore) -> Option<ProcessEntry> {
        if store.processes.len() < MAX_UNIFIED_EXEC_PROCESSES {
            return None;
        }

        let mut meta: Vec<(i32, Instant, bool)> = store
            .processes
            .iter()
            .map(|(id, entry)| (*id, entry.last_used, entry.process.has_exited()))
            .collect();
        let mut found_locked_exited_process = false;

        while let Some(process_id) = Self::process_id_to_prune_from_meta(&meta) {
            let candidate_process = store
                .processes
                .get(&process_id)
                .map(|entry| Arc::clone(&entry.process));
            let candidate_has_exited = candidate_process
                .as_ref()
                .is_some_and(|process| process.has_exited());
            if found_locked_exited_process && !candidate_has_exited {
                // The store may temporarily exceed its soft cap while an exited
                // process is publishing its terminal event. Do not evict a live
                // process just because that exited process is briefly locked.
                return None;
            }

            // Do not prune processes while write_stdin or terminal event
            // publication holds their interaction lock.
            if let Some(interaction_lock) = candidate_process
                .as_ref()
                .map(|process| process.interaction_lock())
                && let Ok(_interaction_guard) = interaction_lock.try_lock_owned()
            {
                return store.remove(process_id);
            }
            found_locked_exited_process |= candidate_has_exited
                || candidate_process.is_some_and(|process| process.has_exited());
            meta.retain(|(id, _, _)| *id != process_id);
        }

        None
    }

    // Centralized pruning policy so we can easily swap strategies later.
    fn process_id_to_prune_from_meta(meta: &[(i32, Instant, bool)]) -> Option<i32> {
        if meta.is_empty() {
            return None;
        }

        let mut by_recency = meta.to_vec();
        by_recency.sort_by_key(|(_, last_used, _)| Reverse(*last_used));
        let protected: HashSet<i32> = by_recency
            .iter()
            .take(8)
            .map(|(process_id, _, _)| *process_id)
            .collect();

        let mut lru = meta.to_vec();
        lru.sort_by_key(|(_, last_used, _)| *last_used);

        if let Some((process_id, _, _)) = lru
            .iter()
            .find(|(process_id, _, exited)| !protected.contains(process_id) && *exited)
        {
            return Some(*process_id);
        }

        lru.into_iter()
            .find(|(process_id, _, _)| !protected.contains(process_id))
            .map(|(process_id, _, _)| process_id)
    }

    /// Retain exited processes with unread output and in-flight command publications.
    pub(crate) async fn has_processes(&self) -> bool {
        let store = self.process_store.lock().await;
        !store.processes.is_empty()
            || !self.command_writes.is_empty()
            || !self.publications.is_empty()
            || !self.launch_failure_writes.is_empty()
    }

    pub(crate) async fn terminate_all_processes(&self, graceful: bool) {
        let entries: Vec<ProcessEntry> = {
            let mut processes = self.process_store.lock().await;
            let entries: Vec<ProcessEntry> = processes
                .processes
                .drain()
                .map(|(_, entry)| entry)
                .collect();
            processes.reserved_process_ids.clear();
            entries
        };

        // Select under the store lock, then run all grace periods concurrently.
        let mut stops = Vec::new();
        for entry in entries {
            if graceful && entry.process.background.load(Ordering::Acquire) {
                let process = entry.process;
                stops.push(tokio::spawn(
                    async move { process.terminate_gracefully().await },
                ));
            } else {
                entry.process.terminate();
            }
        }
        for stop in stops {
            if let Err(err) = stop.await {
                tracing::warn!(%err, "background terminal cleanup failed");
            }
        }
        self.publications.close();
        self.publications.wait().await;
    }

    /// Snapshot identities before waiting. Completion stays latched for late and
    /// concurrent observers, and dropping an observer never signals the process.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) async fn wait_commands(
        &self,
        ids: &[i32],
        mode: super::WaitMode,
        max_tokens: Option<usize>,
    ) -> Result<Vec<(TerminalSession, ExecCommandToolOutput)>, UnifiedExecError> {
        let selected = {
            let store = self.process_store.lock().await;
            ids.iter()
                .map(|&process_id| {
                    let entry = store
                        .processes
                        .get(&process_id)
                        .filter(|entry| entry.process.background.load(Ordering::Acquire))
                        .ok_or(UnifiedExecError::UnknownProcessId { process_id })?;
                    Ok(TerminalSession::from(entry))
                })
                .collect::<Result<Vec<_>, UnifiedExecError>>()?
        };
        // The receiver lifetime identifies active waits, including cancellation.
        let mut subscriptions = selected
            .iter()
            .map(|terminal| terminal.process.finished.subscribe())
            .collect::<Vec<_>>();
        let waits = subscriptions.iter_mut().map(|rx| {
            Box::pin(async move {
                let _ = rx.wait_for(|done| *done).await;
            })
        });
        match mode {
            super::WaitMode::Any => {
                futures::future::select_all(waits).await;
            }
            super::WaitMode::All => {
                futures::future::join_all(waits).await;
            }
        }
        // Stop accepting signals before choosing results. Later completions
        // must deliver their own output even while we render this batch.
        drop(subscriptions);
        let completed = selected
            .into_iter()
            .filter(|terminal| *terminal.process.finished.borrow())
            .collect::<Vec<_>>();
        let budget = super::resolve_max_tokens(max_tokens) / completed.len();
        let mut results = Vec::with_capacity(completed.len());
        for terminal in completed {
            let result = terminal.completed_result(budget).await;
            results.push((terminal, result));
        }
        Ok(results)
    }

    pub(crate) async fn resolve_terminal(
        &self,
        process_id: i32,
    ) -> Result<TerminalSession, UnifiedExecError> {
        let store = self.process_store.lock().await;
        let entry = store
            .processes
            .get(&process_id)
            .filter(|entry| {
                !entry.process.has_exited()
                    && !entry.initial_exec_command_active.load(Ordering::Acquire)
            })
            .ok_or(UnifiedExecError::UnknownProcessId { process_id })?;
        Ok(TerminalSession::from(entry))
    }

    pub(crate) async fn process_count(&self) -> usize {
        let store = self.process_store.lock().await;
        store
            .processes
            .values()
            .filter(|entry| !entry.process.has_exited())
            .count()
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) async fn command_turn(&self, item_id: &str) -> Option<String> {
        self.process_store
            .lock()
            .await
            .processes
            .values()
            .find(|entry| entry.call_id == item_id)
            .map(|entry| entry.turn_id.clone())
    }

    pub(crate) async fn list_processes(&self) -> Vec<BackgroundTerminalInfo> {
        let store = self.process_store.lock().await;
        let mut entries = store
            .processes
            .values()
            .filter(|entry| !entry.process.has_exited())
            .collect::<Vec<_>>();
        entries.sort_by_key(|entry| entry.process_id);
        entries
            .into_iter()
            .map(|entry| BackgroundTerminalInfo {
                item_id: entry.call_id.clone(),
                process_id: entry.process_id.to_string(),
                turn_id: entry.turn_id.clone(),
                command: entry.hook_command.clone(),
                cwd: entry.cwd.clone(),
            })
            .collect()
    }

    #[tracing::instrument(level = "trace", skip_all, fields(process_id))]
    pub(crate) async fn terminate_process(
        &self,
        process_id: i32,
        expected_invocation: Option<(&str, &str)>,
        on_live_stop: impl AsyncFnOnce(),
    ) -> Result<TerminateProcessOutcome, UnifiedExecError> {
        let process = {
            let store = self.process_store.lock().await;
            let Some(entry) = store.processes.get(&process_id) else {
                return Ok(TerminateProcessOutcome::Stale);
            };
            if expected_invocation.is_some_and(|(turn_id, item_id)| {
                entry.turn_id != turn_id || entry.call_id != item_id
            }) {
                return Ok(TerminateProcessOutcome::Stale);
            }
            Arc::clone(&entry.process)
        };

        let Ok(_terminate_permit) = process.terminate_gate.acquire().await else {
            return Ok(TerminateProcessOutcome::Stale);
        };
        let still_registered = {
            let store = self.process_store.lock().await;
            store
                .processes
                .get(&process_id)
                .is_some_and(|entry| Arc::ptr_eq(&entry.process, &process))
        };
        if !still_registered || process.termination_requested.load(Ordering::Acquire) {
            return Ok(TerminateProcessOutcome::Stale);
        }

        if *process.finished.borrow() {
            return Ok(TerminateProcessOutcome::Stale);
        }
        let outcome = if process.has_exited() {
            // Stop the output producer even when only its inherited pipes remain open.
            process.terminate();
            TerminateProcessOutcome::Exited
        } else {
            // Publish the user's intent before termination can unblock the tool call.
            if !process.terminate_notice_recorded.load(Ordering::Acquire) {
                on_live_stop().await;
                process
                    .terminate_notice_recorded
                    .store(true, Ordering::Release);
            }
            process.terminate_confirmed().await?;
            TerminateProcessOutcome::Terminated
        };
        drop(_terminate_permit);

        let mut store = self.process_store.lock().await;
        if store.processes.get(&process_id).is_some_and(|entry| {
            Arc::ptr_eq(&entry.process, &process)
                && !entry.initial_exec_command_active.load(Ordering::Acquire)
                && !process.background.load(Ordering::Acquire)
        }) {
            store.remove(process_id);
        }
        Ok(outcome)
    }
}

pub(crate) enum TerminateProcessOutcome {
    Stale,
    Exited,
    Terminated,
}

#[derive(PartialEq, Eq)]
enum OutputRetention {
    UntilExit,
    UntilCollected,
}

enum ProcessStatus {
    Alive { call_id: String, process_id: i32 },
    Exited { exit_code: Option<i32> },
    Unknown,
}

#[cfg(test)]
#[path = "process_manager_tests.rs"]
mod tests;

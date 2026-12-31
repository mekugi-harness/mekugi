mod cd_nudge;
mod command_runs;
mod delegate;
mod execute_handler;
pub(crate) mod execute_spec;
mod fs_call;
mod fs_journal;
mod fs_receipt;
mod fs_review;
mod live_preview;
mod output;
mod preview_diff;
mod preview_fs;
mod preview_source;
mod response_adapter;
mod telemetry;
mod tool_definitions;
mod wait_handler;
pub(crate) mod wait_spec;

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;

use codex_code_mode::CellId;
use codex_code_mode::CodeModeNestedToolCall;
use codex_code_mode::CodeModeOutputTruncation;
use codex_code_mode::CodeModeSession;
use codex_code_mode::CodeModeSessionOptions;
use codex_code_mode::CodeModeSessionProvider;
use codex_code_mode::CodeModeToolKind;
use codex_code_mode::CodeModeToolResult;
use codex_code_mode::RuntimeResponse;
use codex_features::Feature;
use codex_protocol::ThreadId;
use codex_protocol::models::FunctionCallOutputContentItem;
use futures::future::join_all;
use serde_json::Value as JsonValue;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

use crate::config::CodeModeConfig;
use crate::function_tool::FunctionCallError;
use crate::original_image_detail::can_request_original_image_detail;
use crate::original_image_detail::sanitize_original_image_detail as sanitize_image_detail_items;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::session::turn_context::TurnContext;
use crate::tools::ExecutedToolCalls;
use crate::tools::call_trace;
use crate::tools::context::FunctionToolOutput;
use crate::tools::context::ToolPayload;
use crate::tools::parallel::ToolCallRuntime;
use crate::tools::router::ToolCall;
use crate::tools::router::ToolCallSource;
use crate::unified_exec::resolve_max_tokens;
use codex_tools::ToolName;
use codex_utils_audio::estimate_tool_audio_tokens_without_cache;
use codex_utils_output_truncation::TextLabels;
use codex_utils_output_truncation::formatted_output_at_token_boundaries_with_spill;
use codex_utils_output_truncation::with_serialization_allowance;
use codex_utils_path_uri::PathUri;

use delegate::CodeModeCellDelegate;
use delegate::CodeModeDispatchBroker;
use delegate::CodeModeDispatchWorker;
pub(crate) use execute_handler::CodeModeExecuteHandler;
pub(crate) use live_preview::LiveFsPreview;
use output::CodeModeToolOutput;
use response_adapter::into_function_call_output_content_items;
pub(crate) use tool_definitions::prepare_code_mode_tool_definitions;
pub(crate) use wait_handler::CodeModeWaitHandler;

pub(crate) const PUBLIC_TOOL_NAME: &str = codex_code_mode::PUBLIC_TOOL_NAME;
pub(crate) const WAIT_TOOL_NAME: &str = codex_code_mode::WAIT_TOOL_NAME;
pub(crate) const DEFAULT_WAIT_YIELD_TIME_MS: u64 = codex_code_mode::DEFAULT_WAIT_YIELD_TIME_MS;
/// Headroom reserved for the code-mode response header, truncation warning header,
/// and truncation marker + 15-byte spill ID suffix (" (id: 00000000)") so
/// history recording does not truncate a spilled code-mode response a second time.
const CODE_MODE_HISTORY_OVERHEAD_TOKENS: usize = 64;
const CODE_MODE_HISTORY_OVERHEAD_WITH_TIMING_TOKENS: usize = 80;

/// Returns true for the code-mode `exec` tool in the default namespace.
pub(crate) fn is_exec_tool_name(tool_name: &ToolName) -> bool {
    tool_name.is_default_namespace() && tool_name.name == PUBLIC_TOOL_NAME
}

#[derive(Clone)]
pub(crate) struct ExecContext {
    pub(super) session: Arc<Session>,
    pub(super) turn: Arc<TurnContext>,
}

// Gemini's gateway deadline includes nested tools and approvals. Yield
// running work and deliver completed observations without waiting for
// unrelated cells. The operation requesting approval still waits for it.
fn allows_cell_deadline_pause(model_provider_id: &str) -> bool {
    model_provider_id != codex_model_provider_info::GEMINI_WEB_PROVIDER_ID
}

impl ExecContext {
    async fn wait_for_elicitations(&self) {
        if allows_cell_deadline_pause(&self.turn.config.model_provider_id) {
            self.session.services.elicitations.wait_until_clear().await;
        }
    }
}

// Ready workspaces in dispatch order, keyed like TurnEnvironmentSelection::has_same_workspace.
// Don't retain executor handles or permission settings between steps.
type RecoveryWorkspace = Vec<(String, PathUri, Vec<PathUri>)>;

async fn is_readable_directory(
    step: &StepContext,
    env: &crate::session::turn_context::TurnEnvironment,
    dir: &Path,
) -> bool {
    let Ok(abs) = codex_utils_absolute_path::AbsolutePathBuf::from_absolute_path(dir) else {
        return false;
    };
    let path_uri = PathUri::from_abs_path(&abs);
    let additional_permissions = step.turn.granted_permissions(&env.selection.environment_id);
    let policy = crate::tools::policy_transforms::effective_file_system_sandbox_policy(
        &env.permission_profile().file_system_sandbox_policy(),
        additional_permissions.as_ref(),
    );
    let requires_sandbox = !policy.has_full_disk_read_access()
        || policy
            .entries
            .iter()
            .any(|entry| entry.access == codex_protocol::permissions::FileSystemAccessMode::Deny);
    let sandbox = requires_sandbox.then(|| env.sandbox_context(additional_permissions));
    let fs = env.environment().get_filesystem();
    fs.get_metadata(
        &path_uri,
        codex_exec_server::GetMetadataOptions::default(),
        sandbox.as_ref(),
    )
    .await
    .is_ok_and(|meta| meta.is_directory)
}

fn recovery_workspace(step: &StepContext) -> RecoveryWorkspace {
    step.environments
        .turn_environments()
        .map(|env| {
            let selection = &env.selection;
            (
                selection.environment_id.clone(),
                selection.cwd.clone(),
                selection.workspace_roots.clone(),
            )
        })
        .collect()
}

#[derive(Default)]
struct CellReceipts {
    fs: fs_receipt::CellFsReceipts,
    runs: command_runs::Receipts,
}

pub(crate) struct CodeModeService {
    runs: Mutex<command_runs::RunIndex>,
    cd_nudge: Mutex<cd_nudge::CdNudgeTracker>,
    session: OnceCell<Arc<dyn CodeModeSession>>,
    session_provider: Arc<dyn CodeModeSessionProvider>,
    availability: Result<(), String>,
    dispatch_broker: Arc<CodeModeDispatchBroker>,
    shell_changes: Mutex<fs_receipt::ShellChangeTracker>,
    recovery: codex_code_mode::ExecRecovery<RecoveryWorkspace>,
    default_exec_yield_time_ms: u64,
    heartbeat_interval_s: u32,
    truncated_output_dir: Option<PathBuf>,
    shutdown_token: CancellationToken,
    unavailable_warning_emitted: AtomicBool,
    executed: AtomicBool,
}

impl CodeModeService {
    pub(crate) fn new(
        thread_id: ThreadId,
        session_provider: Arc<dyn CodeModeSessionProvider>,
        config: &CodeModeConfig,
        executed_tool_calls: ExecutedToolCalls,
    ) -> Self {
        let dispatch_broker = Arc::new(CodeModeDispatchBroker::new(thread_id, executed_tool_calls));
        let availability = session_provider.availability();
        Self {
            session: OnceCell::new(),
            session_provider,
            availability,
            dispatch_broker,
            runs: Mutex::default(),
            cd_nudge: Mutex::default(),
            shell_changes: Mutex::new(fs_receipt::ShellChangeTracker::default()),
            recovery: Default::default(),
            default_exec_yield_time_ms: config.default_exec_yield_time_ms,
            heartbeat_interval_s: config.heartbeat_interval_s,
            truncated_output_dir: None,
            shutdown_token: CancellationToken::new(),
            unavailable_warning_emitted: AtomicBool::new(false),
            executed: AtomicBool::new(false),
        }
    }

    pub(crate) fn with_truncated_output_dir(mut self, dir: PathBuf) -> Self {
        self.truncated_output_dir = Some(dir);
        self
    }

    pub(crate) fn record_exec_command_cwd(
        &self,
        cell_id: &str,
        explicit_workdir: Option<PathBuf>,
        cmd: &str,
        cmd_cwd: &Path,
        succeeded: bool,
    ) {
        let added_worktree = succeeded
            .then(|| cd_nudge::parse_git_worktree_add_target(cmd, cmd_cwd))
            .flatten();
        if let Ok(mut tracker) = self.cd_nudge.lock() {
            tracker.record_exec_command(cell_id, explicit_workdir, added_worktree);
        }
    }

    pub(crate) fn reset_cd_nudge_streak(&self) {
        if let Ok(mut tracker) = self.cd_nudge.lock() {
            tracker.reset_streak();
        }
    }

    pub(super) async fn finish_cell_cd_nudge(
        &self,
        cell_id: &CellId,
        response: &RuntimeResponse,
        step: &StepContext,
        context_window_id: &str,
    ) -> Option<String> {
        let (candidate, env) = {
            let mut tracker = self.cd_nudge.lock().ok()?;
            match response {
                RuntimeResponse::Yielded { .. } => return None,
                RuntimeResponse::Terminated { .. } => {
                    tracker.discard_cell(cell_id.as_str());
                    return None;
                }
                RuntimeResponse::Result {
                    requested_cwd,
                    error_text,
                    ..
                } => {
                    let requested_cd = requested_cwd.is_some() && error_text.is_none();
                    let env = step.environments.single_local_environment();
                    let current_cwd = env.and_then(|env| env.cwd().to_abs_path().ok());
                    let candidate = tracker.take_candidate(
                        cell_id.as_str(),
                        requested_cd,
                        current_cwd.as_deref(),
                        context_window_id,
                    )?;
                    (candidate, env?.clone())
                }
            }
        };
        let is_readable_dir = is_readable_directory(step, &env, &candidate.dir).await;
        let mut tracker = self.cd_nudge.lock().ok()?;
        tracker.commit_candidate(candidate, is_readable_dir, context_window_id)
    }

    /// Prewarming alone creates no state. An executed cell can leave store() values behind.
    pub(crate) fn has_executed(&self) -> bool {
        self.executed.load(Ordering::Relaxed)
    }

    pub(crate) fn is_available(&self) -> bool {
        self.availability.is_ok()
    }

    pub(crate) fn take_unavailable_warning(&self) -> Option<String> {
        let error = self.availability.as_ref().err()?;
        (!self
            .unavailable_warning_emitted
            .swap(true, Ordering::Relaxed))
        .then(|| {
            format!(
                "Code Mode is unavailable because {error}. Code mode will fail closed; enable `features.code_mode_host` and install `codex-code-mode-host`."
            )
        })
    }

    fn preview_snapshot(
        &self,
    ) -> futures::future::BoxFuture<'static, Option<codex_code_mode::grpc::StoredValuesSnapshot>>
    {
        let session = self.session.get().cloned();
        Box::pin(async move {
            match session {
                Some(session) => session.stored_values_snapshot().await.ok(),
                None => Some(codex_code_mode::grpc::StoredValuesSnapshot {
                    revision: 0,
                    values_json: "{}".into(),
                }),
            }
        })
    }

    pub(crate) fn session_provider(&self) -> Arc<dyn CodeModeSessionProvider> {
        Arc::clone(&self.session_provider)
    }

    fn output_truncation(&self) -> CodeModeOutputTruncation {
        self.session
            .get()
            .map(|session| session.output_truncation())
            .unwrap_or_default()
    }

    pub(crate) async fn execute(
        &self,
        attempt: &mut codex_code_mode::ExecAttempt,
        enabled_tools: Vec<codex_code_mode::ToolDefinition>,
        fs_pauses_cell_deadline: bool,
        step_context: Arc<StepContext>,
    ) -> Result<codex_code_mode::StartedCell, String> {
        attempt
            .args
            .yield_time_ms
            .get_or_insert(self.default_exec_yield_time_ms);
        let preempt = step_context.preempt.clone();
        let delegate = Arc::new(CodeModeCellDelegate {
            broker: Arc::clone(&self.dispatch_broker),
            step_context,
        });
        let session = self.session().await?;
        self.executed.store(true, Ordering::Relaxed);
        self.recovery
            .start(
                session.as_ref(),
                attempt,
                /*trace_source*/ true,
                enabled_tools,
                fs_pauses_cell_deadline,
                delegate,
                preempt,
            )
            .await
    }

    pub(crate) fn clear_recoveries(&self) {
        self.recovery.clear();
    }

    pub(crate) async fn wait(
        &self,
        request: codex_code_mode::WaitRequest,
        preempt: Option<CancellationToken>,
    ) -> Result<codex_code_mode::WaitOutcome, String> {
        self.session().await?.wait(request, preempt).await
    }

    pub(crate) async fn terminate(
        &self,
        request: codex_code_mode::TerminateRequest,
    ) -> Result<codex_code_mode::WaitOutcome, String> {
        self.session().await?.terminate(request).await
    }

    pub(crate) async fn interrupt_active_cells(&self) {
        let Some(session) = self.session.get() else {
            return;
        };
        let mut active_cells = self.dispatch_broker.active_cell_ids();
        let pending: Vec<_> = self.lock_cell_receipts().keys().cloned().collect();
        join_all(active_cells.iter().cloned().map(|cell_id| async move {
            if let Err(error) = session.terminate(cell_id.clone().into()).await {
                tracing::warn!(%cell_id, %error, "failed to terminate interrupted code-mode cell");
            }
        }))
        .await;
        for id in pending {
            if !active_cells.contains(&id) {
                active_cells.push(id);
            }
        }
        join_all(active_cells.iter().map(|id| async move {
            let journal = self.cell_journal(id);
            if let Some(status) = self.clear_cell_fs(id).await
                && let Some(journal) = journal
            {
                journal.report_interruption(status).await;
            }
        }))
        .await;
    }

    fn lock_cell_receipts(&self) -> std::sync::MutexGuard<'_, HashMap<CellId, CellReceipts>> {
        self.dispatch_broker
            .cell_receipts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_shell_changes(&self) -> std::sync::MutexGuard<'_, fs_receipt::ShellChangeTracker> {
        self.shell_changes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn record_shell_record(&self, record: &codex_change_history::ChangeRecord) {
        self.lock_shell_changes().record_shell_record(record);
    }

    fn record_fs_read(&self, cell_id: &CellId, read: fs_receipt::PreparedFsRead) {
        let seq = {
            let mut tracker = self.lock_shell_changes();
            tracker.record_observed_keys(&read.keys);
            tracker.current_seq()
        };
        self.lock_cell_receipts()
            .entry(cell_id.clone())
            .or_default()
            .fs
            .record_read_with_seq(read, seq);
    }

    fn record_fs_mutated_paths(&self, cell_id: &CellId, keys: Vec<PathBuf>) {
        self.lock_shell_changes().record_observed_keys(&keys);
        self.lock_cell_receipts()
            .entry(cell_id.clone())
            .or_default()
            .fs
            .record_mutated_keys(keys);
    }
    fn record_fs_record(
        &self,
        cell_id: &CellId,
        is_rename: bool,
        record: &codex_change_history::ChangeRecord,
        mutated_keys: Vec<PathBuf>,
    ) {
        let (pre_write_stale, pre_write_pending) = {
            let mut tracker = self.lock_shell_changes();
            let stale = tracker.stale_hints_for_keys(&mutated_keys);
            let pending = tracker.take_pending_for_keys(&mutated_keys);
            tracker.mark_fresh(&mutated_keys);
            (stale, pending)
        };
        let mut guard = self.lock_cell_receipts();
        let entry = &mut guard.entry(cell_id.clone()).or_default().fs;
        entry.record_pre_write_stale(pre_write_stale);
        entry.record_pre_write_pending(pre_write_pending);
        entry.record_mutated_keys(mutated_keys);
        entry.record_record(is_rename, record);
    }

    fn record_fs_unchanged(
        &self,
        cell_id: &CellId,
        paths: &[String],
        workspace_root: Option<&Path>,
        mutated_keys: Vec<PathBuf>,
    ) {
        self.lock_shell_changes()
            .record_observed_keys(&mutated_keys);
        let mut guard = self.lock_cell_receipts();
        let entry = &mut guard.entry(cell_id.clone()).or_default().fs;
        entry.record_unchanged_keys(&mutated_keys);
        entry.record_mutated_keys(mutated_keys);
        entry.record_unchanged(paths, workspace_root);
    }

    fn fs_journal(
        &self,
        cell_id: &CellId,
        session: &Arc<Session>,
        turn: &Arc<TurnContext>,
    ) -> Arc<fs_journal::Journal> {
        let mut receipts = self.lock_cell_receipts();
        let cell = receipts.entry(cell_id.clone()).or_default();
        Arc::clone(
            cell.fs
                .journal
                .get_or_insert_with(|| Arc::new(fs_journal::Journal::new(cell_id, session, turn))),
        )
    }

    fn cell_journal(&self, cell_id: &CellId) -> Option<Arc<fs_journal::Journal>> {
        self.lock_cell_receipts()
            .get(cell_id)
            .and_then(|r| r.fs.journal.clone())
    }

    #[tracing::instrument(skip_all)]
    async fn clear_cell_fs(&self, cell_id: &CellId) -> Option<String> {
        let journal = self.cell_journal(cell_id);
        let status = match journal {
            Some(journal) => {
                journal
                    .finish(codex_code_mode::FsDisposition::Rollback)
                    .await
            }
            None => None,
        };
        self.lock_cell_receipts().remove(cell_id);
        status
    }

    async fn finish_cell_fs(
        &self,
        exec: &ExecContext,
        response: &RuntimeResponse,
    ) -> Option<String> {
        let mut rollback_status = None;
        let mut read_keys = Vec::new();
        let mut read_keys_with_seq = Vec::new();
        let mut unchanged_keys = Vec::new();
        let mut mutated_keys = Vec::new();
        let mut pre_write_stale = Vec::new();
        let mut pre_write_pending = Vec::new();
        let mut receipts = match response {
            RuntimeResponse::Result { cell_id, .. }
            | RuntimeResponse::Terminated { cell_id, .. } => {
                let journal = self.cell_journal(cell_id);
                if let Some(journal) = journal {
                    // Normal completion arrived before closure on the session
                    // stream. Termination can reach this observer first.
                    rollback_status = journal
                        .finish(codex_code_mode::FsDisposition::Rollback)
                        .await;
                }
                let mut cell_receipts = self
                    .lock_cell_receipts()
                    .remove(cell_id)
                    .map(|cell| cell.fs);
                if let Some(cell_receipts) = cell_receipts.as_mut() {
                    read_keys = cell_receipts.read_keys();
                    read_keys_with_seq = cell_receipts.read_keys_with_seq();
                    unchanged_keys = cell_receipts.unchanged_keys().to_vec();
                    mutated_keys = cell_receipts.mutated_keys();
                    pre_write_stale = cell_receipts.take_pre_write_stale();
                    pre_write_pending = cell_receipts.take_pre_write_pending();
                    if let Some((item, started_at_ms)) =
                        cell_receipts.take_standalone_read_item(cell_id)
                    {
                        exec.session
                            .send_event(
                                &exec.turn,
                                codex_protocol::protocol::EventMsg::ItemCompleted(
                                    codex_protocol::protocol::ItemCompletedEvent {
                                        thread_id: exec.session.thread_id,
                                        turn_id: exec.turn.sub_id.clone(),
                                        item: codex_protocol::items::TurnItem::CommandExecution(
                                            item,
                                        ),
                                        content_token_count: None,
                                        started_at_ms,
                                        completed_at_ms: crate::turn_timing::now_unix_timestamp_ms(
                                        ),
                                    },
                                ),
                            )
                            .await;
                    }
                }
                cell_receipts
            }
            RuntimeResponse::Yielded { .. } => None,
        };
        let is_replace_text_error = matches!(
            response,
            RuntimeResponse::Result {
                error_text: Some(err),
                ..
            } if err.contains("replaceText:")
        );
        let (pending_shell, stale_hints) = {
            let mut tracker = self.lock_shell_changes();
            let hints = if is_replace_text_error {
                let unchanged_hints = tracker.stale_hints_for_keys(&unchanged_keys);
                let live_mutated_hints = tracker.stale_hints_for_keys(&mutated_keys);
                let read_hints = tracker.stale_hints_for_keys(&read_keys);
                fs_receipt::merge_stale_hints(
                    unchanged_hints,
                    live_mutated_hints,
                    pre_write_stale,
                    read_hints,
                )
            } else {
                if !read_keys_with_seq.is_empty() {
                    tracker.mark_fresh_up_to(&read_keys_with_seq);
                }
                Vec::new()
            };
            let mut pending = pre_write_pending;
            pending.extend(tracker.take_pending());
            (pending, hints)
        };
        if receipts.is_none() && pending_shell.is_empty() && stale_hints.is_empty() {
            return None;
        }
        let needs_store = receipts
            .as_ref()
            .is_some_and(fs_receipt::CellFsReceipts::needs_store_reads)
            || fs_receipt::shell_changes_need_store_reads(&pending_shell)
            || fs_receipt::shell_changes_need_store_reads(&stale_hints);
        let render_all = move |store_dir: Option<&Path>| -> Option<String> {
            let store = store_dir
                .filter(|_| needs_store)
                .and_then(|dir| codex_change_history::ChangeHistoryStore::open_existing(dir).ok());
            let mut sections: Vec<_> = rollback_status.into_iter().collect();
            if let Some(cell_receipts) = receipts.take()
                && let Some(text) = cell_receipts.render(store_dir)
            {
                sections.push(text);
            }
            if let Some(text) = fs_receipt::render_shell_changes(&pending_shell, store.as_ref()) {
                sections.push(text);
            }
            if let Some(text) = fs_receipt::render_stale_replace_hints(&stale_hints, store.as_ref())
            {
                sections.push(text);
            }
            (!sections.is_empty()).then(|| sections.join("\n"))
        };
        if !needs_store {
            return render_all(/*store_dir*/ None);
        }
        let change_history_dir = exec.session.change_history_dir().to_path_buf();
        tokio::task::spawn_blocking(move || render_all(Some(&change_history_dir)))
            .await
            .ok()
            .flatten()
    }

    pub(crate) async fn shutdown(&self) -> Result<(), String> {
        self.shutdown_token.cancel();
        self.clear_recoveries();
        self.interrupt_active_cells().await;
        self.lock_shell_changes().clear();
        // Join any initialization already in progress without initializing an unused service.
        match self
            .session
            .get_or_try_init(|| async {
                Err::<Arc<dyn CodeModeSession>, String>(
                    "code mode session is shutting down".to_string(),
                )
            })
            .await
        {
            Ok(session) => session.shutdown().await,
            Err(_) => Ok(()),
        }
    }

    pub(crate) fn mark_cell_ready_for_dispatch(
        &self,
        cell_id: &codex_code_mode::CellId,
        originating_call: Option<crate::tools::context::ToolCallOrigin>,
    ) {
        self.dispatch_broker
            .mark_cell_ready_for_dispatch(cell_id, originating_call);
    }

    pub(crate) fn cell_originating_call(
        &self,
        cell_id: &codex_code_mode::CellId,
    ) -> Option<crate::tools::context::ToolCallOrigin> {
        self.dispatch_broker.cell_originating_call(cell_id)
    }

    pub(crate) fn finish_cell_dispatch(&self, cell_id: &CellId) {
        self.dispatch_broker.close_cell(cell_id);
    }

    pub(crate) fn active_cell_ids(&self) -> Vec<CellId> {
        self.dispatch_broker.active_cell_ids()
    }

    pub(crate) fn has_active_cells(&self) -> bool {
        !self.dispatch_broker.active_cell_ids().is_empty()
    }

    pub(crate) fn start_turn_worker(
        &self,
        session: &Arc<Session>,
        step_context: Arc<StepContext>,
    ) -> CodeModeDispatchWorker {
        self.dispatch_broker
            .start_turn_worker(Arc::clone(session), step_context)
    }

    pub(crate) async fn session(&self) -> Result<Arc<dyn CodeModeSession>, String> {
        if self.shutdown_token.is_cancelled() {
            return Err("code mode session is shutting down".to_string());
        }
        self.session
            .get_or_try_init(|| async {
                if self.shutdown_token.is_cancelled() {
                    return Err("code mode session is shutting down".to_string());
                }
                let session = tokio::select! {
                    biased;
                    _ = self.shutdown_token.cancelled() => {
                        return Err("code mode session is shutting down".to_string());
                    }
                    session = async {
                        if self.heartbeat_interval_s == 0 && self.truncated_output_dir.is_none() {
                            self.session_provider.create_session().await
                        } else {
                            self.session_provider.create_session_with_options(CodeModeSessionOptions {
                                heartbeat_interval_s: self.heartbeat_interval_s,
                                truncated_output_dir: self.truncated_output_dir.clone(),
                                ..self.session_provider.default_session_options()
                            }).await
                        }
                    } => session?,
                };
                if self.shutdown_token.is_cancelled() {
                    let _ = session.shutdown().await;
                    return Err("code mode session is shutting down".to_string());
                }
                Ok(session)
            })
            .await
            .map(Arc::clone)
    }
}

pub(super) fn clamp_code_mode_max_output_tokens(
    model_info: &codex_protocol::openai_models::ModelInfo,
    requested_max_output_tokens: Option<usize>,
    experimental_show_cell_overhead: bool,
) -> Option<usize> {
    let history_token_budget =
        with_serialization_allowance(model_info.truncation_policy.into()).token_budget();
    let overhead_tokens = if experimental_show_cell_overhead {
        CODE_MODE_HISTORY_OVERHEAD_WITH_TIMING_TOKENS
    } else {
        CODE_MODE_HISTORY_OVERHEAD_TOKENS
    };
    let max_body_tokens = history_token_budget.saturating_sub(overhead_tokens);
    if resolve_max_tokens(requested_max_output_tokens) > max_body_tokens {
        Some(max_body_tokens)
    } else {
        requested_max_output_tokens
    }
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn handle_runtime_response(
    model_info: &codex_protocol::openai_models::ModelInfo,
    response: RuntimeResponse,
    max_output_tokens: Option<usize>,
    output_truncation: CodeModeOutputTruncation,
    wall_time: Duration,
    experimental_show_cell_overhead: bool,
    truncated_output_dir: Option<&Path>,
    fs_receipt: Option<String>,
) -> CodeModeToolOutput {
    handle_runtime_response_with_usage(
        model_info,
        response,
        max_output_tokens,
        output_truncation,
        wall_time,
        experimental_show_cell_overhead,
        truncated_output_dir,
        fs_receipt,
        Default::default(),
        None,
        None,
    )
    .0
}

#[allow(clippy::too_many_arguments)]
fn handle_runtime_response_with_usage(
    model_info: &codex_protocol::openai_models::ModelInfo,
    response: RuntimeResponse,
    max_output_tokens: Option<usize>,
    output_truncation: CodeModeOutputTruncation,
    wall_time: Duration,
    experimental_show_cell_overhead: bool,
    truncated_output_dir: Option<&Path>,
    fs_receipt: Option<String>,
    runs: command_runs::Receipts,
    recovery_hint: Option<String>,
    cd_nudge_hint: Option<String>,
) -> (CodeModeToolOutput, codex_code_mode::CodeModeFigureUsage) {
    let script_status = format_script_status(&response);
    let supports_original = can_request_original_image_detail(model_info);
    let host_duration = response
        .code_mode_host_duration()
        .filter(|_| experimental_show_cell_overhead);

    let (content_items, error_text, mut figure_usage) = match response {
        RuntimeResponse::Yielded {
            content_items,
            figure_usage,
            ..
        }
        | RuntimeResponse::Terminated {
            content_items,
            figure_usage,
            ..
        } => (content_items, None, figure_usage),
        RuntimeResponse::Result {
            content_items,
            error_text,
            figure_usage,
            ..
        } => (content_items, error_text, figure_usage),
    };
    let mut receipts = codex_utils_output_truncation::FigureReceipts::default();
    let mut labels = TextLabels::default();
    let mut content_items = into_function_call_output_content_items(
        content_items,
        (output_truncation == CodeModeOutputTruncation::Client).then_some(&mut receipts),
        &mut labels,
    );
    sanitize_image_detail_items(supports_original, &mut content_items);
    let success = error_text.is_none();
    if output_truncation == CodeModeOutputTruncation::Client {
        if let Some(text) = fs_receipt {
            content_items.push(FunctionCallOutputContentItem::InputText { text });
        }
        if let Some(error_text) = error_text {
            content_items.push(FunctionCallOutputContentItem::InputText {
                text: format!("Script error:\n{error_text}"),
            });
        }
        let (truncated, stats) = truncate_code_mode_result(
            content_items,
            receipts,
            &mut labels,
            max_output_tokens,
            truncated_output_dir,
        );
        content_items = truncated;
        figure_usage.retained = figure_usage.retained.saturating_add(stats.retained);
        figure_usage.omitted = figure_usage.omitted.saturating_add(stats.omitted);
        figure_usage.receipts_omitted = figure_usage
            .receipts_omitted
            .saturating_add(stats.receipts_omitted);
    } else if let Some(text) = fs_receipt {
        let item = FunctionCallOutputContentItem::InputText { text };
        let pos = error_text.is_some().then(|| {
            content_items.iter().enumerate().rposition(|(i, existing)| {
                !labels.has_label(i)
                    && matches!(
                        existing,
                        FunctionCallOutputContentItem::InputText { text }
                            if text.starts_with("Script error:\n")
                    )
            })
        });
        match pos.flatten() {
            Some(pos) => {
                content_items.insert(pos, item);
                labels.shift_from(pos);
            }
            None => content_items.push(item),
        }
    }
    // The target is control information, not script output. A tiny client
    // or host budget must not truncate the only copy of the recovery ID.
    if let Some(text) = recovery_hint {
        content_items.push(FunctionCallOutputContentItem::InputText { text });
    }
    if let Some(text) = cd_nudge_hint {
        content_items.push(FunctionCallOutputContentItem::InputText { text });
    }
    (
        CodeModeToolOutput::new(
            FunctionToolOutput::from_content(content_items, Some(success)),
            script_status,
            wall_time,
            host_duration,
        )
        .with_runs(
            runs,
            labels,
            model_info,
            resolve_max_tokens(max_output_tokens),
        ),
        figure_usage,
    )
}

pub(super) fn record_code_mode_figure_use(
    exec: &ExecContext,
    call_id: &str,
    usage: codex_code_mode::CodeModeFigureUsage,
) {
    if usage.has_help() {
        exec.session
            .services
            .local_agent_runtime
            .record_feature_use(
                exec.session.thread_id,
                call_id.to_string(),
                codex_protocol::feature_use::FeatureUseEvent::FigureHelpUsed {
                    index: usage.help_index,
                    by_type: usage.help_by_type,
                    unknown: usage.help_unknown,
                },
            );
    }
    if usage.has_figures() {
        exec.session
            .services
            .local_agent_runtime
            .record_feature_use(
                exec.session.thread_id,
                call_id.to_string(),
                codex_protocol::feature_use::FeatureUseEvent::FigureObserved {
                    valid: usage.valid,
                    rejected: usage.rejected,
                    retained: usage.retained,
                    omitted: usage.omitted,
                    receipts_omitted: usage.receipts_omitted,
                    reports: usage.reports,
                },
            );
    }
    exec.session
        .record_invocations("cell", call_id, usage.invocations);
}

/// Publish transcript media without copying image payloads into notifications.
#[tracing::instrument(skip_all)]
async fn emit_media_items(exec: &ExecContext, call_id: &str, response: &RuntimeResponse) {
    // The out-of-band wait route needs the typed cell ID, never parsed stdout.
    if let RuntimeResponse::Yielded { cell_id, .. } = response
        && exec.turn.config.model_provider_id == codex_model_provider_info::GEMINI_WEB_PROVIDER_ID
    {
        exec.turn.extension_data.insert(crate::gemini::Yielded(
            call_id.to_owned(),
            cell_id.to_string(),
        ));
    }
    exec.session
        .feature_history
        .script(&exec.turn.sub_id, response);
    let (content_items, figure_usage) = match response {
        RuntimeResponse::Yielded {
            content_items,
            figure_usage,
            ..
        }
        | RuntimeResponse::Terminated {
            content_items,
            figure_usage,
            ..
        }
        | RuntimeResponse::Result {
            content_items,
            figure_usage,
            ..
        } => (content_items, figure_usage),
    };
    if figure_usage.has_help() {
        exec.session
            .send_event(
                &exec.turn,
                codex_protocol::protocol::EventMsg::ItemCompleted(
                    codex_protocol::protocol::ItemCompletedEvent {
                        thread_id: exec.session.thread_id,
                        turn_id: exec.turn.sub_id.clone(),
                        item: codex_protocol::items::TurnItem::FunctionCallOutput(
                            codex_protocol::items::FunctionCallOutputItem::code_mode_figure_help(
                                call_id,
                            ),
                        ),
                        content_token_count: None,
                        started_at_ms: None,
                        completed_at_ms: crate::turn_timing::now_unix_timestamp_ms(),
                    },
                ),
            )
            .await;
    }
    let mut admission = codex_code_mode::host::FigureAdmission::default();
    let mut index = 0;
    for (position, item) in content_items.iter().enumerate() {
        use codex_code_mode::FunctionCallOutputContentItem as Output;
        use codex_protocol::items::FunctionCallOutputItem;
        let receipt = match item {
            Output::InputFigure { json } if admission.admit(json) => {
                let figure = FunctionCallOutputItem::code_mode_figure(call_id, index, json.clone());
                index += 1;
                figure
            }
            Output::InputImage { image_url, .. } => {
                let store = if exec.turn.config.ephemeral {
                    exec.session
                        .services
                        .thread_extension_data
                        .get_or_init(codex_utils_image::RetainedImages::ephemeral)
                } else {
                    Arc::new(codex_utils_image::RetainedImages::new(
                        exec.turn.config.codex_home.as_path(),
                        exec.session.thread_id,
                    ))
                };
                let Some(digest) = store.save_data_url(image_url).await else {
                    continue;
                };
                FunctionCallOutputItem {
                    id: format!("code-mode-image:{call_id}:{position}"),
                    name: "image".into(),
                    namespace: Some("functions".into()),
                    output: codex_protocol::models::FunctionCallOutputBody::Text(digest),
                }
            }
            _ => continue,
        };
        exec.session
            .send_event(
                &exec.turn,
                codex_protocol::protocol::EventMsg::ItemCompleted(
                    codex_protocol::protocol::ItemCompletedEvent {
                        thread_id: exec.session.thread_id,
                        turn_id: exec.turn.sub_id.clone(),
                        item: codex_protocol::items::TurnItem::FunctionCallOutput(receipt),
                        content_token_count: None,
                        started_at_ms: None,
                        completed_at_ms: crate::turn_timing::now_unix_timestamp_ms(),
                    },
                ),
            )
            .await;
    }
}

fn format_script_status(response: &RuntimeResponse) -> String {
    match response {
        RuntimeResponse::Yielded { cell_id, .. } => {
            format!("Script running with cell ID {cell_id}")
        }
        RuntimeResponse::Terminated { .. } => "Script terminated".to_string(),
        RuntimeResponse::Result { error_text, .. } => {
            if error_text.is_none() {
                "Script completed".to_string()
            } else {
                "Script failed".to_string()
            }
        }
    }
}

fn truncate_code_mode_result(
    items: Vec<FunctionCallOutputContentItem>,
    receipts: codex_utils_output_truncation::FigureReceipts,
    labels: &mut TextLabels,
    max_output_tokens: Option<usize>,
    truncated_output_dir: Option<&Path>,
) -> (
    Vec<FunctionCallOutputContentItem>,
    codex_utils_output_truncation::FigureReceiptStats,
) {
    let max_output_tokens = resolve_max_tokens(max_output_tokens);
    labels.truncate(max_output_tokens, &mut [], |boundaries| {
        if !receipts.is_empty() {
            return receipts.render_with_stats(
                items,
                max_output_tokens,
                estimate_tool_audio_tokens_without_cache,
                boundaries,
                truncated_output_dir,
            );
        }
        (
            formatted_output_at_token_boundaries_with_spill(
                items,
                max_output_tokens,
                estimate_tool_audio_tokens_without_cache,
                boundaries,
                truncated_output_dir,
            ),
            codex_utils_output_truncation::FigureReceiptStats::default(),
        )
    })
}

// Submit synchronously so the recorder sees the call before the cell's dispatch gate closes.
fn submit_nested_tool(
    session: Arc<Session>,
    step_context: Arc<StepContext>,
    tool_runtime: ToolCallRuntime,
    invocation: CodeModeNestedToolCall,
    call_id: String,
    cancellation_token: CancellationToken,
) -> Result<
    impl std::future::Future<Output = Result<CodeModeToolResult, FunctionCallError>> + Send + 'static,
    FunctionCallError,
> {
    let dispatch_started = std::time::Instant::now();
    let command_slot = invocation.command_slot();
    let CodeModeNestedToolCall {
        cell_id,
        runtime_tool_call_id,
        tool_name,
        tool_kind,
        input,
    } = invocation;
    let thread_id = session.thread_id;
    let turn_id = step_context.turn.sub_id.clone();
    let tool_name = tool_name.with_default_namespace();
    // A cell can outlive a turn; the broker records arrival before a dispatching turn is known.
    tracing::event!(
        name: "codex.code_mode.nested_tool_dispatched",
        target: "codex_otel.trace_safe",
        tracing::Level::INFO,
        event.name = "codex.code_mode.nested_tool_dispatched",
        tool_name = tool_name.name.as_str(),
        tool_namespace = call_trace::namespace(&tool_name),
        tool_source = "code_mode",
        conversation.id = %thread_id,
        turn_id = turn_id.as_str(),
        cell.id = telemetry::trace_id(cell_id.as_str()),
        runtime_tool_call_id = telemetry::trace_id(&runtime_tool_call_id),
        call_id = call_id.as_str(),
    );
    let payload = if is_exec_tool_name(&tool_name) {
        Err(format!("{PUBLIC_TOOL_NAME} cannot invoke itself"))
    } else {
        build_nested_tool_payload(tool_kind, &tool_name, input)
    };
    let payload = match payload {
        Ok(payload) => payload,
        Err(error) => {
            call_trace::result_ready(
                thread_id,
                &turn_id,
                &tool_name,
                &call_id,
                call_trace::Source::CodeMode,
                dispatch_started.elapsed(),
            );
            return Err(FunctionCallError::RespondToModel(error));
        }
    };

    let shell_call =
        session
            .services
            .code_mode_service
            .shell_call(&cell_id, &tool_name, &call_id, command_slot);
    let call = ToolCall {
        tool_name,
        call_id,
        payload,
        encrypted_function_args: None,
        native_call: None,
    };
    let dedup_mcp_result = step_context
        .turn
        .config
        .features
        .enabled(Feature::CodeModeMcpResultDedup);
    let result = tool_runtime.handle_tool_call_with_source(
        step_context,
        call,
        ToolCallSource::CodeMode {
            cell_id: cell_id.to_string(),
            runtime_tool_call_id,
        },
        cancellation_token,
        Arc::default(),
    );
    Ok(async move {
        let mut output = result
            .await
            .map(super::registry::AnyToolResult::code_mode_result);
        if let Some(call) = shell_call {
            session
                .services
                .code_mode_service
                .observe_shell(&cell_id, call, output.as_mut().ok());
        }
        Ok(match output? {
            CodeModeToolResult::McpCallToolResult(value) if !dedup_mcp_result => {
                CodeModeToolResult::Json(value)
            }
            result => result,
        })
    })
}

fn build_nested_tool_payload(
    tool_kind: CodeModeToolKind,
    tool_name: &ToolName,
    input: Option<JsonValue>,
) -> Result<ToolPayload, String> {
    match tool_kind {
        CodeModeToolKind::Function => build_function_tool_payload(tool_name, input),
        CodeModeToolKind::Freeform => build_freeform_tool_payload(tool_name, input),
    }
}

fn build_function_tool_payload(
    tool_name: &ToolName,
    input: Option<JsonValue>,
) -> Result<ToolPayload, String> {
    let arguments = serialize_function_tool_arguments(tool_name, input)?;
    Ok(ToolPayload::Function { arguments })
}

fn serialize_function_tool_arguments(
    tool_name: &ToolName,
    input: Option<JsonValue>,
) -> Result<String, String> {
    match input {
        None => Ok("{}".to_string()),
        Some(JsonValue::Object(map)) => serde_json::to_string(&JsonValue::Object(map))
            .map_err(|err| format!("failed to serialize tool `{tool_name}` arguments: {err}")),
        Some(_) => Err(format!(
            "tool `{tool_name}` expects a JSON object for arguments"
        )),
    }
}

fn build_freeform_tool_payload(
    tool_name: &ToolName,
    input: Option<JsonValue>,
) -> Result<ToolPayload, String> {
    match input {
        Some(JsonValue::String(input)) => Ok(ToolPayload::Custom { input }),
        _ => Err(format!("tool `{tool_name}` expects a string input")),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use super::build_nested_tool_payload;
    use super::truncate_code_mode_result;
    use crate::session::step_context::StepContext;
    use crate::session::tests::make_session_and_context;
    use crate::tools::context::ToolPayload;
    use crate::tools::registry::ToolRegistry;
    use crate::tools::router::ToolRouter;
    use codex_code_mode::CodeModeToolKind;
    use codex_protocol::models::FunctionCallOutputContentItem;
    use codex_tools::ToolName;
    use serde_json::json;

    #[tokio::test]
    async fn start_turn_worker_creates_worker() {
        let (session, turn) = make_session_and_context().await;
        let session = Arc::new(session);
        let step_context = StepContext::for_test(Arc::new(turn));
        let router = Arc::new(ToolRouter::from_parts(
            ToolRegistry::empty_for_test(),
            Vec::new(),
            BTreeMap::new(),
            /*exec_definitions*/ None,
            /*tool_namespaces_info*/ None,
            &[],
        ));
        let step_context = step_context.with_tool_router_for_test(router);

        let _worker = session
            .services
            .code_mode_service
            .start_turn_worker(&session, step_context);
    }

    #[test]
    fn build_nested_tool_payload_uses_function_kind() {
        let payload = build_nested_tool_payload(
            CodeModeToolKind::Function,
            &ToolName::plain("example"),
            Some(json!({ "value": 1 })),
        )
        .expect("function payload should serialize");

        match payload {
            ToolPayload::Function { arguments } => {
                assert_eq!(arguments, r#"{"value":1}"#.to_string());
            }
            other => panic!("expected function payload, got {other:?}"),
        }
    }

    #[test]
    fn build_nested_tool_payload_uses_freeform_kind() {
        let payload = build_nested_tool_payload(
            CodeModeToolKind::Freeform,
            &ToolName::plain("example"),
            Some(json!("hello")),
        )
        .expect("freeform payload should preserve string input");

        match payload {
            ToolPayload::Custom { input } => {
                assert_eq!(input, "hello".to_string());
            }
            other => panic!("expected freeform payload, got {other:?}"),
        }
    }

    #[test]
    fn truncated_text_output_starts_with_warning() {
        let items = vec![FunctionCallOutputContentItem::InputText {
            text: "0123456789012345678901234567890123456789".to_string(),
        }];

        assert_eq!(
            truncate_code_mode_result(
                items,
                Default::default(),
                &mut Default::default(),
                Some(5),
                /*truncated_output_dir*/ None
            )
            .0,
            vec![FunctionCallOutputContentItem::InputText {
                text: concat!(
                    "Warning: truncated output (original token count: 10)\n",
                    "Total output lines: 1\n\n",
                    "0123456789…5 tokens truncated…0123456789"
                )
                .to_string(),
            }]
        );
    }

    #[test]
    fn over_budget_audio_output_is_omitted() {
        let items = vec![FunctionCallOutputContentItem::inline_audio(format!(
            "data:audio/wav;base64,{}",
            "A".repeat(100)
        ))];

        assert_eq!(
            truncate_code_mode_result(
                items,
                Default::default(),
                &mut Default::default(),
                Some(5),
                /*truncated_output_dir*/ None
            )
            .0,
            vec![FunctionCallOutputContentItem::InputText {
                text: "[omitted 1 audio items ...]".to_string(),
            }]
        );
    }

    #[test]
    fn client_figure_receipts_never_spill_or_match_authored_text() {
        use codex_code_mode::FunctionCallOutputContentItem as Item;
        let figure = Item::InputFigure {
            json: r#"{"type":"table","title":"private","columns":["x"],"rows":[[1]]}"#.into(),
        };
        for (budget, omitted) in [(0, 16), (4, 16), (5, 15)] {
            let dir = tempfile::tempdir().expect("spill directory");
            let mut items = vec![figure.clone(); 18];
            items.push(Item::InputText {
                text: "[figure: table]".into(),
            });
            let mut receipts = codex_utils_output_truncation::FigureReceipts::default();
            let content = super::into_function_call_output_content_items(
                items,
                Some(&mut receipts),
                &mut Default::default(),
            );
            let (result, stats) = truncate_code_mode_result(
                content,
                receipts,
                &mut Default::default(),
                Some(budget),
                Some(dir.path()),
            );
            assert_eq!(stats.retained, 16);
            assert_eq!(stats.omitted, 2);
            assert_eq!(stats.receipts_omitted, omitted as u64);
            let texts: Vec<_> = result
                .iter()
                .map(|item| match item {
                    FunctionCallOutputContentItem::InputText { text } => text.as_str(),
                    _ => panic!("unexpected item"),
                })
                .collect();
            assert_eq!(
                texts.last().copied(),
                Some(format!("[figures omitted: 2, receipts omitted: {omitted}]").as_str())
            );
            if budget == 4 {
                assert_eq!(
                    texts,
                    vec![
                        "[figure: table]",
                        "[figures omitted: 2, receipts omitted: 16]"
                    ]
                );
            } else {
                let spills = std::fs::read_dir(dir.path())
                    .expect("read directory")
                    .map(|file| {
                        std::fs::read_to_string(file.expect("spill").path()).expect("read spill")
                    })
                    .collect::<Vec<_>>();
                assert_eq!(spills, vec!["[figure: table]"]);
                assert_eq!(texts.len(), if budget == 5 { 3 } else { 2 });
            }
        }
    }
}

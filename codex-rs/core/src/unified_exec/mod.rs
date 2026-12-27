//! Interactive processes run on the host or a selected executor after approval.
//! The process manager owns launch, streaming and reuse. The tool orchestrator
//! handles approvals and retries for executor-reported denials.

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::Weak;

use codex_utils_output_truncation::TruncationPolicy;
use codex_utils_path_uri::PathUri;
use rand::Rng;
use rand::rng;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::session::turn_context::TurnContext;
use crate::tools::handlers::unified_exec::preparation::PreparedExecCommand;

mod async_watcher;
pub(crate) mod command_log;
mod command_sessions;
mod command_wait;
mod errors;
mod oneshot;
pub(crate) mod output;
mod process;
mod process_manager;
pub(crate) mod skill_read_receipt;
pub(crate) use process_manager::TerminateProcessOutcome;
pub(crate) use process_manager::exec_env_policy_from_shell_policy;
mod process_state;
pub(crate) mod shell_evidence;
mod shell_snapshot;
mod stdin_approval;

pub(crate) fn set_deterministic_process_ids_for_tests(enabled: bool) {
    process_manager::set_deterministic_process_ids_for_tests(enabled);
}

pub(crate) use command_sessions::command_sessions_state;
pub(crate) use command_wait::ClaimedOutput;
pub(crate) use errors::UnifiedExecError;
pub(crate) use process::UnifiedExecProcess;
pub(crate) use stdin_approval::TerminalPermissions;
pub(crate) use stdin_approval::TerminalSandboxSource;

pub(crate) const MIN_FOREGROUND_WAIT_MS: u64 = 5_000;
const INTERACTIVE_BATCH: tokio::time::Duration = tokio::time::Duration::from_millis(250);
pub(crate) const DEFAULT_MAX_BACKGROUND_TERMINAL_TIMEOUT_MS: u64 = 300_000;
pub(crate) const DEFAULT_MAX_OUTPUT_TOKENS: usize = 10_000;
pub(crate) const UNIFIED_EXEC_OUTPUT_MAX_BYTES: usize = 1024 * 1024; // 1 MiB
pub(crate) const MAX_UNIFIED_EXEC_PROCESSES: usize = 64;

const MAX_TRACE_ID_BYTES: usize = 256;

fn trace_id(id: &str) -> Option<&str> {
    (!id.is_empty() && id.len() <= MAX_TRACE_ID_BYTES).then_some(id)
}

#[derive(Clone, Debug)]
pub(crate) struct ExecServerEnvConfig {
    pub(crate) policy: codex_exec_server::ExecEnvPolicy,
    pub(crate) local_policy_env: HashMap<String, String>,
}

/// Command after shell rewriting, ready for a local or executor launch.
pub(crate) struct ExecRequest<'a> {
    pub(crate) command: Vec<String>,
    pub(crate) cwd: PathUri,
    pub(crate) env: HashMap<String, String>,
    pub(crate) exec_server_env_config: Option<&'a ExecServerEnvConfig>,
    pub(crate) shell_snapshot: Option<&'a codex_exec_server::ShellSnapshotRequest>,
}

pub(crate) struct UnifiedExecContext {
    pub session: Arc<Session>,
    pub step_context: Arc<StepContext>,
    pub cancellation_token: CancellationToken,
    pub call_id: String,
}

impl UnifiedExecContext {
    pub fn new(
        session: Arc<Session>,
        step_context: Arc<StepContext>,
        cancellation_token: CancellationToken,
        call_id: String,
    ) -> Self {
        Self {
            session,
            step_context,
            cancellation_token,
            call_id,
        }
    }
}

pub(crate) struct ExecCommandRequest {
    pub prepared: PreparedExecCommand,
    pub reservation: Arc<ProcessIdReservation>,
}

/// The process and environment behind a terminal session ID at the time of lookup.
#[derive(Clone, Debug)]
pub(crate) struct TerminalSession {
    pub(crate) process_id: i32,
    process: Arc<UnifiedExecProcess>,
    call_id: String,
    hook_command: String,
    tool_cwd: Option<PathUri>,
    pub(crate) environment_id: String,
}

impl TerminalSession {
    pub(crate) fn completion_review(&self) -> &tokio::sync::OnceCell<Result<(), String>> {
        &self.process.completion_review
    }
}

impl From<&ProcessEntry> for TerminalSession {
    fn from(entry: &ProcessEntry) -> Self {
        Self {
            process_id: entry.process_id,
            process: Arc::clone(&entry.process),
            call_id: entry.call_id.clone(),
            hook_command: entry.hook_command.clone(),
            tool_cwd: (entry.environment_id == codex_exec_server::LOCAL_ENVIRONMENT_ID)
                .then(|| entry.cwd.clone()),
            environment_id: entry.environment_id.clone(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct WriteStdinRequest<'a> {
    pub terminal: &'a TerminalSession,
    pub input: &'a str,
    pub max_output_tokens: Option<usize>,
    pub truncation_policy: TruncationPolicy,
    pub interaction_event: Option<WriteStdinInteractionEvent<'a>>,
}

pub(crate) struct WriteStdinInteractionEvent<'a> {
    pub session: &'a Arc<Session>,
    pub turn: &'a Arc<TurnContext>,
}

impl std::fmt::Debug for WriteStdinInteractionEvent<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("WriteStdinInteractionEvent")
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum WaitMode {
    #[default]
    Any,
    All,
}

#[derive(Default)]
struct ProcessStore {
    processes: HashMap<i32, ProcessEntry>,
    launch_ids: Arc<StdMutex<HashSet<i32>>>,
    last_deterministic_id: i32,
}

impl ProcessStore {
    // A terminal can stay pollable after its last event, or finish publishing
    // after removal. Both the entry and the last publisher must be gone.
    fn try_reserve(&self, id: i32) -> Option<Arc<ProcessIdReservation>> {
        if self.processes.contains_key(&id) {
            return None;
        }
        let mut launch_ids = self
            .launch_ids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        launch_ids.insert(id).then(|| {
            Arc::new(ProcessIdReservation {
                id,
                launch_ids: Arc::clone(&self.launch_ids),
            })
        })
    }
}

/// Keeps the ID reserved until launch finishes, even if terminal cleanup runs first.
pub(crate) struct ProcessIdReservation {
    id: i32,
    launch_ids: Arc<StdMutex<HashSet<i32>>>,
}

impl ProcessIdReservation {
    pub(crate) fn id(&self) -> i32 {
        self.id
    }
}

impl Drop for ProcessIdReservation {
    fn drop(&mut self) {
        self.launch_ids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
    }
}

pub(crate) struct UnifiedExecProcessManager {
    // Cleanup of background terminals is not a permanent session shutdown.
    pub(crate) command_writes: tokio_util::task::TaskTracker,
    process_store: Mutex<ProcessStore>,
    foreground_wait: tokio::time::Duration,
    pub(crate) shell_roots: arc_swap::ArcSwap<shell_evidence::ShellEvidenceRoots>,
    publications: tokio_util::task::TaskTracker,
    pub(crate) launch_failure_writes: tokio_util::task::TaskTracker,
}

impl UnifiedExecProcessManager {
    pub(crate) fn new(
        foreground_wait_ms: u64,
        shell_roots: shell_evidence::ShellEvidenceRoots,
    ) -> Self {
        Self {
            command_writes: tokio_util::task::TaskTracker::new(),
            process_store: Mutex::new(ProcessStore::default()),
            shell_roots: arc_swap::ArcSwap::from_pointee(shell_roots),
            publications: tokio_util::task::TaskTracker::new(),
            launch_failure_writes: tokio_util::task::TaskTracker::new(),
            foreground_wait: tokio::time::Duration::from_millis(
                foreground_wait_ms.max(MIN_FOREGROUND_WAIT_MS),
            ),
        }
    }
}

impl Default for UnifiedExecProcessManager {
    fn default() -> Self {
        Self::new(
            DEFAULT_MAX_BACKGROUND_TERMINAL_TIMEOUT_MS,
            Default::default(),
        )
    }
}

struct ProcessEntry {
    process: Arc<UnifiedExecProcess>,
    call_id: String,
    turn_id: String,
    process_id: i32,
    cwd: PathUri,
    initial_exec_command_active: Arc<std::sync::atomic::AtomicBool>,
    hook_command: String,
    tty: bool,
    environment_id: String,
    permissions: TerminalPermissions,
    session: Weak<Session>,
    last_used: tokio::time::Instant,
}

pub(crate) fn resolve_max_tokens(max_tokens: Option<usize>) -> usize {
    max_tokens.unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS)
}

pub(crate) fn generate_chunk_id() -> String {
    let mut rng = rng();
    (0..6)
        .map(|_| format!("{:x}", rng.random_range(0..16)))
        .collect()
}

#[cfg(test)]
#[cfg(unix)]
#[path = "process_tests.rs"]
mod process_tests;
#[cfg(test)]
#[cfg(unix)]
#[path = "mod_tests.rs"]
mod tests;

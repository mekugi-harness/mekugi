//! One bounded observation of retained commands. Process lifetimes are independent.
use futures::StreamExt;
use std::path::PathBuf;

use codex_tools::JsonToolOutput;
use schemars::JsonSchema;

use serde::Serialize;
use serde_json::json;
use tokio::sync::watch;
use tokio::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::TerminalSession;
use super::process::UnifiedExecProcess;
use crate::tools::context::CompletedCommand;
use crate::tools::context::CompletionStatus;
use crate::tools::context::ExecCommandToolOutput;

const COMMAND_WAIT_MAX: Duration = Duration::from_secs(300);
const COMMAND_IDLE_WAKE: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WakeReason {
    Completed,
    CommandFailed,
    WaitElapsed,
    OutputIdle,
    InteractiveOutput,
    Steered,
    Scheduled,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum PendingStatus {
    Running,
    Interactive,
    Finalizing,
}

#[derive(Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PendingCommand {
    session_id: i32,
    status: PendingStatus,
    elapsed_ms: u128,
    idle_ms: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_tail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    log_path: Option<PathBuf>,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
enum WaitResult<'a> {
    Delivered {
        session_id: i32,
        #[serde(flatten)]
        command: CompletedCommand<'a>,
    },
    Blocked {
        session_id: i32,
        status: CompletionStatus,
        event_call_id: &'a str,
        result_blocked: bool,
    },
}

#[derive(Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WaitCommandsOutput<'a> {
    wake_reason: WakeReason,
    waited_ms: u128,
    results: Vec<WaitResult<'a>>,
    pending: Vec<PendingCommand>,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<String>,
}

impl<'a> WaitCommandsOutput<'a> {
    pub(crate) fn reminder(
        id: &'a str,
        at: String,
        started: Instant,
        wake_reason: WakeReason,
    ) -> Self {
        Self {
            wake_reason,
            waited_ms: started.elapsed().as_millis(),
            results: Vec::new(),
            pending: Vec::new(),
            id: Some(id),
            at: Some(at),
        }
    }
}

#[derive(Default)]
struct Progress {
    last_output_at: Option<Instant>,
    output_generation: u64,
    last_idle_wake_generation: Option<u64>,
    previewed_generation: u64,
    batch_ready: bool,
}

impl Progress {
    fn idle_deadline(&self, start: Instant) -> Option<Instant> {
        (self.last_idle_wake_generation != Some(self.output_generation))
            .then(|| start.max(self.last_output_at.unwrap_or(start)) + COMMAND_IDLE_WAKE)
    }
}

// Separate from the async buffer lock: slow log I/O must not block the watchdog.
#[derive(Clone)]
pub(super) struct OutputActivity(watch::Sender<Progress>);

impl Default for OutputActivity {
    fn default() -> Self {
        Self(watch::Sender::new(Progress::default()))
    }
}

impl OutputActivity {
    pub(super) fn appended(&self) {
        self.0.send_if_modified(|p| {
            let rearm = p.last_idle_wake_generation == Some(p.output_generation);
            p.output_generation += 1;
            p.last_output_at = Some(Instant::now());
            // A scheduled idle check reads the latest timestamp when it fires.
            // Only wake a disarmed observer, not every time the process writes.
            rearm
        });
    }

    pub(super) fn foreground_handoff(&self, start: Instant) {
        self.0.send_if_modified(|p| {
            if p.last_output_at.unwrap_or(start).elapsed() >= COMMAND_IDLE_WAKE {
                p.last_idle_wake_generation = Some(p.output_generation);
            }
            false
        });
    }

    pub(super) fn mark_drained(&self) {
        self.0.send_if_modified(|p| {
            p.previewed_generation = p.output_generation;
            false
        });
    }

    pub(super) fn terminal_batch(&self) {
        self.0.send_modify(|p| p.batch_ready = true);
    }

    async fn diagnostic(&self, process: &UnifiedExecProcess, start: Instant) -> WakeReason {
        let mut changes = self.0.subscribe();
        loop {
            changes.borrow_and_update();
            if process.has_exited() {
                return std::future::pending().await;
            }
            let mut deadline = None;
            let mut reason = None;
            self.0.send_if_modified(|p| {
                if process.interactive {
                    if std::mem::take(&mut p.batch_ready) {
                        reason = Some(WakeReason::InteractiveOutput);
                    }
                } else if let Some(at) = p.idle_deadline(start) {
                    if at <= Instant::now() {
                        p.last_idle_wake_generation = Some(p.output_generation);
                        reason = Some(WakeReason::OutputIdle);
                    } else {
                        deadline = Some(at);
                    }
                }
                false
            });
            if let Some(reason) = reason {
                return reason;
            }
            if let Some(at) = deadline {
                tokio::time::sleep_until(at).await;
            } else {
                // The process owns the sender throughout this observation.
                let _ = changes.changed().await;
            }
        }
    }
}

/// Receivers are delivery claims, separate from readiness subscriptions. Dropping
/// the last uncommitted claim sends the watcher down the unattended path.
pub(super) struct CompletionDelivery {
    pub(super) cell_id: Option<String>,
    claims: watch::Sender<()>,
    delivered: CancellationToken,
}

impl Default for CompletionDelivery {
    fn default() -> Self {
        Self {
            cell_id: None,
            claims: watch::Sender::new(()),
            delivered: CancellationToken::new(),
        }
    }
}

impl CompletionDelivery {
    pub(super) fn uncollected_in(&self, cell_id: &str) -> bool {
        self.cell_id.as_deref() == Some(cell_id) && !self.delivered.is_cancelled()
    }

    pub(super) async fn collected(&self) -> bool {
        tokio::select! {
            _ = self.delivered.cancelled() => true,
            _ = self.claims.closed() => self.delivered.is_cancelled(),
        }
    }
}

// Hold the subscription, not the full process and its bounded transcript.
type CompletionClaim = (CancellationToken, watch::Receiver<()>);

pub(crate) struct ClaimedOutput<T> {
    pub(crate) output: T,
    pub(crate) claims: Vec<CompletionClaim>,
}

impl<T> ClaimedOutput<T> {
    pub(crate) fn acknowledge(&self) {
        for (delivered, _) in &self.claims {
            delivered.cancel();
        }
    }
}

impl TerminalSession {
    pub(crate) fn claim_delivery(&self) -> CompletionClaim {
        let delivery = &self.process.delivery;
        (delivery.delivered.clone(), delivery.claims.subscribe())
    }

    fn reviewed_command(&self, budget: usize) -> Option<ExecCommandToolOutput> {
        match self.completion_review().get() {
            Some(Ok(())) => self.completed_result(budget),
            _ => None,
        }
    }

    fn result<'a>(&'a self, command: Option<&'a ExecCommandToolOutput>) -> WaitResult<'a> {
        match command {
            Some(command) => WaitResult::Delivered {
                session_id: self.process_id,
                command: command.completed_command(),
            },
            None => WaitResult::Blocked {
                session_id: self.process_id,
                status: CompletionStatus::Completed,
                event_call_id: &self.call_id,
                result_blocked: true,
            },
        }
    }

    pub(super) fn reviewed_value(&self, budget: usize) -> serde_json::Value {
        json!(self.result(self.reviewed_command(budget).as_ref()))
    }

    fn pending_value(
        &self,
        reason: WakeReason,
        start: Instant,
        remaining: &mut usize,
    ) -> PendingCommand {
        let process = &self.process;
        let activity = &process.activity.0;
        let last_output = activity
            .borrow()
            .last_output_at
            .unwrap_or(process.started_at);
        let mut value = PendingCommand {
            session_id: self.process_id,
            status: if process.interactive {
                PendingStatus::Interactive
            } else {
                PendingStatus::Running
            },
            elapsed_ms: process.started_at.elapsed().as_millis(),
            idle_ms: last_output.elapsed().as_millis(),
            output_tail: None,
            log_path: None,
        };
        if process.has_exited() || *process.finished.borrow() {
            value.status = PendingStatus::Finalizing;
            return value;
        }
        if reason == WakeReason::Steered {
            return value;
        }
        // Coalesce simultaneous edges into this wake. An unchanged set of
        // quiet jobs must not wake once per ID on successive waits.
        if reason == WakeReason::OutputIdle && !process.interactive {
            activity.send_if_modified(|p| {
                if p.idle_deadline(start)
                    .is_some_and(|at| at <= Instant::now())
                {
                    p.last_idle_wake_generation = Some(p.output_generation);
                }
                false
            });
        }
        if let Ok(buffers) = process.output_handles().output_buffer.try_lock() {
            if process.has_exited() {
                value.status = PendingStatus::Finalizing;
                return value;
            }
            value.log_path = buffers.log.available_path().cloned();
            activity.send_if_modified(|p| {
                if *remaining > 0 && p.previewed_generation != p.output_generation {
                    let budget = super::output::output_budget(Some((*remaining).min(256)));
                    let bytes = buffers.transcript.suffix(budget);
                    let text = String::from_utf8_lossy(&bytes);
                    let tail = super::output::tail(&text, budget);
                    *remaining -= tail.len().div_ceil(4);
                    value.output_tail = Some(tail.to_owned());
                    p.previewed_generation = p.output_generation;
                }
                false
            });
        }
        value
    }
}

pub(super) async fn observe(
    selected: Vec<TerminalSession>,
    max_tokens: Option<usize>,
    steer: &CancellationToken,
    started: Instant,
    deadline: Option<Instant>,
) -> ClaimedOutput<JsonToolOutput> {
    let claims = selected
        .iter()
        .map(TerminalSession::claim_delivery)
        .collect::<Vec<_>>();
    let wake_on_failure = deadline.is_none() && selected.len() > 1;
    let completions = selected
        .iter()
        .map(|t| async move {
            let mut rx = t.process.finished.subscribe();
            let _ = rx.wait_for(|done| *done).await;
            // Only disclose a failure once the same result can be delivered.
            wake_on_failure
                && matches!(t.completion_review().get(), Some(Ok(())))
                && t.completion_for_review()
                    .await
                    .exit_code
                    .is_some_and(|code| code != 0)
        })
        .collect::<futures::stream::FuturesUnordered<_>>();
    let mut diagnostics = futures::stream::FuturesUnordered::new();
    if deadline.is_none() {
        for session in &selected {
            diagnostics.push(
                session
                    .process
                    .activity
                    .diagnostic(&session.process, started),
            );
        }
    }
    let mut reason = tokio::select! {
        biased;
        failed = completions.any(futures::future::ready) => if failed {
            WakeReason::CommandFailed
        } else {
            WakeReason::Completed
        },
        _ = steer.cancelled() => WakeReason::Steered,
        _ = tokio::time::sleep_until(deadline.unwrap_or(started + COMMAND_WAIT_MAX)) => WakeReason::WaitElapsed,
        Some(reason) = diagnostics.next(), if deadline.is_none() => reason,
    };
    // Stop accepting signals before selecting results. Later completions
    // must still deliver their own output while this batch is rendered.
    drop(diagnostics);
    let (completed, pending): (Vec<_>, Vec<_>) = selected
        .into_iter()
        .zip(claims)
        .partition(|(t, _)| *t.process.finished.borrow());
    if pending.is_empty() {
        reason = WakeReason::Completed;
    }
    let waited_ms = started.elapsed().as_millis();
    let mut remaining = 1024;
    let pending = pending
        .into_iter()
        .map(|(terminal, _)| terminal.pending_value(reason, started, &mut remaining))
        .collect::<Vec<_>>();
    let budget = super::resolve_max_tokens(max_tokens) / completed.len().max(1);
    // Keep the budgeted captures alive until the batch has been serialized.
    // The borrowed projection never duplicates the full retained transcript.
    let reviewed: Vec<_> = completed
        .iter()
        .map(|(terminal, _)| terminal.reviewed_command(budget))
        .collect();
    let results = completed
        .iter()
        .zip(&reviewed)
        .map(|((terminal, _), command)| terminal.result(command.as_ref()))
        .collect();
    let output = JsonToolOutput::new(json!(WaitCommandsOutput {
        wake_reason: reason,
        waited_ms,
        results,
        pending,
        id: None,
        at: None,
    }));
    ClaimedOutput {
        output,
        claims: completed.into_iter().map(|(_, claim)| claim).collect(),
    }
}

#[cfg(test)]
#[path = "command_wait_tests.rs"]
mod tests;

//! One bounded observation of retained commands. Process lifetimes are independent.
use codex_tools::JsonToolOutput;

use serde::Serialize;
use serde_json::Value;
use serde_json::json;
use tokio::sync::watch;
use tokio::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::TerminalSession;
use super::WaitMode;
use super::process::UnifiedExecProcess;

const COMMAND_WAIT_MAX: Duration = Duration::from_secs(300);
const COMMAND_IDLE_WAKE: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum WakeReason {
    Completed,
    WaitElapsed,
    OutputIdle,
    InteractiveOutput,
    Steered,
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
    claims: watch::Sender<()>,
    delivered: CancellationToken,
}

impl Default for CompletionDelivery {
    fn default() -> Self {
        Self {
            claims: watch::Sender::new(()),
            delivered: CancellationToken::new(),
        }
    }
}

impl CompletionDelivery {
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

    pub(super) fn reviewed_value(&self, budget: usize) -> Value {
        if matches!(self.completion_review().get(), Some(Ok(())))
            && let Some(mut result) = self.completed_result(budget)
        {
            result.process_id = Some(self.process_id);
            return result.command_value();
        }

        json!({
            "session_id": self.process_id, "status": "completed",
            "event_call_id": self.call_id, "result_blocked": true
        })
    }

    fn pending_value(&self, reason: WakeReason, start: Instant, remaining: &mut usize) -> Value {
        let process = &self.process;
        let activity = &process.activity.0;
        let last_output = activity
            .borrow()
            .last_output_at
            .unwrap_or(process.started_at);
        let mut value = json!({
            "session_id": self.process_id,
            "status": if process.interactive { "interactive" } else { "running" },
            "elapsed_ms": process.started_at.elapsed().as_millis(),
            "idle_ms": last_output.elapsed().as_millis(),
        });
        if process.has_exited() || *process.finished.borrow() {
            value["status"] = "finalizing".into();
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
                value["status"] = "finalizing".into();
                return value;
            }
            if let Some(path) = buffers.log.available_path() {
                value["log_path"] = json!(path);
            }
            activity.send_if_modified(|p| {
                if *remaining > 0 && p.previewed_generation != p.output_generation {
                    let budget = super::output::output_budget(Some((*remaining).min(256)));
                    let bytes = buffers.transcript.suffix(budget);
                    let text = String::from_utf8_lossy(&bytes);
                    let tail = super::output::tail(&text, budget);
                    *remaining -= tail.len().div_ceil(4);
                    value["output_tail"] = tail.into();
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
    mode: WaitMode,
    max_tokens: Option<usize>,
    steer: &CancellationToken,
    started: Instant,
) -> ClaimedOutput<JsonToolOutput> {
    let claims = selected
        .iter()
        .map(TerminalSession::claim_delivery)
        .collect::<Vec<_>>();
    let mut subscriptions = selected
        .iter()
        .map(|t| t.process.finished.subscribe())
        .collect::<Vec<_>>();
    let completed = async {
        let waits = subscriptions.iter_mut().map(|rx| {
            Box::pin(async move {
                let _ = rx.wait_for(|done| *done).await;
            })
        });
        match mode {
            WaitMode::Any => {
                futures::future::select_all(waits).await;
            }
            WaitMode::All => {
                futures::future::join_all(waits).await;
            }
        }
    };
    let mut reason = tokio::select! {
        biased;
        _ = completed => WakeReason::Completed,
        _ = steer.cancelled() => WakeReason::Steered,
        _ = tokio::time::sleep_until(started + COMMAND_WAIT_MAX) => WakeReason::WaitElapsed,
        (reason, _, _) = futures::future::select_all(selected.iter().map(|t|
            Box::pin(t.process.activity.diagnostic(&t.process, started))
        )) => reason,
    };
    // Stop accepting signals before selecting results. Later completions
    // must still deliver their own output while this batch is rendered.
    drop(subscriptions);
    let (completed, pending): (Vec<_>, Vec<_>) = selected
        .into_iter()
        .zip(claims)
        .partition(|(t, _)| *t.process.finished.borrow());
    if pending.is_empty() || (matches!(mode, WaitMode::Any) && !completed.is_empty()) {
        reason = WakeReason::Completed;
    }
    let waited_ms = started.elapsed().as_millis();
    let mut remaining = 1024;
    let pending = pending
        .into_iter()
        .map(|(terminal, _)| terminal.pending_value(reason, started, &mut remaining))
        .collect::<Vec<_>>();
    let budget = super::resolve_max_tokens(max_tokens) / completed.len().max(1);
    let mut results = Vec::with_capacity(completed.len());
    let mut claims = Vec::with_capacity(completed.len());
    for (terminal, claim) in completed {
        results.push(terminal.reviewed_value(budget));
        claims.push(claim);
    }
    ClaimedOutput {
        output: JsonToolOutput::new(
            json!({"wake_reason": reason, "waited_ms": waited_ms, "results": results, "pending": pending}),
        ),
        claims,
    }
}

#[cfg(test)]
#[path = "command_wait_tests.rs"]
mod tests;

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::sync::Mutex;
use tokio::sync::broadcast;
use tokio::time::Duration;
use tokio::time::Instant;
use tokio::time::Sleep;

use super::TerminalSession;
use super::UnifiedExecContext;
use super::command_log::CommandStatus;
use super::command_log::OutputScope;
use super::process::OutputBuffers;
use super::process::UnifiedExecProcess;
use crate::context::ContextualUserFragment;
use crate::context::InternalContextSource;
use crate::context::InternalModelContextFragment;
use crate::exec::MAX_EXEC_OUTPUT_DELTAS_PER_CALL;
use crate::session::session::Session;
use crate::session::turn_context::TurnContext;
use crate::tools::events::ToolEmitter;
use crate::tools::events::ToolEventCtx;
use crate::tools::events::ToolEventFailure;
use crate::tools::events::ToolEventStage;
use crate::tools::handlers::unified_exec::review_completion;
use codex_core_plugins::PluginCommandAttribution;
use codex_protocol::exec_output::ExecToolCallOutput;
use codex_protocol::exec_output::StreamOutput;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::ExecCommandOutputDeltaEvent;
use codex_protocol::protocol::ExecCommandSource;
use codex_protocol::protocol::ExecOutputStream;
use codex_utils_path_uri::PathUri;

pub(crate) const TRAILING_OUTPUT_GRACE: Duration = Duration::from_millis(100);

/// Upper bound for a single ExecCommandOutputDelta chunk emitted by unified exec.
///
/// The unified exec output buffer already caps *retained* output (see
/// `UNIFIED_EXEC_OUTPUT_MAX_BYTES`), but we also cap per-event payload size so
/// downstream event consumers (especially app-server JSON-RPC) don't have to
/// process arbitrarily large delta payloads.
const UNIFIED_EXEC_OUTPUT_DELTA_MAX_BYTES: usize = 8192;

struct Emitter {
    remaining_deltas: usize,
    session: Arc<Session>,
    turn: Arc<TurnContext>,
    call_id: String,
}

struct Buffer<const MAX_BYTES: usize = UNIFIED_EXEC_OUTPUT_DELTA_MAX_BYTES> {
    pending: Vec<u8>,
    emitter: Emitter,
}

/// Spawn a background task that emits ExecCommandOutputDelta events on UTF‑8 boundaries.
pub(super) fn start_streaming_output(
    process: &UnifiedExecProcess,
    context: &UnifiedExecContext,
    mut receiver: broadcast::Receiver<Vec<u8>>,
) {
    let output_drained = process.output_drained_notify();
    let exit_token = process.cancellation_token();
    let output_closed = process.output_handles().output_closed.clone();

    let emitter = Emitter {
        remaining_deltas: MAX_EXEC_OUTPUT_DELTAS_PER_CALL,
        session: Arc::clone(&context.session),
        turn: Arc::clone(&context.step_context.turn),
        call_id: context.call_id.clone(),
    };

    tokio::spawn(async move {
        use tokio::sync::broadcast::error::RecvError;

        let mut output: Buffer = Buffer {
            pending: Vec::new(),
            emitter,
        };

        let mut grace_sleep: Option<Pin<Box<Sleep>>> = None;

        loop {
            tokio::select! {
                _ = exit_token.cancelled(), if grace_sleep.is_none() => {
                    let deadline = Instant::now() + TRAILING_OUTPUT_GRACE;
                    grace_sleep.replace(Box::pin(tokio::time::sleep_until(deadline)));
                }

                _ = async {
                    if let Some(sleep) = grace_sleep.as_mut() {
                        sleep.as_mut().await;
                    }
                }, if grace_sleep.is_some() => {
                    break;
                }

                _ = output_closed.cancelled(), if grace_sleep.is_some() => break,

                received = receiver.recv() => {
                    let chunk = match received {
                        Ok(chunk) => chunk,
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => break,
                    };

                    output.push(chunk).await;
                }
            }
        }

        // Closure can win the select while the receiver still has queued chunks.
        if output_closed.is_cancelled() {
            loop {
                let chunk = match receiver.try_recv() {
                    Ok(chunk) => chunk,
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                    Err(
                        tokio::sync::broadcast::error::TryRecvError::Empty
                        | tokio::sync::broadcast::error::TryRecvError::Closed,
                    ) => break,
                };

                output.push(chunk).await;
            }
        }

        output.finish().await;
        output_drained.notify_one();
    });
}

/// Deliver prompts which arrive after the launch or input batch returned.
/// The interaction lock lets an active writer collect its own response first.
#[tracing::instrument(level = "trace", skip_all)]
async fn deliver_terminal_batches(
    process: &UnifiedExecProcess,
    context: Option<&UnifiedExecContext>,
    process_id: i32,
) {
    let output = process.output_handles();
    output.collection_finished.cancelled().await;
    if !process.interactive || !process.background.load(Ordering::Acquire) {
        return std::future::pending().await;
    }
    loop {
        let available = output.output_notify.notified();
        tokio::pin!(available);
        available.as_mut().enable();
        if output.output_buffer.lock().await.pending.total_bytes() == 0 {
            available.await;
        }
        tokio::time::sleep(super::INTERACTIVE_BATCH).await;
        let guard = process.interaction_lock().lock_owned().await;
        let batch = output.output_buffer.lock().await.take_batch();
        if batch.total_bytes() == 0 {
            continue;
        }
        process.activity.terminal_batch();
        let Some(context) = context else {
            continue;
        };
        let mut captured = super::output::CapturedStream::from(&batch);
        let details = process
            .result_details(&mut captured, OutputScope::Batch, Some(1000))
            .await;
        drop(guard);
        let mut body = serde_json::json!(details);
        body["status"] = serde_json::json!(CommandStatus::Interactive);
        body["session_id"] = process_id.into();
        body["output"] = captured.text.into();
        let fragment = command_fragment(body);
        context
            .session
            .inject_no_new_turn(
                vec![ContextualUserFragment::into(fragment)],
                Some(&context.step_context.turn),
            )
            .await;
    }
}

// Output is data from the execution host. Keep it out of developer instructions
// and escape marker boundaries before wrapping it in model context.
fn command_fragment(body: serde_json::Value) -> InternalModelContextFragment {
    InternalModelContextFragment::new(
        InternalContextSource::from_static("command_sessions"),
        body.to_string().replace('<', "\\u003c"),
    )
}

#[tracing::instrument(level = "trace", skip_all)]
async fn notify_completion(turn: Option<&UnifiedExecContext>, terminal: TerminalSession) {
    const NOTICE_TOKENS: usize = 512;
    let process = &terminal.process;
    // Publish readiness only after Bash review. A stuck review remains
    // finalizing and cannot hold a wait past its observation deadline.
    let budget = super::resolve_max_tokens(process.max_output_tokens);
    let result = terminal.completion_for_review().await;
    if let Some(ctx) = turn {
        let _ = review_completion(&ctx.session, &ctx.step_context, &terminal, result).await;
    } else {
        // Standalone MCP has no turn hooks. Publish the same captured result to waits.
        let _ = terminal.completion_review().set(Ok(()));
    }
    process
        .output_handles()
        .output_buffer
        .lock()
        .await
        .transcript = Default::default();
    process.finished.send_replace(true);
    let Some(session) = turn.map(|ctx| &ctx.session) else {
        return;
    };
    if process.delivery.collected().await {
        return;
    }

    let mut body = terminal.reviewed_value(budget.min(NOTICE_TOKENS));
    let command_run = session
        .services
        .code_mode_service
        .background_command_run(&mut body);
    session
        .record_terminal_fragment(command_fragment(body), command_run)
        .await;
}

#[expect(
    clippy::await_holding_invalid_type,
    reason = "serialize CommandLog finish with pending buffer drain"
)]
async fn finish_output_log(
    output_buffer: &Mutex<OutputBuffers>,
    termination_reason: Option<super::command_log::TerminationReason>,
) {
    let mut buffers = output_buffer.lock().await;
    buffers.log.finish(termination_reason).await;
    buffers.pending = Default::default();
}

/// Spawn a background watcher that waits for the PTY to exit and then emits a
/// single ExecCommandEnd event with the aggregated transcript.
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_exit_watcher(
    manager: &super::UnifiedExecProcessManager,
    process: Arc<UnifiedExecProcess>,
    context: Option<&UnifiedExecContext>,
    command: Vec<String>,
    cwd: PathUri,
    process_id: i32,
    plugin_attribution: Option<PluginCommandAttribution>,
    output_buffer: Arc<Mutex<OutputBuffers>>,
    started_at: Instant,
    network_denial_monitor: Option<tokio::task::JoinHandle<()>>,
) {
    let manager = manager.clone();
    let turn = context.cloned();
    let exit_token = process.cancellation_token();
    let output_drained = process.output_drained_notify();
    let interaction_lock = process.interaction_lock();
    let publication = manager.command_writes.token();
    // The standalone owner waits for cleanup as well as event publication.
    let cleanup = turn.is_none().then(|| manager.command_writes.token());

    tokio::spawn(async move {
        let _cleanup = cleanup;
        let timeout = async {
            if let Some(deadline) = process.deadline {
                tokio::time::sleep_until(deadline).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        let stop = tokio::select! {
            biased;
            _ = exit_token.cancelled() => None,
            _ = process.cancel_foreground.cancelled() => Some("cancelled"),
            _ = timeout => Some("timeout"),
            _ = deliver_terminal_batches(&process, turn.as_ref(), process_id) => unreachable!(),
        };
        if let Some(reason) = stop
            && let Ok(_permit) = process.terminate_gate.acquire().await
            && !process.has_exited()
            && !process.termination_requested.load(Ordering::Acquire)
        {
            if reason == "timeout" {
                process.mark_timed_out();
            }
            if let Err(err) = process.terminate_confirmed().await {
                process.fail_and_terminate(err.to_string());
            }
        }
        exit_token.cancelled().await;
        let _ = process.elapsed.set(started_at.elapsed());
        if turn.is_some() {
            output_drained.notified().await;
        } else {
            let _ = tokio::time::timeout(
                TRAILING_OUTPUT_GRACE,
                process.output_handles().output_closed.cancelled(),
            )
            .await;
        }
        // Deferred network denial deliberately remains observable for a short
        // window after process exit. Do not classify the terminal event until
        // that monitor has settled, even when output closes immediately.
        if let Some(network_denial_monitor) = network_denial_monitor {
            let _ = network_denial_monitor.await;
        }
        let _interaction_guard = interaction_lock.lock_owned().await;

        if process.has_exited() {
            process.wait_for_evidence().await;
        }
        if let Some(ctx) = &turn {
            let session_ref = &ctx.session;
            let call_id = &ctx.call_id;
            let turn_ref = Arc::clone(&ctx.step_context.turn);
            let duration = Instant::now().saturating_duration_since(started_at);
            if let Some(message) = process.failure_message() {
                process.record_shell_usage(session_ref, call_id);
                emit_failed_exec_end_for_unified_exec(
                    process.sandbox_type(),
                    Arc::clone(session_ref),
                    turn_ref,
                    call_id.clone(),
                    command,
                    cwd,
                    Some(process_id.to_string()),
                    plugin_attribution,
                    output_buffer,
                    String::new(),
                    message,
                    duration,
                )
                .await;
            } else {
                let exit_code = process.exit_code().unwrap_or(-1);
                let timed_out = process.timed_out();
                process.record_shell_usage(session_ref, call_id);
                emit_exec_end_for_unified_exec(
                    process.sandbox_type(),
                    Arc::clone(session_ref),
                    turn_ref,
                    call_id.clone(),
                    command,
                    cwd,
                    Some(process_id.to_string()),
                    plugin_attribution,
                    output_buffer,
                    "",
                    exit_code,
                    duration,
                    timed_out,
                )
                .await;
            }
        }
        drop(publication);
        drop(_interaction_guard);
        // Handoff and exit can race, even for a command that completed at launch.
        process
            .output_handles()
            .collection_finished
            .cancelled()
            .await;
        let handed_off = process.background.load(Ordering::Acquire);
        if handed_off || process.cancel_foreground.is_cancelled() {
            finish_output_log(
                &process.output_handles().output_buffer,
                process.termination_reason(),
            )
            .await;
        }
        if !process.termination_requested.load(Ordering::Acquire) {
            process.close_transport();
        }
        if process.cancel_foreground.is_cancelled() {
            manager.release_process(process_id, &process).await;
        }
        // Shutdown and eviction remove the handle before stopping the command.
        // Never advertise a result that a resumed thread cannot retrieve.
        if handed_off {
            let terminal = manager
                .process_store
                .lock()
                .await
                .processes
                .get(&process_id)
                .filter(|entry| Arc::ptr_eq(&entry.process, &process))
                .map(TerminalSession::from);
            if let Some(terminal) = terminal {
                notify_completion(turn.as_ref(), terminal).await;
            }
        }
        process.finished.send_replace(true);
    });
}

impl<const MAX_BYTES: usize> Buffer<MAX_BYTES> {
    async fn push(&mut self, mut bytes: Vec<u8>) {
        const {
            assert!(
                MAX_BYTES >= char::MAX.len_utf8(),
                "a frame must fit one UTF-8 scalar"
            )
        };
        let Self { pending, emitter } = self;

        // Reuse a producer chunk when it fits, retaining only an incomplete
        // UTF-8 suffix for the next push.
        if pending.is_empty() && bytes.len() <= MAX_BYTES {
            emitter
                .emit(|| {
                    let complete = utf8_boundary(&bytes);
                    pending.extend(bytes.drain(complete..));
                    bytes
                })
                .await;
            return;
        }

        let mut bytes = bytes.as_slice();
        let mut next_chunk = || {
            let space = MAX_BYTES.saturating_sub(pending.len());
            let (prefix, rest) = bytes.split_at_checked(space).unwrap_or((bytes, &[]));
            let mut chunk = Vec::with_capacity(pending.len().saturating_add(prefix.len()));
            chunk.append(pending); // Empties pending.
            chunk.extend_from_slice(prefix);
            bytes = rest;

            let complete = utf8_boundary(&chunk);
            // Only the incomplete suffix passes through pending.
            pending.extend(chunk.drain(complete..));
            chunk
        };
        while emitter.emit(&mut next_chunk).await {}
    }

    async fn finish(self) {
        let Self {
            pending,
            mut emitter,
        } = self;
        debug_assert!(
            pending.len() < char::MAX.len_utf8(),
            "only an incomplete UTF-8 scalar can remain"
        );
        emitter.emit(|| pending).await;
    }
}

impl Emitter {
    /// Build a frame only while quota remains. Returns whether a nonempty frame was sent.
    async fn emit(&mut self, make_chunk: impl FnOnce() -> Vec<u8>) -> bool {
        let Self {
            remaining_deltas,
            session,
            turn,
            call_id,
        } = self;
        let Some(remaining) = remaining_deltas.checked_sub(1) else {
            return false;
        };
        let chunk = make_chunk();
        let emit = !chunk.is_empty();
        if emit {
            let event = ExecCommandOutputDeltaEvent {
                call_id: call_id.clone(),
                stream: ExecOutputStream::Stdout,
                chunk,
            };
            session
                .send_event(turn.as_ref(), EventMsg::ExecCommandOutputDelta(event))
                .await;
            *remaining_deltas = remaining;
        }
        emit
    }
}

/// Emit an ExecCommandEnd event for a unified exec session, using the transcript
/// as the primary source of aggregated_output and falling back to the provided
/// text when the transcript is empty.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn emit_exec_end_for_unified_exec(
    sandbox_type: Option<codex_protocol::sandbox::SandboxType>,
    session_ref: Arc<Session>,
    turn_ref: Arc<TurnContext>,
    call_id: String,
    command: Vec<String>,
    cwd: PathUri,
    process_id: Option<String>,
    plugin_attribution: Option<PluginCommandAttribution>,
    output_buffer: Arc<Mutex<OutputBuffers>>,
    fallback_output: &str,
    exit_code: i32,
    duration: Duration,
    timed_out: bool,
) {
    let aggregated_output = resolve_aggregated_output(&output_buffer, fallback_output).await;
    let output = ExecToolCallOutput {
        exit_code,
        aggregated_output: StreamOutput::new(aggregated_output),
        duration,
        timed_out,
        ..Default::default()
    };
    let mut event_ctx = ToolEventCtx::new(session_ref.as_ref(), turn_ref.as_ref(), &call_id);
    event_ctx.sandbox_type = sandbox_type;
    let emitter = ToolEmitter::unified_exec(
        &command,
        cwd,
        ExecCommandSource::UnifiedExecStartup,
        process_id,
        plugin_attribution,
    );
    emitter
        .emit(event_ctx, ToolEventStage::Success(output))
        .await;
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn emit_failed_exec_end_for_unified_exec(
    sandbox_type: Option<codex_protocol::sandbox::SandboxType>,
    session_ref: Arc<Session>,
    turn_ref: Arc<TurnContext>,
    call_id: String,
    command: Vec<String>,
    cwd: PathUri,
    process_id: Option<String>,
    plugin_attribution: Option<PluginCommandAttribution>,
    output_buffer: Arc<Mutex<OutputBuffers>>,
    fallback_output: String,
    message: String,
    duration: Duration,
) {
    let stdout = if fallback_output.is_empty() {
        resolve_aggregated_output(&output_buffer, &fallback_output).await
    } else {
        fallback_output
    };
    let aggregated_output = if stdout.is_empty() {
        message.clone()
    } else {
        format!("{stdout}\n{message}")
    };
    let output = ExecToolCallOutput {
        exit_code: -1,
        stdout: StreamOutput::new(stdout),
        stderr: StreamOutput::new(message),
        aggregated_output: StreamOutput::new(aggregated_output),
        duration,
        timed_out: false,
    };
    let mut event_ctx = ToolEventCtx::new(session_ref.as_ref(), turn_ref.as_ref(), &call_id);
    event_ctx.sandbox_type = sandbox_type;
    let emitter = ToolEmitter::unified_exec(
        &command,
        cwd,
        ExecCommandSource::UnifiedExecStartup,
        process_id,
        plugin_attribution,
    );
    emitter
        .emit(
            event_ctx,
            ToolEventStage::Failure(ToolEventFailure::Output(output)),
        )
        .await;
}

/// Keep only a potentially incomplete UTF-8 suffix; malformed bytes remain raw.
/// A UTF-8 scalar spans at most four bytes, so its incomplete tail fits in three.
fn utf8_boundary(bytes: &[u8]) -> usize {
    let mut boundary = bytes.len().saturating_sub(char::MAX.len_utf8() - 1);
    while boundary < bytes.len() {
        match std::str::from_utf8(&bytes[boundary..]) {
            Ok(s) => return boundary + s.len(),
            Err(error) => {
                boundary += error.valid_up_to();
                if let Some(invalid_len) = error.error_len() {
                    boundary += invalid_len;
                } else {
                    return boundary;
                }
            }
        }
    }
    bytes.len()
}

async fn resolve_aggregated_output(
    output_buffer: &Arc<Mutex<OutputBuffers>>,
    fallback: &str,
) -> String {
    let guard = output_buffer.lock().await;
    if guard.transcript.retained_bytes() == 0 {
        return fallback.to_owned();
    }

    String::from_utf8_lossy(&guard.transcript.to_bytes_with_omission_marker()).to_string()
}

#[cfg(test)]
#[path = "async_watcher_tests.rs"]
mod tests;

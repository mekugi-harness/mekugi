mod callbacks;
mod conversions;
mod types;

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use serde_json::Value as JsonValue;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use self::callbacks::finish_callbacks;
use self::callbacks::report_task_result;
use self::callbacks::spawn_tool;
use self::conversions::cell_tool_kind;
use self::types::CellCommand;
pub(crate) use self::types::CellError;
pub(crate) use self::types::CellEventFuture;
pub(crate) use self::types::CellHandle;
pub(crate) use self::types::CellHost;
pub(crate) use self::types::CellState;
pub(crate) use self::types::CellToolCall;
pub(crate) use self::types::CompletionCommit;
use self::types::CompletionDelivery;
use self::types::ObservationDelivery;
use crate::TaskFailureHandler;
use crate::output::OutputCollector;
use crate::runtime::PendingRuntimeMode;
use crate::runtime::RuntimeCommand;
use crate::runtime::RuntimeControlCommand;
use crate::runtime::RuntimeEvent;
use crate::runtime::RuntimeEventReceiver;
use crate::runtime::runtime_event_channel;
use crate::runtime::spawn_runtime;
use crate::session_runtime::CellEvent;
use crate::session_runtime::CreateCellRequest as CellRequest;
use crate::session_runtime::Observation;
use crate::session_runtime::ObserveMode;
use crate::session_runtime::ToolName as CellToolName;

pub(crate) struct CellActor;

impl CellActor {
    pub(crate) fn prepare<H: CellHost>(
        request: CellRequest,
        stored_values: HashMap<String, Arc<JsonValue>>,
        host: Arc<H>,
        initial_observation: Observation,
        cell_state: Arc<CellState>,
        task_failure_handler: Option<TaskFailureHandler>,
    ) -> Result<
        (
            CellHandle,
            CellEventFuture,
            impl Future<Output = ()> + Send + 'static,
        ),
        String,
    > {
        let (event_tx, event_rx) = runtime_event_channel(request.output_truncation);
        let output = OutputCollector::new(request.output_truncation);
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let (initial_response_tx, initial_response_rx) = oneshot::channel();
        let recovery_candidate = codex_code_mode_protocol::is_recovery_candidate(&request.source);
        let (runtime_tx, runtime_control_tx, runtime_terminate_handle) = spawn_runtime(
            stored_values,
            request,
            event_tx,
            PendingRuntimeMode::PauseUntilResumed,
            task_failure_handler.clone(),
        )?;
        let handle = CellHandle::new(command_tx, Arc::clone(&cell_state));
        let task = run_cell(
            host,
            CellContext {
                runtime_tx,
                runtime_control_tx,
                runtime_terminate_handle,
                recovery_candidate,
                cell_state,
                output,
            },
            event_rx,
            command_rx,
            Observer {
                observation: initial_observation,
                response_tx: initial_response_tx,
            },
            task_failure_handler,
        );
        let initial_response =
            Box::pin(async move { initial_response_rx.await.unwrap_or(Err(CellError::Closed)) });
        Ok((handle, initial_response, task))
    }
}

struct CellContext {
    runtime_tx: std::sync::mpsc::Sender<RuntimeCommand>,
    runtime_control_tx: std::sync::mpsc::Sender<RuntimeControlCommand>,
    runtime_terminate_handle: v8::IsolateHandle,
    recovery_candidate: bool,
    cell_state: Arc<CellState>,
    output: OutputCollector,
}

const COMMAND_OBSERVATION_MAX: std::time::Duration = std::time::Duration::from_secs(330);

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeadlinePolicy {
    Ordinary,
    Paused,
    TimedWait,
    CommandWait,
    Shell,
}

impl DeadlinePolicy {
    fn is_wait(self) -> bool {
        matches!(self, Self::TimedWait | Self::CommandWait)
    }

    fn has_shell_cap(self) -> bool {
        matches!(self, Self::CommandWait | Self::Shell)
    }

    fn for_call(name: &codex_protocol::ToolName, pauses: bool, input: Option<&JsonValue>) -> Self {
        match (pauses, name.is_default_namespace(), name.name.as_str()) {
            (false, _, _) => Self::Ordinary,
            (true, true, "wait_for")
                if input.is_some_and(|args| !args["after"].is_null() || !args["at"].is_null()) =>
            {
                Self::TimedWait
            }
            (true, true, "wait_for") => Self::CommandWait,
            (true, true, "exec_command") => Self::Shell,
            (true, _, _) => Self::Paused,
        }
    }
}

struct Observer {
    observation: Observation,
    response_tx: oneshot::Sender<Result<CellEvent, CellError>>,
}

impl Observer {
    fn report_liveness(&self, paused: bool) {
        if let Some(report) = &self.observation.liveness
            && !self.response_tx.is_closed()
        {
            report(paused);
        }
    }
}

async fn run_cell<H: CellHost>(
    host: Arc<H>,
    context: CellContext,
    mut event_rx: RuntimeEventReceiver,
    command_rx: mpsc::UnboundedReceiver<CellCommand>,
    initial_observer: Observer,
    task_failure_handler: Option<TaskFailureHandler>,
) {
    let CellContext {
        runtime_tx,
        runtime_control_tx,
        runtime_terminate_handle,
        recovery_candidate,
        cell_state,
        mut output,
    } = context;
    let cancellation_token = cell_state.cancellation_token();
    let callback_cancellation_token = cancellation_token.child_token();
    let mut pending_tool_call_ids = Vec::new();
    let mut pending_frontier_ready = false;
    let mut yield_signal = Some(initial_observer.observation.yield_signal.clone());
    let mut observer = Some(initial_observer);
    let mut termination = false;
    let mut runtime_closed = false;
    let mut has_fs_mutations = false;
    let mut started = false;
    let mut has_side_effect = false;
    let mut runtime_paused = false;
    let mut deadline_pausing_tasks = HashMap::<_, DeadlinePolicy>::new();
    let mut wait_returned = false;
    let mut steer_deadline = None;
    // Scoped to the observer, not to individual callbacks or transport pulses.
    let mut shell_deadline: Option<std::pin::Pin<Box<tokio::time::Sleep>>> = None;
    let mut runtime_failure_reported = false;
    let mut yield_timer: Option<std::pin::Pin<Box<tokio::time::Sleep>>> = None;
    let mut tool_tasks = JoinSet::new();
    let mut command_rx = Some(command_rx);
    // Only an active paused observation schedules pulses. Generating them on
    // this actor, not on the transport task, also detects a wedged cell.
    let mut pulse = None;
    const PULSE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);
    loop {
        if termination || observer.is_none() {
            shell_deadline = None;
        }
        let yield_deadline_elapsed = yield_timer
            .iter()
            .chain(&shell_deadline)
            .any(|timer| timer.deadline() <= tokio::time::Instant::now());
        tokio::select! {
            biased;
            _ = cancellation_token.cancelled(), if !termination => {
                termination = true;
                pulse = None;
                yield_timer = None;
                yield_signal = None;
                drop(command_rx.take());
                begin_termination(
                    &runtime_tx,
                    &runtime_control_tx,
                    &runtime_terminate_handle,
                    &cancellation_token,
                );
                if runtime_closed {
                    finish_callbacks(
                        &callback_cancellation_token,
                        &mut tool_tasks,
                        task_failure_handler.as_ref(),
                    ).await;
                    finish_termination(
                        &cell_state,
                        observer.take().map(|observer| observer.response_tx),
                        CellEvent::Terminated {
                            content_items: output.take(),
                        },
                    );
                    break;
                }
            }
            maybe_command = async {
                match command_rx.as_mut() {
                    Some(command_rx) => command_rx.recv().await,
                    None => std::future::pending::<Option<CellCommand>>().await,
                }
            } => {
                let Some(CellCommand::Observe { observation, response_tx }) = maybe_command else {
                    cancellation_token.cancel();
                    continue;
                };
                let mode = observation.mode;
                if response_tx.is_closed() {
                    continue;
                }
                let response_tx = match cell_state.route_observation(response_tx) {
                    ObservationDelivery::Running(response_tx) => response_tx,
                    ObservationDelivery::Delivered => break,
                    ObservationDelivery::Buffered | ObservationDelivery::Closed => continue,
                };
                if observer
                    .as_ref()
                    .is_some_and(|observer| observer.response_tx.is_closed())
                {
                    observer = None;
                    pulse = None;
                    yield_timer = None;
                    yield_signal = None;
                }
                if observer.is_some() || termination {
                    let _ = response_tx.send(Err(CellError::Busy));
                    continue;
                }
                if matches!(mode, ObserveMode::PendingFrontier) && pending_frontier_ready {
                    pending_frontier_ready =
                        !send_pending(&mut output, response_tx, &mut pending_tool_call_ids);
                    continue;
                }
                steer_deadline = None;
                yield_signal = Some(observation.yield_signal.clone());
                observer = Some(Observer { observation, response_tx });
                shell_deadline = (matches!(mode, ObserveMode::YieldAfter(_))
                    && deadline_pausing_tasks.values().any(|policy| policy.has_shell_cap()))
                    .then(|| Box::pin(tokio::time::sleep(COMMAND_OBSERVATION_MAX)));
                if deadline_pausing_tasks.is_empty() {
                    yield_timer = observer.as_ref().and_then(observer_timer);
                } else if let Some(observer) = observer.as_ref().filter(|o| o.observation.liveness.is_some()) {
                    observer.report_liveness(/*paused*/ true);
                    pulse = Some(tokio::time::Instant::now() + PULSE_INTERVAL);
                }
                if runtime_paused && matches!(mode, ObserveMode::YieldAfter(_)) {
                    pending_frontier_ready = false;
                    pending_tool_call_ids.clear();
                }
                resume_for_observation(
                    mode,
                    &mut runtime_paused,
                    &runtime_tx,
                    &runtime_control_tx,
                );
            }
            _ = async {
                tokio::select! {
                    _ = async {
                        if let Some(timer) = shell_deadline.as_mut() {
                            timer.await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {}
                    _ = async {
                        if let Some(yield_timer) = yield_timer.as_mut() {
                            yield_timer.await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {}
                    _ = async {
                        if let Some(yield_signal) = yield_signal.as_ref() {
                            yield_signal.cancelled().await;
                            // A steer also wakes wait_for. Let its callback and JS
                            // continuation return the result rather than racing them
                            // with an empty yield. A wedged cell still yields promptly.
                            if wait_returned || deadline_pausing_tasks.values().any(|p| p.is_wait()) {
                                let deadline = *steer_deadline.get_or_insert_with(||
                                    tokio::time::Instant::now() + crate::service::YIELD_GRACE_PERIOD
                                );
                                tokio::time::sleep_until(deadline).await;
                            }
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {}
                }
            } => {
                yield_timer = None;
                yield_signal = None;
                pulse = None;
                if let Some(observer) = observer.take() {
                    send_yield(&mut output, observer.response_tx);
                }
            }
            task_result = tool_tasks.join_next_with_id(), if !tool_tasks.is_empty() => {
                if let Some(result) = task_result {
                    let id = match &result {
                        Ok((id, ())) => *id,
                        Err(error) => error.id(),
                    };
                    let finished = deadline_pausing_tasks.remove(&id);
                    wait_returned |= finished.is_some_and(DeadlinePolicy::is_wait);
                    if shell_deadline.is_some()
                        && finished.is_some_and(DeadlinePolicy::has_shell_cap)
                        && deadline_pausing_tasks.values().any(|p| *p == DeadlinePolicy::TimedWait)
                        && !deadline_pausing_tasks.values().any(|p| p.has_shell_cap())
                    {
                        shell_deadline = None;
                    }
                    if finished.is_some()
                        && deadline_pausing_tasks.is_empty()
                        && !termination
                    {
                        yield_timer = observer.as_ref().and_then(observer_timer);
                        if pulse.take().is_some()
                            && let Some(observer) = &observer
                        {
                            observer.report_liveness(/*paused*/ false);
                        }
                    }
                    report_task_result(
                        Some(result.map(|(_, ())| ())),
                        "tool",
                        task_failure_handler.as_ref(),
                    );
                }
            }
            _ = async {
                match pulse {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some(observer) = observer.as_ref().filter(|o| !o.response_tx.is_closed()) {
                    observer.report_liveness(/*paused*/ true);
                    pulse = Some(tokio::time::Instant::now() + PULSE_INTERVAL);
                } else {
                    pulse = None;
                }
            }
            maybe_event = async {
                if runtime_closed {
                    std::future::pending().await
                } else {
                    event_rx.recv().await
                }
            }, if !yield_deadline_elapsed => {
                let Some(event) = maybe_event else {
                    runtime_closed = true;
                    yield_timer = None;
                    yield_signal = None;
                    if termination || cancellation_token.is_cancelled() {
                        finish_callbacks(
                            &callback_cancellation_token,
                            &mut tool_tasks,
                            task_failure_handler.as_ref(),
                        ).await;
                        finish_termination(
                            &cell_state,
                            observer.take().map(|observer| observer.response_tx),
                            CellEvent::Terminated {
                                content_items: output.take(),
                            },
                        );
                        break;
                    }
                    if !runtime_failure_reported
                        && let Some(task_failure_handler) = &task_failure_handler
                    {
                        runtime_failure_reported = true;
                        task_failure_handler(
                            "code-mode V8 runtime thread ended unexpectedly".to_string(),
                        );
                    }
                    finish_callbacks(
                        &callback_cancellation_token,
                        &mut tool_tasks,
                        task_failure_handler.as_ref(),
                    )
                    .await;
                    host
                        .commit_completion(
                            HashMap::new(),
                            || {
                                take_completed_event(&mut output, None, Some(
                                    "exec runtime ended unexpectedly".to_string(),
                                ), /*can_recover*/ false)
                            },
                            Arc::clone(&cell_state),
                        )
                        .await;
                    match cell_state.deliver_completion(
                        observer.take().map(|observer| observer.response_tx),
                    ) {
                        CompletionDelivery::Delivered => break,
                        CompletionDelivery::Buffered => {}
                        CompletionDelivery::Rejected(response_tx) => {
                            finish_termination(
                                &cell_state,
                                response_tx,
                                CellEvent::Terminated {
                                    content_items: output.take(),
                                },
                            );
                            break;
                        }
                    }
                    continue;
                };
                match event {
                    // Keep the observer attached until termination has drained the output.
                    RuntimeEvent::Started | RuntimeEvent::Pending if termination => {}
                    RuntimeEvent::Started => {
                        started = true;
                        yield_timer = observer.as_ref().and_then(observer_timer);
                    }
                    RuntimeEvent::Pending => {
                        runtime_paused = true;
                        if let Some(observer) = observer.take_if(|observer| {
                            matches!(observer.observation.mode, ObserveMode::PendingFrontier)
                        }) {
                            yield_timer = None;
                            yield_signal = None;
                            pending_frontier_ready =
                                !send_pending(&mut output, observer.response_tx, &mut pending_tool_call_ids);
                        } else {
                            pending_tool_call_ids.clear();
                            let _ = runtime_control_tx.send(RuntimeControlCommand::Continue);
                            runtime_paused = false;
                        }
                    }
                    RuntimeEvent::ContentItem(item) => {
                        output.push(item);
                    }
                    RuntimeEvent::FigureUsage(usage) => {
                        output.record_figure_usage(usage);
                    }
                    RuntimeEvent::ToolCall { id, name, kind, input, pauses_cell_deadline } => {
                        // Count dispatch, not success: an unawaited or failed call can still mutate.
                        if name.namespace.as_deref() == Some("__mekugi_fs") && name.name == "call" {
                            has_fs_mutations |= !matches!(
                                input.as_ref().and_then(|v| v["op"].as_str()),
                                Some("readFile" | "recordUnchanged")
                            );
                            has_side_effect |= has_fs_mutations;
                        } else {
                            // External and unknown tools have no proven replay guarantee.
                            has_side_effect |= !name.is_default_namespace()
                                || !matches!(name.name.as_str(), "get_context_remaining" | "view_image");
                        }
                        pending_tool_call_ids.push(id.clone());
                        wait_returned = false;
                        let policy = DeadlinePolicy::for_call(&name, pauses_cell_deadline, input.as_ref());
                        let task = spawn_tool(
                            &mut tool_tasks,
                            Arc::clone(&host),
                            CellToolCall {
                                id,
                                name: CellToolName {
                                    name: name.name,
                                    namespace: name.namespace,
                                },
                                kind: cell_tool_kind(kind),
                                input,
                            },
                            runtime_tx.clone(),
                            callback_cancellation_token.child_token(),
                            task_failure_handler.clone(),
                        );
                        if policy != DeadlinePolicy::Ordinary {
                            // Retain a preceding launch's cap across ordinary waits,
                            // but not when only explicit timers remain.
                            if policy == DeadlinePolicy::TimedWait
                                && shell_deadline.is_some()
                                && !deadline_pausing_tasks.values().any(|p| p.has_shell_cap())
                            {
                                shell_deadline = None;
                            }
                            deadline_pausing_tasks.insert(task.id(), policy);
                            if policy.has_shell_cap() && observer.as_ref().is_some_and(|o| matches!(o.observation.mode, ObserveMode::YieldAfter(_))) {
                                shell_deadline.get_or_insert_with(|| Box::pin(tokio::time::sleep(COMMAND_OBSERVATION_MAX)));
                            }
                            yield_timer = None;
                            if !termination && pulse.is_none()
                                && let Some(observer) = observer.as_ref().filter(|o| o.observation.liveness.is_some())
                            {
                                observer.report_liveness(/*paused*/ true);
                                pulse = Some(tokio::time::Instant::now() + PULSE_INTERVAL);
                            }
                        }
                    }
                    RuntimeEvent::Result { stored_value_writes, error_text, fs_disposition, requested_cwd } => {
                        runtime_closed = true;
                        yield_timer = None;
                        yield_signal = None;
                        if termination || cancellation_token.is_cancelled() {
                            finish_callbacks(
                                &callback_cancellation_token,
                                &mut tool_tasks,
                                task_failure_handler.as_ref(),
                            ).await;
                            finish_termination(
                                &cell_state,
                                observer.take().map(|observer| observer.response_tx),
                                CellEvent::Terminated {
                                    content_items: output.take(),
                                },
                            );
                            break;
                        }
                        finish_callbacks(
                            &callback_cancellation_token,
                            &mut tool_tasks,
                            task_failure_handler.as_ref(),
                        )
                        .await;
                        let can_recover = recovery_candidate && started && error_text.is_some()
                            && !has_side_effect && stored_value_writes.is_empty();
                        let completion = host
                            .commit_completion(
                                stored_value_writes,
                                || take_completed_event(&mut output, requested_cwd, error_text, can_recover),
                                Arc::clone(&cell_state),
                            )
                            .await;
                        if has_fs_mutations && completion == CompletionCommit::Committed {
                            host.fs_completed(fs_disposition);
                        }
                        match cell_state.deliver_completion(
                            observer.take().map(|observer| observer.response_tx),
                        ) {
                            CompletionDelivery::Delivered => break,
                            CompletionDelivery::Buffered => {}
                            CompletionDelivery::Rejected(response_tx) => {
                                finish_termination(
                                    &cell_state,
                                    response_tx,
                                    CellEvent::Terminated {
                                        content_items: output.take(),
                                    },
                                );
                                break;
                            }
                        }
                    }
                    RuntimeEvent::ThreadPanicked => {
                        runtime_failure_reported = true;
                    }
                }
            }
        }
    }
    // Reject requests that arrive while asynchronous terminal cleanup runs.
    cell_state.tombstone();
    drop(command_rx.take());
    begin_termination(
        &runtime_tx,
        &runtime_control_tx,
        &runtime_terminate_handle,
        &cancellation_token,
    );
    finish_callbacks(
        &callback_cancellation_token,
        &mut tool_tasks,
        task_failure_handler.as_ref(),
    )
    .await;
    host.closed().await;
}

/// Construct completion only after the terminal outcome is settled.
pub(crate) fn take_completed_event(
    output: &mut OutputCollector,
    requested_cwd: Option<String>,
    error_text: Option<String>,
    can_recover: bool,
) -> CellEvent {
    let error_text = error_text.map(|error_text| output.collect_error(error_text));
    CellEvent::Completed {
        content_items: output.take(),
        error_text,
        requested_cwd,
        can_recover,
        result_buffered_for: std::time::Duration::ZERO,
    }
}

fn send_cell_event(
    response_tx: oneshot::Sender<Result<CellEvent, CellError>>,
    event: CellEvent,
) -> Result<(), CellEvent> {
    match response_tx.send(Ok(event)) {
        Ok(()) => Ok(()),
        Err(Ok(event)) => Err(event),
        Err(Err(error)) => panic!("cell event delivery returned an actor error: {error:?}"),
    }
}

fn send_yield(
    output: &mut OutputCollector,
    response_tx: oneshot::Sender<Result<CellEvent, CellError>>,
) {
    output.try_deliver(|content_items| {
        send_cell_event(response_tx, CellEvent::Yielded { content_items }).map_err(|event| {
            let CellEvent::Yielded { content_items } = event else {
                unreachable!("yield delivery returned a different event");
            };
            content_items
        })
    });
}

fn send_pending(
    output: &mut OutputCollector,
    response_tx: oneshot::Sender<Result<CellEvent, CellError>>,
    pending_tool_call_ids: &mut Vec<String>,
) -> bool {
    output.try_deliver(|content_items| {
        let pending = CellEvent::Pending {
            content_items,
            pending_tool_call_ids: std::mem::take(pending_tool_call_ids),
        };
        send_cell_event(response_tx, pending).map_err(|event| {
            let CellEvent::Pending {
                content_items,
                pending_tool_call_ids: returned_ids,
            } = event
            else {
                unreachable!("pending delivery returned a different event");
            };
            *pending_tool_call_ids = returned_ids;
            content_items
        })
    })
}

fn finish_termination(
    cell_state: &CellState,
    observer_tx: Option<oneshot::Sender<Result<CellEvent, CellError>>>,
    event: CellEvent,
) {
    if let Some(event) = cell_state.finish_termination(event)
        && let Some(observer_tx) = observer_tx
    {
        let _ = observer_tx.send(Ok(event));
    }
}

fn observer_timer(observer: &Observer) -> Option<std::pin::Pin<Box<tokio::time::Sleep>>> {
    match observer.observation.mode {
        ObserveMode::YieldAfter(duration) => Some(Box::pin(tokio::time::sleep(duration))),
        ObserveMode::PendingFrontier => None,
    }
}

fn resume_for_observation(
    mode: ObserveMode,
    runtime_paused: &mut bool,
    runtime_tx: &std::sync::mpsc::Sender<RuntimeCommand>,
    runtime_control_tx: &std::sync::mpsc::Sender<RuntimeControlCommand>,
) {
    if *runtime_paused {
        let control = match mode {
            ObserveMode::YieldAfter(_) => RuntimeControlCommand::Continue,
            ObserveMode::PendingFrontier => RuntimeControlCommand::Resume,
        };
        let _ = runtime_control_tx.send(control);
        *runtime_paused = false;
    } else if matches!(mode, ObserveMode::PendingFrontier) {
        let _ = runtime_tx.send(RuntimeCommand::ObservePendingFrontier);
    }
}

fn begin_termination(
    runtime_tx: &std::sync::mpsc::Sender<RuntimeCommand>,
    runtime_control_tx: &std::sync::mpsc::Sender<RuntimeControlCommand>,
    runtime_terminate_handle: &v8::IsolateHandle,
    cancellation_token: &CancellationToken,
) {
    cancellation_token.cancel();
    let _ = runtime_tx.send(RuntimeCommand::Terminate);
    let _ = runtime_control_tx.send(RuntimeControlCommand::Terminate);
    let _ = runtime_terminate_handle.terminate_execution();
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

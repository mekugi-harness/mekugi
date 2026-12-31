mod audio;
mod callbacks;
mod event_channel;
mod globals;
mod json_equality;
mod mcp_result;
mod module_loader;
mod replay;
mod shell_result;
mod value;

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::panic::catch_unwind;
use std::sync::Arc;
use std::sync::mpsc as std_mpsc;
use std::thread;

use crate::TaskFailureHandler;
use crate::ToolPreload;
use crate::session_runtime::CreateCellRequest;
use crate::session_runtime::OutputItem;
use crate::session_runtime::ToolCatalog;
use crate::v8_init::ensure_v8_initialized;
use codex_code_mode_protocol::CodeModeToolKind;
use codex_code_mode_protocol::CodeModeToolResult;
use codex_protocol::ToolName;
pub(crate) use event_channel::RuntimeEventReceiver;
pub(crate) use event_channel::RuntimeEventSender;
pub(crate) use event_channel::runtime_event_channel;
pub use replay::replay_source;
use serde_json::Value as JsonValue;

const MAX_DEFERRED_ERRORS: usize = 50;

#[derive(Debug)]
pub(crate) enum RuntimeCommand {
    ToolResponse {
        id: String,
        result: CodeModeToolResult,
    },
    ToolError {
        id: String,
        error_text: String,
    },
    ObservePendingFrontier,
    Terminate,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PendingRuntimeMode {
    #[cfg(test)]
    Continue,
    PauseUntilResumed,
}

#[derive(Debug)]
pub(crate) enum RuntimeControlCommand {
    Continue,
    Resume,
    Terminate,
}

#[derive(Debug)]
pub(crate) enum RuntimeEvent {
    Started,
    Pending,
    ContentItem(OutputItem),
    FigureUsage(codex_code_mode_protocol::CodeModeFigureUsage),
    ToolCall {
        id: String,
        name: ToolName,
        kind: CodeModeToolKind,
        input: Option<JsonValue>,
        pauses_cell_deadline: bool,
    },
    Result {
        requested_cwd: Option<String>,
        fs_disposition: codex_code_mode_protocol::FsDisposition,
        stored_value_writes: HashMap<String, Arc<JsonValue>>,
        error_text: Option<String>,
    },
    ThreadPanicked,
}

pub(crate) fn spawn_runtime(
    stored_values: HashMap<String, Arc<JsonValue>>,
    request: CreateCellRequest,
    event_tx: impl Into<RuntimeEventSender>,
    pending_mode: PendingRuntimeMode,
    task_failure_handler: Option<TaskFailureHandler>,
) -> Result<
    (
        std_mpsc::Sender<RuntimeCommand>,
        std_mpsc::Sender<RuntimeControlCommand>,
        v8::IsolateHandle,
    ),
    String,
> {
    let event_tx = event_tx.into();
    ensure_v8_initialized()?;

    let (command_tx, command_rx) = std_mpsc::channel();
    let (control_tx, control_rx) = std_mpsc::channel();
    let (isolate_handle_tx, isolate_handle_rx) = std_mpsc::sync_channel(1);
    let config = RuntimeConfig {
        report_helpers: request.report_helpers,
        enabled_tools: request.enabled_tools,
        tool_preloads: request.tool_preloads,
        source: request.source,
        stored_values,
        fs_pauses_cell_deadline: request.fs_pauses_cell_deadline,
    };

    let runtime_handle = tokio::runtime::Handle::current();
    spawn_supervised_runtime_thread(event_tx.clone(), task_failure_handler, move || {
        let _runtime_guard = runtime_handle.enter();
        run_runtime(
            config,
            event_tx,
            command_rx,
            control_rx,
            pending_mode,
            isolate_handle_tx,
        );
    });

    let isolate_handle = isolate_handle_rx
        .recv()
        .map_err(|_| "failed to initialize code mode runtime".to_string())?;
    Ok((command_tx, control_tx, isolate_handle))
}

fn spawn_supervised_runtime_thread(
    event_tx: impl Into<RuntimeEventSender>,
    task_failure_handler: Option<TaskFailureHandler>,
    runtime: impl FnOnce() + Send + 'static,
) {
    let event_tx = event_tx.into();
    thread::spawn(move || {
        if catch_unwind(AssertUnwindSafe(runtime)).is_err() {
            if let Some(task_failure_handler) = task_failure_handler {
                task_failure_handler("code-mode V8 runtime thread panicked".to_string());
            }
            let _ = event_tx.blocking_send(RuntimeEvent::ThreadPanicked);
        }
    });
}

#[derive(Clone)]
struct RuntimeConfig {
    report_helpers: bool,
    enabled_tools: ToolCatalog,
    tool_preloads: &'static [ToolPreload],
    source: String,
    stored_values: HashMap<String, Arc<JsonValue>>,
    fs_pauses_cell_deadline: bool,
}

pub(super) struct RuntimeState {
    event_tx: RuntimeEventSender,
    pending_tool_calls: HashMap<String, v8::Global<v8::PromiseResolver>>,
    stored_values: HashMap<String, Arc<JsonValue>>,
    stored_value_writes: HashMap<String, Arc<JsonValue>>,
    enabled_tools: ToolCatalog,
    fs_pauses_cell_deadline: bool,
    next_tool_call_id: u64,
    next_command_id: u64,
    requested_cwd: Option<String>,
    exit_requested: bool,
    deferred_errors: Vec<String>,
    omitted_deferred_errors: usize,
}

impl RuntimeState {
    pub(super) fn record_deferred_error(&mut self, message: String) {
        if self.deferred_errors.len() < MAX_DEFERRED_ERRORS {
            self.deferred_errors.push(message);
        } else {
            self.omitted_deferred_errors = self.omitted_deferred_errors.saturating_add(1);
        }
    }

    fn take_deferred_error_text(&mut self) -> Option<String> {
        if self.deferred_errors.is_empty() {
            return None;
        }
        let mut lines = std::mem::take(&mut self.deferred_errors);
        if self.omitted_deferred_errors > 0 {
            let omitted = std::mem::take(&mut self.omitted_deferred_errors);
            lines.push(format!("... (+{omitted} more replaceText errors)"));
        }
        Some(lines.join("\n"))
    }
}

pub(super) enum CompletionState {
    Pending,
    Completed { error_text: Option<String> },
}

fn run_runtime(
    config: RuntimeConfig,
    event_tx: RuntimeEventSender,
    command_rx: std_mpsc::Receiver<RuntimeCommand>,
    control_rx: std_mpsc::Receiver<RuntimeControlCommand>,
    pending_mode: PendingRuntimeMode,
    isolate_handle_tx: std_mpsc::SyncSender<v8::IsolateHandle>,
) {
    let isolate = &mut v8::Isolate::new(v8::CreateParams::default());
    let isolate_handle = isolate.thread_safe_handle();
    if isolate_handle_tx.send(isolate_handle).is_err() {
        return;
    }
    isolate.set_host_import_module_dynamically_callback(module_loader::dynamic_import_callback);

    v8::scope!(let scope, isolate);
    let context = v8::Context::new(scope, Default::default());
    let scope = &mut v8::ContextScope::new(scope, context);

    scope.set_slot(RuntimeState {
        event_tx: event_tx.clone(),
        pending_tool_calls: HashMap::new(),
        stored_values: config.stored_values,
        stored_value_writes: HashMap::new(),
        enabled_tools: config.enabled_tools,
        fs_pauses_cell_deadline: config.fs_pauses_cell_deadline,
        next_tool_call_id: 1,
        next_command_id: 1,
        requested_cwd: None,
        exit_requested: false,
        deferred_errors: Vec::new(),
        omitted_deferred_errors: 0,
    });

    if let Err(error_text) =
        globals::install_globals(scope, config.tool_preloads, config.report_helpers)
    {
        send_result(
            &event_tx,
            HashMap::new(),
            Some(error_text),
            None,
            codex_code_mode_protocol::FsDisposition::Rollback,
        );
        return;
    }

    if config.report_helpers {
        scope.set_slot(HelperCounts::default());
    }
    let _ = event_tx.blocking_send(RuntimeEvent::Started);

    let pending_promise = match module_loader::evaluate_main_module(scope, &config.source) {
        Ok(pending_promise) => pending_promise,
        Err(error_text) => {
            send_scope_result(scope, &event_tx, Some(error_text));
            return;
        }
    };

    match module_loader::completion_state(scope, pending_promise.as_ref()) {
        CompletionState::Completed { error_text } => {
            send_scope_result(scope, &event_tx, error_text);
            return;
        }
        CompletionState::Pending => flush_helpers(scope, &event_tx),
    }

    let mut pending_promise = pending_promise;
    while let Some(command) =
        next_runtime_command(&event_tx, &command_rx, &control_rx, pending_mode)
    {
        match command {
            RuntimeCommand::Terminate => break,
            RuntimeCommand::ToolResponse { id, result } => {
                if let Err(error_text) =
                    module_loader::resolve_tool_response(scope, &id, Ok(result))
                {
                    send_scope_result(scope, &event_tx, Some(error_text));
                    return;
                }
            }
            RuntimeCommand::ToolError { id, error_text } => {
                if let Err(runtime_error) =
                    module_loader::resolve_tool_response(scope, &id, Err(error_text))
                {
                    send_scope_result(scope, &event_tx, Some(runtime_error));
                    return;
                }
            }
            RuntimeCommand::ObservePendingFrontier => {}
        }

        scope.perform_microtask_checkpoint();
        match module_loader::completion_state(scope, pending_promise.as_ref()) {
            CompletionState::Completed { error_text } => {
                send_scope_result(scope, &event_tx, error_text);
                return;
            }
            CompletionState::Pending => flush_helpers(scope, &event_tx),
        }

        if let Some(promise) = pending_promise.as_ref() {
            let promise = v8::Local::new(scope, promise);
            if promise.state() != v8::PromiseState::Pending {
                pending_promise = None;
            }
        }
    }
}

fn next_runtime_command(
    event_tx: &RuntimeEventSender,
    command_rx: &std_mpsc::Receiver<RuntimeCommand>,
    control_rx: &std_mpsc::Receiver<RuntimeControlCommand>,
    pending_mode: PendingRuntimeMode,
) -> Option<RuntimeCommand> {
    loop {
        match command_rx.try_recv() {
            Ok(command) => return Some(command),
            Err(std_mpsc::TryRecvError::Disconnected) => return None,
            Err(std_mpsc::TryRecvError::Empty) => {}
        }

        let _ = event_tx.blocking_send(RuntimeEvent::Pending);
        let command = match pending_mode {
            #[cfg(test)]
            PendingRuntimeMode::Continue => command_rx.recv().ok(),
            PendingRuntimeMode::PauseUntilResumed => match control_rx.recv().ok()? {
                RuntimeControlCommand::Continue => command_rx.recv().ok(),
                RuntimeControlCommand::Resume => continue,
                RuntimeControlCommand::Terminate => Some(RuntimeCommand::Terminate),
            },
        };
        return command;
    }
}

// Only the executing isolate has this slot. Previews and preload installation
// do not count. Batch synchronous loops instead of queueing per invocation.
#[derive(Default)]
struct HelperCounts(std::collections::BTreeMap<String, u64>);

fn flush_helpers(scope: &mut v8::PinScope<'_, '_>, event_tx: &RuntimeEventSender) {
    if let Some(counts) = scope.get_slot_mut::<HelperCounts>()
        && !counts.0.is_empty()
    {
        let invocations = std::mem::take(&mut counts.0);
        let _ = event_tx.blocking_send(RuntimeEvent::FigureUsage(
            codex_code_mode_protocol::CodeModeFigureUsage {
                invocations,
                ..Default::default()
            },
        ));
    }
}

fn send_scope_result(
    scope: &mut v8::PinScope<'_, '_>,
    event_tx: &RuntimeEventSender,
    error_text: Option<String>,
) {
    flush_helpers(scope, event_tx);
    // Error rendering can itself run JS getters, including exit(). Capture
    // the result only after every call into the exiting isolate has returned.
    let (stored_value_writes, exit_requested, deferred_error) =
        match scope.get_slot_mut::<RuntimeState>() {
            Some(state) => (
                state.stored_value_writes.clone(),
                state.exit_requested,
                state.take_deferred_error_text(),
            ),
            None => (HashMap::new(), false, None),
        };
    let thrown_error = error_text.filter(|_| !exit_requested);
    let fs_disposition = if thrown_error.is_some() {
        codex_code_mode_protocol::FsDisposition::Rollback
    } else {
        codex_code_mode_protocol::FsDisposition::Commit
    };
    let combined_error = match (deferred_error, thrown_error) {
        (Some(deferred), Some(thrown)) => Some(format!("{deferred}\n{thrown}")),
        (Some(deferred), None) => Some(deferred),
        (None, Some(thrown)) => Some(thrown),
        (None, None) => None,
    };
    send_result(
        event_tx,
        stored_value_writes,
        combined_error,
        scope
            .get_slot_mut::<RuntimeState>()
            .and_then(|s| s.requested_cwd.take()),
        fs_disposition,
    );
}

fn send_result(
    event_tx: &RuntimeEventSender,
    stored_value_writes: HashMap<String, Arc<JsonValue>>,
    error_text: Option<String>,
    requested_cwd: Option<String>,
    fs_disposition: codex_code_mode_protocol::FsDisposition,
) {
    let _ = event_tx.blocking_send(RuntimeEvent::Result {
        requested_cwd: requested_cwd.filter(|_| error_text.is_none()),
        fs_disposition,
        stored_value_writes,
        error_text,
    });
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::Duration;

    use pretty_assertions::assert_eq;
    use tokio::sync::mpsc;

    use super::CreateCellRequest;
    use super::PendingRuntimeMode;
    use super::RuntimeEvent;
    use super::spawn_runtime;
    use super::spawn_supervised_runtime_thread;

    fn execute_request(source: &str) -> CreateCellRequest {
        CreateCellRequest {
            enabled_tools: Default::default(),
            tool_preloads: &[],
            report_helpers: false,
            source: source.to_string(),
            output_truncation: codex_code_mode_protocol::CodeModeOutputTruncation::Client,
            fs_pauses_cell_deadline: true,
        }
    }

    #[test]
    fn linked_v8_has_sandbox_enabled() {
        unsafe extern "C" {
            fn v8__V8__IsSandboxEnabled() -> bool;
        }

        // `rusty_v8` exposes this symbol for verifying linked sandbox support.
        assert!(
            unsafe { v8__V8__IsSandboxEnabled() },
            "code mode must link against sandbox-enabled V8"
        );
    }

    #[tokio::test]
    async fn runtime_thread_panic_before_initialization_is_reported_directly() {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        drop(event_rx);
        let (failure_tx, mut failure_rx) = mpsc::unbounded_channel();
        spawn_supervised_runtime_thread(
            event_tx,
            Some(std::sync::Arc::new(move |reason| {
                let _ = failure_tx.send(reason);
            })),
            || panic!("runtime thread panic probe"),
        );

        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), failure_rx.recv())
                .await
                .expect("runtime failure timeout")
                .expect("runtime failure"),
            "code-mode V8 runtime thread panicked"
        );
    }

    #[tokio::test]
    async fn runtime_thread_panic_is_forwarded_without_owner_supervision() {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        spawn_supervised_runtime_thread(
            event_tx,
            /*task_failure_handler*/ None,
            || panic!("runtime thread panic probe"),
        );

        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
                .await
                .expect("runtime panic event timeout"),
            Some(RuntimeEvent::ThreadPanicked)
        ));
    }

    #[tokio::test]
    async fn terminate_execution_stops_javascript() {
        for source in [
            r#"text("started"); while (true) {}"#,
            // The failed first read enters JSON fallback, whose TryCatch must preserve termination.
            r#"
let reads = 0;
const value = {
    get image_url() {
        if (++reads === 1) throw new Error("enter fallback");
        text("started");
        while (true) {}
    }
};
try { image(value); } catch {}
text("continued after cancellation");
"#,
        ] {
            let (event_tx, mut event_rx) = mpsc::unbounded_channel();
            let (_runtime_tx, _runtime_control_tx, runtime_terminate_handle) = spawn_runtime(
                HashMap::new(),
                execute_request(source),
                event_tx,
                PendingRuntimeMode::Continue,
                /*task_failure_handler*/ None,
            )
            .unwrap();

            let started_event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(started_event, RuntimeEvent::Started));

            // Started precedes evaluation; the notification proves the workload is running.
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
                    .await
                    .unwrap(),
                Some(RuntimeEvent::ContentItem(_))
            ));
            assert!(runtime_terminate_handle.terminate_execution());

            let result_event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
                .await
                .unwrap()
                .unwrap();
            let RuntimeEvent::Result { error_text, .. } = result_event else {
                panic!("expected runtime result after termination");
            };
            assert!(error_text.is_some());

            assert!(
                tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }
}

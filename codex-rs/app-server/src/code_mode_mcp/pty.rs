//! Bounded PTY and pipe process manager for nested `exec_command` / `write_stdin`
//! calls inside the built-in Code Mode MCP server.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;

use codex_tools::ToolSpec;
use codex_tools::code_mode_mcp_contract::mcp_shell_guidance;
use codex_tools::code_mode_mcp_contract::typed_tool;
use codex_tools::code_mode_mcp_contract::windows_shell_guidance;
use codex_utils_pty::ChildFds;
use codex_utils_pty::ProcessHandle;
use codex_utils_pty::TerminalSize;
use codex_utils_pty::combine_output_receivers;
use codex_utils_pty::spawn_pipe_process;
use codex_utils_pty::spawn_pipe_process_no_stdin;
use codex_utils_pty::spawn_pty_process;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use serde_json::json;
use tokio::sync::Mutex;
use tokio::sync::broadcast;
use tokio::sync::oneshot;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_CONCURRENT_SESSIONS: usize = 32;
const DEFAULT_YIELD_TIME_MS: u64 = 10_000;
const MAX_YIELD_TIME_MS: u64 = 300_000;

// ACP owns a PTY session, not a native turn. Its argv, stdin and polling
// contracts must describe these handlers rather than unified exec.
#[derive(Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
enum ExecArgs {
    Shell {
        cmd: String,
        shell: Option<String>,
        /// Defaults to true.
        login: Option<bool>,
        #[serde(flatten)]
        options: ExecOptions,
    },
    Program {
        /// Executable followed by arguments, without a shell.
        #[schemars(length(min = 1))]
        argv: Vec<String>,
        #[serde(flatten)]
        options: ExecOptions,
    },
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ExecOptions {
    workdir: Option<String>,
    env: Option<HashMap<String, String>>,
    /// Initial pipe input. Incompatible with tty.
    stdin: Option<String>,
    #[serde(default)]
    tty: bool,
    /// Return a session immediately.
    #[serde(default)]
    background: bool,
    /// Foreground limit (max 300000 ms). Terminate instead of yielding.
    timeout_ms: Option<u64>,
    /// Foreground wait (default 10000, max 300000 ms). With both limits
    /// set, terminate at yield_time_ms instead of timeout_ms.
    yield_time_ms: Option<u64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WaitArgs {
    #[schemars(length(min = 1))]
    session_ids: Vec<u64>,
    #[serde(default)]
    wait_mode: WaitMode,
    yield_time_ms: Option<u64>,
}

#[derive(Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum WaitMode {
    #[default]
    Any,
    All,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct StdinArgs {
    session_id: u64,
    #[serde(default)]
    chars: String,
    #[serde(default)]
    close_stdin: bool,
    yield_time_ms: Option<u64>,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
enum CommandOutput {
    Completed { output: String, exit_code: i32 },
    Running { output: String, session_id: u64 },
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum WaitResult {
    Completed {
        session_id: u64,
        output: String,
        exit_code: i32,
    },
}

#[derive(Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WaitOutput {
    results: Vec<WaitResult>,
}

pub(super) fn tool_specs() -> [ToolSpec; 3] {
    let mut exec = typed_tool::<ExecArgs, CommandOutput>(
        "exec_command",
        "Run a shell command or argv. Wait for a returned session_id with wait_command.",
    );
    if cfg!(windows) {
        exec.description.push_str("\n\n");
        exec.description.push_str(windows_shell_guidance());
    }
    if let Some(path) = std::env::var_os("PATH") {
        exec.description.push_str(&mcp_shell_guidance(&path));
    }
    [
        ToolSpec::Function(exec),
        ToolSpec::Function(typed_tool::<WaitArgs, WaitOutput>(
            "wait_command",
            "Collect finished sessions once. Rewait on IDs missing from results.",
        )),
        ToolSpec::Function(typed_tool::<StdinArgs, CommandOutput>(
            "write_stdin",
            "Send input to a PTY and collect recent output.",
        )),
    ]
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActiveProcessInfo {
    pub(crate) process_id: String,
    pub(crate) command: String,
    pub(crate) workdir: String,
}

struct RunningProcess {
    handle: ProcessHandle,
    output_rx: broadcast::Receiver<Vec<u8>>,
    exit_rx: Option<oneshot::Receiver<i32>>,
    exit_code: Option<i32>,
}

struct PtySessionsState {
    sessions: HashMap<u64, RunningProcess>,
    active_meta: HashMap<u64, ActiveProcessInfo>,
    active_cancels: HashMap<u64, CancellationToken>,
    in_flight: usize,
    shutting_down: bool,
}

struct CollectOutcome {
    output: String,
    exit_code: Option<i32>,
    cancelled: bool,
}

pub(crate) struct PtyManager {
    next_id: AtomicU64,
    state: Mutex<PtySessionsState>,
}

impl PtyManager {
    pub(crate) fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            state: Mutex::new(PtySessionsState {
                sessions: HashMap::new(),
                active_meta: HashMap::new(),
                active_cancels: HashMap::new(),
                in_flight: 0,
                shutting_down: false,
            }),
        }
    }

    pub(crate) async fn list_processes(&self) -> Vec<ActiveProcessInfo> {
        let mut guard = self.state.lock().await;
        // Opportunistically reap any yielded processes that have already exited.
        let mut finished = Vec::new();
        for (&sid, proc) in &mut guard.sessions {
            if let Some(rx) = proc.exit_rx.as_mut() {
                match rx.try_recv() {
                    Ok(code) => {
                        proc.exit_code = Some(code);
                        proc.exit_rx = None;
                        finished.push(sid);
                    }
                    Err(oneshot::error::TryRecvError::Closed) => {
                        proc.exit_code = Some(-1);
                        proc.exit_rx = None;
                        finished.push(sid);
                    }
                    Err(oneshot::error::TryRecvError::Empty) => {}
                }
            } else if proc.exit_code.is_some() {
                finished.push(sid);
            }
        }
        for sid in finished {
            guard.active_meta.remove(&sid);
            guard.active_cancels.remove(&sid);
        }
        let mut out: Vec<ActiveProcessInfo> = guard.active_meta.values().cloned().collect();
        out.sort_by(|a, b| a.process_id.cmp(&b.process_id));
        out
    }

    pub(crate) async fn stop_process(&self, session_id: u64) -> bool {
        let (removed_proc, cancel_tok) = {
            let mut guard = self.state.lock().await;
            let removed = guard.sessions.remove(&session_id);
            let cancel = guard.active_cancels.remove(&session_id);
            let had_meta = guard.active_meta.remove(&session_id).is_some();
            if removed.is_none() && cancel.is_none() && !had_meta {
                return false;
            }
            (removed, cancel)
        };
        if let Some(tok) = cancel_tok {
            tok.cancel();
        }
        if let Some(proc) = removed_proc {
            proc.handle.terminate();
        }
        true
    }

    pub(crate) async fn exec_command(
        &self,
        args: &Value,
        default_workdir: &Path,
        cancellation: CancellationToken,
    ) -> Result<Value, String> {
        let args = ExecArgs::deserialize(args)
            .map_err(|err| format!("exec_command requires cmd or argv and valid options: {err}"))?;
        let (display_command, program, program_args, options) = match args {
            ExecArgs::Shell {
                cmd,
                shell,
                login,
                options,
            } => {
                let shell = shell
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| std::env::var("SHELL").ok().filter(|s| !s.is_empty()))
                    .unwrap_or_else(|| "/bin/bash".to_string());
                let flag = if login.unwrap_or(true) { "-lc" } else { "-c" };
                (
                    cmd.trim().to_owned(),
                    shell,
                    vec![flag.to_string(), cmd],
                    options,
                )
            }
            ExecArgs::Program { mut argv, options } => {
                if argv.is_empty() {
                    return Err("argv must not be empty".to_string());
                }
                (argv.join(" "), argv.remove(0), argv, options)
            }
        };

        let workdir = match options.workdir.filter(|dir| !dir.is_empty()) {
            Some(path) => default_workdir.join(path),
            None => default_workdir.to_path_buf(),
        };
        let tty = options.tty;
        let stdin_text = options.stdin;
        if tty && stdin_text.is_some() {
            return Err("stdin cannot be combined with tty=true".to_string());
        }

        let background = options.background;
        let timeout_ms = options.timeout_ms;
        let yield_time_ms = if background {
            0
        } else {
            options
                .yield_time_ms
                .or(timeout_ms)
                .unwrap_or(DEFAULT_YIELD_TIME_MS)
                .min(MAX_YIELD_TIME_MS)
        };

        let mut env: HashMap<String, String> = std::env::vars().collect();
        env.remove("MEKUGI_CODE_MODE_MCP_TOKEN");
        if let Some(extra) = options.env {
            env.extend(extra);
        }

        {
            let mut guard = self.state.lock().await;
            if guard.shutting_down {
                return Err("session is shutting down".to_string());
            }
            if guard.sessions.len() + guard.in_flight >= MAX_CONCURRENT_SESSIONS {
                return Err(format!(
                    "too many concurrent shell sessions (limit {MAX_CONCURRENT_SESSIONS})"
                ));
            }
            guard.in_flight += 1;
        }

        let spawn_result = if tty {
            spawn_pty_process(
                &program,
                &program_args,
                &workdir,
                &env,
                &None,
                TerminalSize::default(),
                ChildFds::Inherited(&[]),
            )
            .await
            .map_err(|err| format!("spawn PTY process failed: {err}"))
        } else if stdin_text.is_some() {
            spawn_pipe_process(&program, &program_args, &workdir, &env, &None, &[])
                .await
                .map_err(|err| format!("spawn process failed: {err}"))
        } else {
            spawn_pipe_process_no_stdin(&program, &program_args, &workdir, &env, &None, &[])
                .await
                .map_err(|err| format!("spawn process failed: {err}"))
        };

        let spawned = match spawn_result {
            Ok(spawned) => spawned,
            Err(err) => {
                self.release_in_flight().await;
                return Err(err);
            }
        };

        if let Some(text) = stdin_text {
            let writer = spawned.session.writer_sender();
            let bytes = text.into_bytes();
            let send_cancelled = tokio::select! {
                _ = cancellation.cancelled() => true,
                _ = writer.send(bytes) => false,
            };
            if send_cancelled {
                spawned.session.terminate();
                self.release_in_flight().await;
                return Err("command cancelled".to_string());
            }
            spawned.session.close_stdin();
        }

        let combined_rx = combine_output_receivers(spawned.stdout_rx, spawned.stderr_rx);
        let session_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let proc_cancel = cancellation.child_token();
        {
            let mut guard = self.state.lock().await;
            guard.active_meta.insert(
                session_id,
                ActiveProcessInfo {
                    process_id: session_id.to_string(),
                    command: display_command,
                    workdir: workdir.to_string_lossy().into_owned(),
                },
            );
            guard.active_cancels.insert(session_id, proc_cancel.clone());
        }
        let mut proc = RunningProcess {
            handle: spawned.session,
            output_rx: combined_rx,
            exit_rx: Some(spawned.exit_rx),
            exit_code: None,
        };

        let outcome = collect_output(
            &mut proc,
            Duration::from_millis(yield_time_ms),
            timeout_ms.is_some() && !background,
            proc_cancel,
        )
        .await;

        self.finish_call(session_id, proc, outcome).await
    }

    pub(crate) async fn wait_command(
        &self,
        args: &Value,
        cancellation: CancellationToken,
    ) -> Result<Value, String> {
        let args = WaitArgs::deserialize(args).map_err(|err| err.to_string())?;
        if args.session_ids.is_empty() {
            return Err("wait_command requires at least one session_id".to_string());
        }
        let mut ids = Vec::with_capacity(args.session_ids.len());
        for sid in args.session_ids {
            if !ids.contains(&sid) {
                ids.push(sid);
            }
        }
        let wait_all = matches!(args.wait_mode, WaitMode::All);
        let yield_time_ms = args
            .yield_time_ms
            .unwrap_or(DEFAULT_YIELD_TIME_MS)
            .min(MAX_YIELD_TIME_MS);
        let deadline = Instant::now() + Duration::from_millis(yield_time_ms);

        let mut results = Vec::new();
        let mut remaining = ids;

        loop {
            let mut still_running = Vec::new();
            for sid in remaining {
                let proc_opt = {
                    let mut guard = self.state.lock().await;
                    if guard.shutting_down {
                        return Err("session is shutting down".to_string());
                    }
                    let proc = guard.sessions.remove(&sid);
                    if proc.is_some() {
                        guard.in_flight += 1;
                    }
                    proc
                };
                let Some(mut proc) = proc_opt else {
                    return Err(format!("unknown session_id {sid}"));
                };
                let slice_ms = if wait_all || still_running.is_empty() {
                    deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(200))
                } else {
                    Duration::from_millis(50)
                };
                let outcome =
                    collect_output(&mut proc, slice_ms, false, cancellation.clone()).await;
                if outcome.cancelled {
                    proc.handle.terminate();
                    self.clear_process_meta(sid).await;
                    self.release_in_flight().await;
                    return Err("command cancelled".to_string());
                }
                if let Some(code) = outcome.exit_code {
                    self.clear_process_meta(sid).await;
                    self.release_in_flight().await;
                    results.push(WaitResult::Completed {
                        session_id: sid,
                        output: outcome.output,
                        exit_code: code,
                    });
                } else {
                    let rejected = {
                        let mut guard = self.state.lock().await;
                        guard.in_flight = guard.in_flight.saturating_sub(1);
                        if guard.shutting_down {
                            guard.active_meta.remove(&sid);
                            guard.active_cancels.remove(&sid);
                            Some(proc)
                        } else {
                            guard.sessions.insert(sid, proc);
                            None
                        }
                    };
                    if let Some(proc) = rejected {
                        proc.handle.terminate();
                        return Err("session is shutting down".to_string());
                    }
                    still_running.push(sid);
                }
            }

            if still_running.is_empty()
                || (!wait_all && !results.is_empty())
                || Instant::now() >= deadline
                || cancellation.is_cancelled()
            {
                break;
            }
            remaining = still_running;
            tokio::select! {
                _ = cancellation.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_millis(25)) => {}
            }
        }

        Ok(json!(WaitOutput { results }))
    }

    pub(crate) async fn write_stdin(
        &self,
        args: &Value,
        cancellation: CancellationToken,
    ) -> Result<Value, String> {
        let StdinArgs {
            session_id,
            chars,
            close_stdin,
            yield_time_ms,
        } = StdinArgs::deserialize(args).map_err(|err| err.to_string())?;
        let yield_time_ms = yield_time_ms.unwrap_or(250).min(MAX_YIELD_TIME_MS);

        let mut proc = {
            let mut guard = self.state.lock().await;
            if guard.shutting_down {
                return Err("session is shutting down".to_string());
            }
            let proc = guard
                .sessions
                .remove(&session_id)
                .ok_or_else(|| format!("unknown session_id {session_id}"))?;
            guard.in_flight += 1;
            proc
        };

        if !chars.is_empty() {
            let tx = proc.handle.writer_sender();
            let send_cancelled = tokio::select! {
                _ = cancellation.cancelled() => true,
                _ = tx.send(chars.into_bytes()) => false,
            };
            if send_cancelled {
                proc.handle.terminate();
                self.release_in_flight().await;
                return Err("command cancelled".to_string());
            }
        }
        if close_stdin {
            proc.handle.close_stdin();
        }

        let outcome = collect_output(
            &mut proc,
            Duration::from_millis(yield_time_ms),
            false,
            cancellation,
        )
        .await;

        self.finish_call(session_id, proc, outcome).await
    }

    async fn clear_process_meta(&self, session_id: u64) {
        let mut guard = self.state.lock().await;
        guard.active_meta.remove(&session_id);
        guard.active_cancels.remove(&session_id);
    }

    async fn release_in_flight(&self) {
        let mut guard = self.state.lock().await;
        guard.in_flight = guard.in_flight.saturating_sub(1);
    }

    async fn finish_call(
        &self,
        session_id: u64,
        proc: RunningProcess,
        outcome: CollectOutcome,
    ) -> Result<Value, String> {
        if outcome.cancelled {
            proc.handle.terminate();
            self.clear_process_meta(session_id).await;
            self.release_in_flight().await;
            return Err("command cancelled".to_string());
        }

        if let Some(code) = outcome.exit_code {
            self.clear_process_meta(session_id).await;
            self.release_in_flight().await;
            return Ok(json!(CommandOutput::Completed {
                output: outcome.output,
                exit_code: code,
            }));
        }

        let rejected = {
            let mut guard = self.state.lock().await;
            guard.in_flight = guard.in_flight.saturating_sub(1);
            if guard.shutting_down {
                guard.active_meta.remove(&session_id);
                guard.active_cancels.remove(&session_id);
                Some(proc)
            } else {
                guard.sessions.insert(session_id, proc);
                None
            }
        };
        if let Some(proc) = rejected {
            proc.handle.terminate();
            return Err("session is shutting down".to_string());
        }

        Ok(json!(CommandOutput::Running {
            output: outcome.output,
            session_id,
        }))
    }

    pub(crate) async fn shutdown_all(&self) {
        let (drained, cancels): (Vec<RunningProcess>, Vec<CancellationToken>) = {
            let mut guard = self.state.lock().await;
            guard.shutting_down = true;
            guard.active_meta.clear();
            let cancels = guard.active_cancels.drain().map(|(_, v)| v).collect();
            let drained = guard.sessions.drain().map(|(_, v)| v).collect();
            (drained, cancels)
        };
        for tok in cancels {
            tok.cancel();
        }
        for proc in drained {
            proc.handle.terminate();
        }
    }

    #[cfg(test)]
    pub(crate) async fn tracked_session_count(&self) -> usize {
        self.state.lock().await.sessions.len()
    }
}

async fn collect_output(
    proc: &mut RunningProcess,
    yield_time: Duration,
    terminate_on_timeout: bool,
    cancellation: CancellationToken,
) -> CollectOutcome {
    let deadline = Instant::now() + yield_time;
    let mut buf = Vec::new();
    let mut exited = proc.exit_code;
    let mut cancelled = false;

    loop {
        if exited.is_some() {
            // Drain any already-buffered chunks after process exit.
            let drain_deadline = Instant::now() + Duration::from_millis(25);
            loop {
                match tokio::time::timeout_at(drain_deadline, proc.output_rx.recv()).await {
                    Ok(Ok(chunk)) => append_bounded(&mut buf, &chunk),
                    Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                    Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => break,
                }
            }
            break;
        }

        let now = Instant::now();
        if now >= deadline {
            if terminate_on_timeout {
                proc.handle.terminate();
                exited = Some(-1);
            }
            break;
        }

        let sleep = tokio::time::sleep_until(deadline);
        tokio::pin!(sleep);

        let RunningProcess {
            handle,
            output_rx,
            exit_rx,
            exit_code,
        } = proc;

        if let Some(rx) = exit_rx.as_mut() {
            tokio::select! {
                _ = cancellation.cancelled() => {
                    handle.terminate();
                    cancelled = true;
                    break;
                }
                _ = &mut sleep => {
                    if terminate_on_timeout {
                        handle.terminate();
                        *exit_code = Some(-1);
                        exited = Some(-1);
                    }
                    break;
                }
                code = rx => {
                    *exit_rx = None;
                    let resolved = code.unwrap_or(-1);
                    *exit_code = Some(resolved);
                    exited = Some(resolved);
                }
                chunk = output_rx.recv() => match chunk {
                    Ok(bytes) => append_bounded(&mut buf, &bytes),
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => {
                        if let Some(rx) = exit_rx.take() {
                            let resolved = rx.await.unwrap_or(-1);
                            *exit_code = Some(resolved);
                            exited = Some(resolved);
                        }
                        break;
                    }
                }
            }
        } else {
            break;
        }
    }

    CollectOutcome {
        output: String::from_utf8_lossy(&buf).into_owned(),
        exit_code: exited,
        cancelled,
    }
}

fn append_bounded(buf: &mut Vec<u8>, chunk: &[u8]) {
    if buf.len() >= MAX_OUTPUT_BYTES {
        return;
    }
    let remaining = MAX_OUTPUT_BYTES - buf.len();
    buf.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
}

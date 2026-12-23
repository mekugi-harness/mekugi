//! Bounded PTY and pipe process manager for nested `exec_command` / `write_stdin`
//! calls inside the built-in Code Mode MCP server.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;

use codex_utils_pty::ChildFds;
use codex_utils_pty::ProcessHandle;
use codex_utils_pty::TerminalSize;
use codex_utils_pty::combine_output_receivers;
use codex_utils_pty::spawn_pipe_process;
use codex_utils_pty::spawn_pipe_process_no_stdin;
use codex_utils_pty::spawn_pty_process;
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
        let cmd = args.get("cmd").and_then(Value::as_str);
        let argv = args
            .get("argv")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| "argv entries must be strings".to_string())
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;

        if cmd.is_some() && argv.is_some() {
            return Err("provide either cmd or argv, not both".to_string());
        }
        let display_command = match (cmd, argv.as_deref()) {
            (Some(shell_cmd), _) => shell_cmd.trim().to_string(),
            (_, Some(list)) => list.join(" "),
            _ => String::new(),
        };
        let shell_override = args.get("shell").and_then(Value::as_str);
        let login = args.get("login").and_then(Value::as_bool).unwrap_or(true);
        let (program, program_args) = match (cmd, argv) {
            (Some(shell_cmd), None) => {
                let shell = shell_override
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .or_else(|| std::env::var("SHELL").ok().filter(|s| !s.is_empty()))
                    .unwrap_or_else(|| "/bin/bash".to_string());
                let flag = if login { "-lc" } else { "-c" };
                (shell, vec![flag.to_string(), shell_cmd.to_string()])
            }
            (None, Some(mut list)) => {
                if list.is_empty() {
                    return Err("argv must not be empty".to_string());
                }
                let prog = list.remove(0);
                (prog, list)
            }
            _ => return Err("exec_command requires cmd or argv".to_string()),
        };

        let workdir = match args.get("workdir").and_then(Value::as_str) {
            Some(raw) if !raw.is_empty() => {
                let path = Path::new(raw);
                if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    default_workdir.join(path)
                }
            }
            _ => default_workdir.to_path_buf(),
        };

        let tty = args.get("tty").and_then(Value::as_bool).unwrap_or(false);
        let stdin_text = args.get("stdin").and_then(Value::as_str);
        if tty && stdin_text.is_some() {
            return Err("stdin cannot be combined with tty=true".to_string());
        }

        let background = args
            .get("background")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let timeout_ms = args
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .map(|v| v.min(MAX_YIELD_TIME_MS));
        let yield_time_ms = if background {
            0
        } else {
            args.get("yield_time_ms")
                .and_then(Value::as_u64)
                .or(timeout_ms)
                .unwrap_or(DEFAULT_YIELD_TIME_MS)
                .min(MAX_YIELD_TIME_MS)
        };

        let mut env: HashMap<String, String> = std::env::vars().collect();
        env.remove("MEKUGI_CODE_MODE_MCP_TOKEN");
        if let Some(extra) = args.get("env").and_then(Value::as_object) {
            for (k, v) in extra {
                if let Some(val) = v.as_str() {
                    env.insert(k.clone(), val.to_string());
                }
            }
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
            let bytes = text.as_bytes().to_vec();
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
        let raw_ids = args
            .get("session_ids")
            .and_then(Value::as_array)
            .ok_or_else(|| "wait_command requires array 'session_ids'".to_string())?;
        if raw_ids.is_empty() {
            return Err("wait_command requires at least one session_id".to_string());
        }
        let mut ids = Vec::with_capacity(raw_ids.len());
        for item in raw_ids {
            let sid = item
                .as_u64()
                .ok_or_else(|| "session_ids entries must be positive integers".to_string())?;
            if !ids.contains(&sid) {
                ids.push(sid);
            }
        }
        let wait_all = args.get("wait_mode").and_then(Value::as_str) == Some("all");
        let yield_time_ms = args
            .get("yield_time_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_YIELD_TIME_MS)
            .min(MAX_YIELD_TIME_MS);
        let deadline = Instant::now() + Duration::from_millis(yield_time_ms);

        let mut results: Vec<Value> = Vec::new();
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
                    results.push(json!({
                        "status": "completed",
                        "session_id": sid,
                        "output": outcome.output,
                        "exit_code": code,
                    }));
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

        Ok(json!({ "results": results }))
    }

    pub(crate) async fn write_stdin(
        &self,
        args: &Value,
        cancellation: CancellationToken,
    ) -> Result<Value, String> {
        let session_id = args
            .get("session_id")
            .and_then(Value::as_u64)
            .ok_or_else(|| "write_stdin requires integer session_id".to_string())?;
        let chars = args.get("chars").and_then(Value::as_str).unwrap_or("");
        let close_stdin = args
            .get("close_stdin")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let yield_time_ms = args
            .get("yield_time_ms")
            .and_then(Value::as_u64)
            .unwrap_or(250)
            .min(MAX_YIELD_TIME_MS);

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
                _ = tx.send(chars.as_bytes().to_vec()) => false,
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
            return Ok(json!({
                "output": outcome.output,
                "exit_code": code,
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

        Ok(json!({
            "output": outcome.output,
            "session_id": session_id,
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

//! Native external backend orchestration for `mekugi-app-server` (ADR-0005).
//!
//! Manages threads backed by an external turn runner (starting with
//! `gemini-web`) while keeping `codex-state` SQLite and standard Codex
//! `rollout-*.jsonl` files as the single source of truth.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use anyhow::Context;
use codex_app_server_protocol::Thread;
use codex_app_server_protocol::ThreadCapabilities;
use codex_app_server_protocol::ThreadExtra;
use codex_model_provider_info::GEMINI_WEB_PROVIDER_ID;
use codex_protocol::ThreadId;
use codex_state::StateRuntime;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::process::Child;
use tokio::process::ChildStdin;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tracing::warn;

/// Operations explicitly capability-gated for external backends like `gemini-web`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExternalBackendOperation {
    Rollback,
    Fork,
    SideThread,
}

impl ExternalBackendOperation {
    pub(crate) const fn rpc_label(self) -> &'static str {
        match self {
            Self::Rollback => "thread/revert (rollback)",
            Self::Fork => "thread/fork",
            Self::SideThread => "side threads (attached thread/fork)",
        }
    }
}

/// Returns restricted capabilities for an external provider, or `None` for native providers.
pub(crate) fn capabilities_for_provider(model_provider: &str) -> Option<ThreadCapabilities> {
    if model_provider == GEMINI_WEB_PROVIDER_ID {
        Some(ThreadCapabilities::gemini_web())
    } else {
        None
    }
}

/// Annotates `thread.extra.capabilities` when the thread uses a capability-restricted backend.
pub(crate) fn apply_thread_capabilities(thread: &mut Thread) {
    let Some(capabilities) = capabilities_for_provider(&thread.model_provider) else {
        return;
    };
    match thread.extra.as_mut() {
        Some(extra) => extra.capabilities = Some(capabilities),
        None => {
            thread.extra = Some(ThreadExtra {
                skills: Vec::new(),
                activity: None,
                background_terminal_count: None,
                capabilities: Some(capabilities),
            });
        }
    }
}

/// Checks whether a given `model_provider` supports `operation`.
pub(crate) fn check_provider_supports_operation(
    model_provider: &str,
    operation: ExternalBackendOperation,
) -> Result<(), String> {
    let Some(caps) = capabilities_for_provider(model_provider) else {
        return Ok(());
    };
    let supported = match operation {
        ExternalBackendOperation::Rollback => caps.rollback,
        ExternalBackendOperation::Fork => caps.fork,
        ExternalBackendOperation::SideThread => caps.side_threads,
    };
    if supported {
        Ok(())
    } else {
        Err(format!(
            "{model_provider} threads do not support {}",
            operation.rpc_label()
        ))
    }
}

/// Preload payload staged across a Gemini Web context reset rollover.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RolloverPreloadPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_preload_source: Option<String>,
}

/// Binary/media attachment forwarded to the external runner for upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExternalTurnAttachment {
    pub(crate) name: String,
    pub(crate) mime_type: String,
    pub(crate) data_base64: String,
}

/// NDJSON request sent from `mekugi-app-server` to the external turn runner.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "camelCase")]
pub(crate) enum ExternalRunnerRequest {
    #[serde(rename = "turn/start")]
    TurnStart {
        id: u64,
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        prompt: String,
        cwd: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "accountId")]
        account_id: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "remoteSessionId"
        )]
        remote_session_id: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "remoteResponseId"
        )]
        remote_response_id: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "remoteChoiceId"
        )]
        remote_choice_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preload: Option<RolloverPreloadPayload>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<ExternalTurnAttachment>,
    },
    #[serde(rename = "turn/interrupt")]
    TurnInterrupt {
        id: u64,
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
    },
    #[serde(rename = "session/delete")]
    SessionDelete {
        id: u64,
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "remoteSessionId")]
        remote_session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "accountId")]
        account_id: Option<String>,
    },
    #[serde(rename = "dictation/open")]
    DictationOpen {
        id: u64,
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "accountId")]
        account_id: Option<String>,
    },
    #[serde(rename = "dictation/send")]
    DictationSend {
        id: u64,
        #[serde(rename = "sessionId")]
        session_id: String,
        audio: Vec<String>,
        stop: bool,
    },
    #[serde(rename = "dictation/close")]
    DictationClose {
        id: u64,
        #[serde(rename = "sessionId")]
        session_id: String,
    },
    #[serde(rename = "models/list")]
    ModelsList {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "accountId")]
        account_id: Option<String>,
    },
    #[serde(rename = "shutdown")]
    Shutdown { id: u64 },
}

/// NDJSON event emitted by the external turn runner on stdout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event")]
pub(crate) enum ExternalRunnerEvent {
    #[serde(rename = "session/bound")]
    SessionBound {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "remoteSessionId")]
        remote_session_id: String,
        #[serde(default, rename = "remoteResponseId")]
        remote_response_id: Option<String>,
        #[serde(default, rename = "remoteChoiceId")]
        remote_choice_id: Option<String>,
        #[serde(default, rename = "accountId")]
        account_id: Option<String>,
    },
    #[serde(rename = "item/delta")]
    ItemDelta {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        #[serde(rename = "itemId")]
        item_id: String,
        kind: String,
        delta: String,
    },
    #[serde(rename = "item/started")]
    ItemStarted {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        item: Value,
    },
    #[serde(rename = "item/completed")]
    ItemCompleted {
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        item: Value,
    },
    #[serde(rename = "turn/completed")]
    TurnCompleted {
        id: u64,
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        #[serde(default, rename = "stopReason")]
        stop_reason: Option<String>,
    },
    #[serde(rename = "turn/failed")]
    TurnFailed {
        id: u64,
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "turnId")]
        turn_id: String,
        error: String,
    },
    #[serde(rename = "models/list/result")]
    ModelsListResult {
        id: u64,
        models: Vec<ExternalRunnerModel>,
    },
    #[serde(rename = "rpc/ok")]
    RpcOk { id: u64 },
    #[serde(rename = "dictation/event")]
    DictationEvent {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(default)]
        ready: bool,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        done: bool,
        #[serde(default)]
        failure: Option<String>,
    },
    #[serde(rename = "rpc/error")]
    RpcError { id: u64, error: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExternalRunnerModel {
    pub(crate) id: String,
    pub(crate) model: String,
    pub(crate) display_name: String,
    #[serde(default)]
    pub(crate) description: String,
    #[serde(default)]
    pub(crate) is_default: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ExternalDictationEvent {
    pub(crate) ready: bool,
    pub(crate) text: Option<String>,
    pub(crate) done: bool,
    pub(crate) failure: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ExternalRunnerCommand {
    pub program: String,
    pub args: Vec<String>,
}

impl ExternalRunnerCommand {
    pub(crate) fn from_env() -> Option<Self> {
        if let Ok(raw) = std::env::var("MEKUGI_GEMINI_RUNNER_CMD") {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let mut parts = trimmed.split_whitespace();
                if let Some(program) = parts.next() {
                    return Some(Self {
                        program: program.to_string(),
                        args: parts.map(ToString::to_string).collect(),
                    });
                }
            }
        }
        None
    }
}

struct RunningRunner {
    _child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    exited: Arc<AtomicBool>,
    pending_rpcs: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<ExternalRunnerEvent, String>>>>>,
    turn_streams: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<ExternalRunnerEvent>>>>,
    dictation_streams: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<ExternalDictationEvent>>>>,
}

impl RunningRunner {
    async fn spawn(cmd: &ExternalRunnerCommand) -> anyhow::Result<Self> {
        let mut child = Command::new(&cmd.program)
            .args(&cmd.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("failed to spawn external runner '{}'", cmd.program))?;

        let stdin = child
            .stdin
            .take()
            .context("external runner missing stdin pipe")?;
        let stdout = child
            .stdout
            .take()
            .context("external runner missing stdout pipe")?;

        let pending_rpcs: Arc<
            Mutex<HashMap<u64, oneshot::Sender<Result<ExternalRunnerEvent, String>>>>,
        > = Arc::new(Mutex::new(HashMap::new()));
        let turn_streams: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<ExternalRunnerEvent>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let dictation_streams: Arc<
            Mutex<HashMap<String, mpsc::UnboundedSender<ExternalDictationEvent>>>,
        > = Arc::new(Mutex::new(HashMap::new()));

        let exited = Arc::new(AtomicBool::new(false));
        let exited_reader = Arc::clone(&exited);
        let pending_reader = Arc::clone(&pending_rpcs);
        let streams_reader = Arc::clone(&turn_streams);
        let dictation_reader = Arc::clone(&dictation_streams);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(event) = serde_json::from_str::<ExternalRunnerEvent>(trimmed) else {
                    warn!("ignoring malformed external runner event: {trimmed}");
                    continue;
                };
                match &event {
                    ExternalRunnerEvent::SessionBound { thread_id, .. }
                    | ExternalRunnerEvent::ItemDelta { thread_id, .. }
                    | ExternalRunnerEvent::ItemStarted { thread_id, .. }
                    | ExternalRunnerEvent::ItemCompleted { thread_id, .. } => {
                        let streams = streams_reader.lock().await;
                        if let Some(tx) = streams.get(thread_id) {
                            let _ = tx.send(event);
                        }
                    }
                    ExternalRunnerEvent::TurnCompleted { id, thread_id, .. }
                    | ExternalRunnerEvent::TurnFailed { id, thread_id, .. } => {
                        let streams = streams_reader.lock().await;
                        if let Some(tx) = streams.get(thread_id) {
                            let _ = tx.send(event.clone());
                        }
                        drop(streams);
                        if let Some(tx) = pending_reader.lock().await.remove(id) {
                            let _ = tx.send(Ok(event));
                        }
                    }
                    ExternalRunnerEvent::RpcOk { id }
                    | ExternalRunnerEvent::ModelsListResult { id, .. } => {
                        if let Some(tx) = pending_reader.lock().await.remove(id) {
                            let _ = tx.send(Ok(event));
                        }
                    }
                    ExternalRunnerEvent::DictationEvent {
                        session_id,
                        ready,
                        text,
                        done,
                        failure,
                    } => {
                        let streams = dictation_reader.lock().await;
                        if let Some(tx) = streams.get(session_id) {
                            let _ = tx.send(ExternalDictationEvent {
                                ready: *ready,
                                text: text.clone(),
                                done: *done,
                                failure: failure.clone(),
                            });
                        }
                    }
                    ExternalRunnerEvent::RpcError { id, error } => {
                        if let Some(tx) = pending_reader.lock().await.remove(id) {
                            let _ = tx.send(Err(error.clone()));
                        }
                    }
                }
            }
            // Runner exited: mark exited so ensure_runner respawns and fail in-flight RPCs.
            exited_reader.store(true, Ordering::SeqCst);
            let mut pending = pending_reader.lock().await;
            for (_, tx) in pending.drain() {
                let _ = tx.send(Err("external runner process exited".to_string()));
            }
            let mut dictations = dictation_reader.lock().await;
            dictations.clear();
        });

        Ok(Self {
            _child: child,
            stdin: Arc::new(Mutex::new(stdin)),
            exited,
            pending_rpcs,
            turn_streams,
            dictation_streams,
        })
    }

    async fn send_request(&self, req: &ExternalRunnerRequest) -> anyhow::Result<()> {
        let mut line = serde_json::to_string(req)?;
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(line.as_bytes()).await?;
        stdin.flush().await?;
        Ok(())
    }
}

/// Coordinates external backend runner subprocesses (e.g. `gemini-web`)
/// and synchronizes remote bindings with `codex-state`.
pub(crate) struct ExternalBackendManager {
    command: Option<ExternalRunnerCommand>,
    next_id: AtomicU64,
    runner: Mutex<Option<Arc<RunningRunner>>>,
}

impl ExternalBackendManager {
    pub(crate) fn from_env() -> Self {
        Self {
            command: ExternalRunnerCommand::from_env(),
            next_id: AtomicU64::new(1),
            runner: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_command(command: ExternalRunnerCommand) -> Self {
        Self {
            command: Some(command),
            next_id: AtomicU64::new(1),
            runner: Mutex::new(None),
        }
    }

    async fn ensure_runner(&self) -> anyhow::Result<Arc<RunningRunner>> {
        let mut guard = self.runner.lock().await;
        if let Some(existing) = guard.as_ref() {
            if !existing.exited.load(Ordering::SeqCst) {
                return Ok(Arc::clone(existing));
            }
            *guard = None;
        }
        let cmd = self.command.as_ref().context(
            "external gemini-web runner is not configured (set MEKUGI_GEMINI_RUNNER_CMD)",
        )?;
        let spawned = Arc::new(RunningRunner::spawn(cmd).await?);
        *guard = Some(Arc::clone(&spawned));
        Ok(spawned)
    }

    fn next_request_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Starts a turn on the external runner, streaming events to `event_tx`
    /// and updating `thread_external_backends` whenever `session/bound` arrives.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_turn(
        &self,
        state_db: Option<&StateRuntime>,
        thread_id: ThreadId,
        turn_id: String,
        prompt: String,
        cwd: String,
        model: Option<String>,
        attachments: Vec<ExternalTurnAttachment>,
        first_turn_preload: Option<RolloverPreloadPayload>,
        event_tx: mpsc::UnboundedSender<ExternalRunnerEvent>,
    ) -> anyhow::Result<ExternalRunnerEvent> {
        let runner = self.ensure_runner().await?;
        let existing = match state_db {
            Some(db) => db.get_thread_external_backend(thread_id).await?,
            None => None,
        };
        let has_remote_session = existing
            .as_ref()
            .and_then(|row| row.remote_session_id.as_deref())
            .is_some_and(|id| !id.is_empty());
        let preload = if has_remote_session {
            None
        } else {
            existing
                .as_ref()
                .and_then(|row| row.pending_preload_json.as_deref())
                .and_then(|raw| serde_json::from_str::<RolloverPreloadPayload>(raw).ok())
                .or(first_turn_preload)
        };

        let (internal_tx, mut internal_rx) = mpsc::unbounded_channel();
        let thread_key = thread_id.to_string();
        runner
            .turn_streams
            .lock()
            .await
            .insert(thread_key.clone(), internal_tx);

        let id = self.next_request_id();
        let (rpc_tx, rpc_rx) = oneshot::channel();
        runner.pending_rpcs.lock().await.insert(id, rpc_tx);

        let req = ExternalRunnerRequest::TurnStart {
            id,
            thread_id: thread_key.clone(),
            turn_id,
            prompt,
            cwd,
            model,
            account_id: existing.as_ref().and_then(|r| r.account_id.clone()),
            remote_session_id: existing.as_ref().and_then(|r| r.remote_session_id.clone()),
            remote_response_id: existing.as_ref().and_then(|r| r.remote_response_id.clone()),
            remote_choice_id: existing.as_ref().and_then(|r| r.remote_choice_id.clone()),
            preload,
            attachments,
        };
        if let Err(err) = runner.send_request(&req).await {
            runner.pending_rpcs.lock().await.remove(&id);
            runner.turn_streams.lock().await.remove(&thread_key);
            return Err(err);
        }

        let mut rpc_rx = rpc_rx;
        let final_result = loop {
            tokio::select! {
                maybe_ev = internal_rx.recv() => {
                    let Some(ev) = maybe_ev else { continue; };
                    if let ExternalRunnerEvent::SessionBound {
                        remote_session_id,
                        remote_response_id,
                        remote_choice_id,
                        account_id,
                        ..
                    } = &ev
                        && let Some(db) = state_db
                    {
                        if let Err(err) = db
                            .update_thread_external_remote_cursor(
                                thread_id,
                                Some(remote_session_id.as_str()),
                                remote_response_id.as_deref(),
                                remote_choice_id.as_deref(),
                                account_id.as_deref(),
                            )
                            .await
                        {
                            warn!("failed to persist external remote cursor for {thread_id}: {err}");
                        }
                    }
                    let _ = event_tx.send(ev);
                }
                res = &mut rpc_rx => {
                    break res;
                }
            }
        };

        runner.turn_streams.lock().await.remove(&thread_key);
        // Drain any remaining buffered stream events before returning.
        while let Ok(ev) = internal_rx.try_recv() {
            if let ExternalRunnerEvent::SessionBound {
                remote_session_id,
                remote_response_id,
                remote_choice_id,
                account_id,
                ..
            } = &ev
                && let Some(db) = state_db
            {
                let _ = db
                    .update_thread_external_remote_cursor(
                        thread_id,
                        Some(remote_session_id.as_str()),
                        remote_response_id.as_deref(),
                        remote_choice_id.as_deref(),
                        account_id.as_deref(),
                    )
                    .await;
            }
            let _ = event_tx.send(ev);
        }

        match final_result {
            Ok(Ok(event)) => Ok(event),
            Ok(Err(err)) => Err(anyhow::anyhow!("{err}")),
            Err(_) => Err(anyhow::anyhow!(
                "external runner closed before turn completed"
            )),
        }
    }

    pub(crate) async fn open_dictation(
        &self,
        session_id: String,
        account_id: Option<String>,
    ) -> anyhow::Result<mpsc::UnboundedReceiver<ExternalDictationEvent>> {
        let runner = self.ensure_runner().await?;
        let (tx, rx) = mpsc::unbounded_channel();
        runner
            .dictation_streams
            .lock()
            .await
            .insert(session_id.clone(), tx);

        let id = self.next_request_id();
        let (rpc_tx, rpc_rx) = oneshot::channel();
        runner.pending_rpcs.lock().await.insert(id, rpc_tx);
        if let Err(err) = runner
            .send_request(&ExternalRunnerRequest::DictationOpen {
                id,
                session_id: session_id.clone(),
                account_id,
            })
            .await
        {
            runner.pending_rpcs.lock().await.remove(&id);
            runner.dictation_streams.lock().await.remove(&session_id);
            return Err(err);
        }
        match rpc_rx.await {
            Ok(Ok(_)) => Ok(rx),
            Ok(Err(err)) => {
                runner.dictation_streams.lock().await.remove(&session_id);
                Err(anyhow::anyhow!("{err}"))
            }
            Err(_) => {
                runner.dictation_streams.lock().await.remove(&session_id);
                Err(anyhow::anyhow!(
                    "external runner closed during dictation open"
                ))
            }
        }
    }

    pub(crate) async fn send_dictation(
        &self,
        session_id: String,
        audio: Vec<String>,
        stop: bool,
    ) -> anyhow::Result<()> {
        let runner = self.ensure_runner().await?;
        let id = self.next_request_id();
        let (rpc_tx, rpc_rx) = oneshot::channel();
        runner.pending_rpcs.lock().await.insert(id, rpc_tx);
        if let Err(err) = runner
            .send_request(&ExternalRunnerRequest::DictationSend {
                id,
                session_id,
                audio,
                stop,
            })
            .await
        {
            runner.pending_rpcs.lock().await.remove(&id);
            return Err(err);
        }
        match rpc_rx.await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(err)) => Err(anyhow::anyhow!("{err}")),
            Err(_) => Err(anyhow::anyhow!(
                "external runner closed during dictation send"
            )),
        }
    }

    pub(crate) async fn close_dictation(&self, session_id: &str) {
        let Ok(runner) = self.ensure_runner().await else {
            return;
        };
        runner.dictation_streams.lock().await.remove(session_id);
        let id = self.next_request_id();
        let _ = runner
            .send_request(&ExternalRunnerRequest::DictationClose {
                id,
                session_id: session_id.to_string(),
            })
            .await;
    }

    pub(crate) async fn list_models(
        &self,
        account_id: Option<String>,
    ) -> anyhow::Result<Vec<codex_app_server_protocol::Model>> {
        let runner = self.ensure_runner().await?;
        let id = self.next_request_id();
        let (rpc_tx, rpc_rx) = oneshot::channel();
        runner.pending_rpcs.lock().await.insert(id, rpc_tx);
        if let Err(err) = runner
            .send_request(&ExternalRunnerRequest::ModelsList { id, account_id })
            .await
        {
            runner.pending_rpcs.lock().await.remove(&id);
            return Err(err);
        }
        let models = match rpc_rx.await {
            Ok(Ok(ExternalRunnerEvent::ModelsListResult { models, .. })) => models,
            Ok(Ok(_)) => Vec::new(),
            Ok(Err(err)) => return Err(anyhow::anyhow!("{err}")),
            Err(_) => {
                return Err(anyhow::anyhow!("external runner closed during models/list"));
            }
        };
        Ok(models
            .into_iter()
            .map(|m| codex_app_server_protocol::Model {
                id: m.id,
                model: m.model,
                upgrade: None,
                upgrade_info: None,
                availability_nux: None,
                display_name: m.display_name,
                description: m.description,
                model_specialty: None,
                hidden: false,
                supported_reasoning_efforts: Vec::new(),
                default_reasoning_effort: codex_protocol::openai_models::ReasoningEffort::None,
                input_modalities: vec![
                    codex_protocol::openai_models::InputModality::Text,
                    codex_protocol::openai_models::InputModality::Image,
                ],
                supports_personality: false,
                multi_agent_version: None,
                additional_speed_tiers: Vec::new(),
                service_tiers: Vec::new(),
                default_service_tier: None,
                available_access_programs: None,
                is_default: m.is_default,
            })
            .collect())
    }

    pub(crate) async fn interrupt_turn(
        &self,
        thread_id: ThreadId,
        turn_id: String,
    ) -> anyhow::Result<()> {
        let runner = self.ensure_runner().await?;
        let id = self.next_request_id();
        let (rpc_tx, rpc_rx) = oneshot::channel();
        runner.pending_rpcs.lock().await.insert(id, rpc_tx);
        runner
            .send_request(&ExternalRunnerRequest::TurnInterrupt {
                id,
                thread_id: thread_id.to_string(),
                turn_id,
            })
            .await?;
        match rpc_rx.await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(err)) => Err(anyhow::anyhow!("{err}")),
            Err(_) => Err(anyhow::anyhow!("external runner closed during interrupt")),
        }
    }

    /// ADR-0005 context reset: clears the current remote binding, stages
    /// preloaded instructions + previous preload source for the new session,
    /// and deletes the old remote session on Google's side (best-effort).
    pub(crate) async fn reset_thread_session(
        &self,
        state_db: &StateRuntime,
        thread_id: ThreadId,
        preload: RolloverPreloadPayload,
    ) -> anyhow::Result<Option<String>> {
        let existing = state_db.get_thread_external_backend(thread_id).await?;
        let account_id = existing.as_ref().and_then(|row| row.account_id.clone());
        let preload_json = serde_json::to_string(&preload)?;
        let old_remote_session_id = state_db
            .reset_thread_external_session(thread_id, Some(&preload_json))
            .await?;

        if let Some(old_cid) = old_remote_session_id.as_deref()
            && self.command.is_some()
        {
            if let Err(err) = self
                .delete_remote_session_raw(thread_id, old_cid.to_string(), account_id)
                .await
            {
                warn!(
                    "best-effort remote delete failed during context reset for {thread_id} ({old_cid}): {err}"
                );
            }
        }
        Ok(old_remote_session_id)
    }

    /// Best-effort deletion of the remote Gemini Web session when deleting a thread.
    pub(crate) async fn delete_thread_session(&self, state_db: &StateRuntime, thread_id: ThreadId) {
        if self.command.is_none() {
            return;
        }
        let Ok(Some(record)) = state_db.get_thread_external_backend(thread_id).await else {
            return;
        };
        let Some(remote_session_id) = record.remote_session_id else {
            return;
        };
        if let Err(err) = self
            .delete_remote_session_raw(thread_id, remote_session_id.clone(), record.account_id)
            .await
        {
            warn!("best-effort remote delete failed for {thread_id} ({remote_session_id}): {err}");
        }
    }

    async fn delete_remote_session_raw(
        &self,
        thread_id: ThreadId,
        remote_session_id: String,
        account_id: Option<String>,
    ) -> anyhow::Result<()> {
        let runner = self.ensure_runner().await?;
        let id = self.next_request_id();
        let (rpc_tx, rpc_rx) = oneshot::channel();
        runner.pending_rpcs.lock().await.insert(id, rpc_tx);
        runner
            .send_request(&ExternalRunnerRequest::SessionDelete {
                id,
                thread_id: thread_id.to_string(),
                remote_session_id,
                account_id,
            })
            .await?;
        match rpc_rx.await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(err)) => Err(anyhow::anyhow!("{err}")),
            Err(_) => Err(anyhow::anyhow!(
                "external runner closed during session/delete"
            )),
        }
    }
}

#[cfg(test)]
#[path = "external_backend_tests.rs"]
mod tests;

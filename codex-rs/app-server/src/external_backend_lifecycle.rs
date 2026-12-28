//! End-to-end thread and turn lifecycle handlers for native external backends
//! (ADR-0005, currently gemini-web).
//!
//! External-backed threads live in the same codex-state SQLite DB and standard
//! rollout-*.jsonl files as native Codex threads, and broadcast standard
//! ServerNotifications (ThreadStarted, ThreadStatusChanged, TurnStarted,
//! ItemStarted, AgentMessageDelta, ReasoningTextDelta, ItemCompleted,
//! TurnCompleted) so every UI projection works with zero parallel state.

use crate::error_code::INTERNAL_ERROR_CODE;
use crate::error_code::INVALID_REQUEST_ERROR_CODE;
use crate::external_backend::ExternalBackendManager;
use crate::external_backend::ExternalRunnerEvent;
use crate::external_backend::apply_thread_capabilities;
use crate::outgoing_message::ConnectionRequestId;
use crate::outgoing_message::OutgoingMessageSender;
use chrono::Utc;
use codex_app_server_protocol::AgentMessageDeltaNotification;
use codex_app_server_protocol::ApprovalsReviewer;
use codex_app_server_protocol::AskForApproval;
use codex_app_server_protocol::ItemCompletedNotification;
use codex_app_server_protocol::ItemStartedNotification;
use codex_app_server_protocol::JSONRPCErrorError;
use codex_app_server_protocol::ReasoningTextDeltaNotification;
use codex_app_server_protocol::SandboxPolicy;
use codex_app_server_protocol::ServerNotification;
use codex_app_server_protocol::Thread;
use codex_app_server_protocol::ThreadItemPayload;
use codex_app_server_protocol::ThreadResumeResponse;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_app_server_protocol::ThreadStartedNotification;
use codex_app_server_protocol::ThreadStatus;
use codex_app_server_protocol::ThreadStatusChangedNotification;
use codex_app_server_protocol::Turn;
use codex_app_server_protocol::TurnCompletedNotification;
use codex_app_server_protocol::TurnError;
use codex_app_server_protocol::TurnItemsView;
use codex_app_server_protocol::TurnStartParams;
use codex_app_server_protocol::TurnStartResponse;
use codex_app_server_protocol::TurnStartedNotification;
use codex_app_server_protocol::TurnStatus;
use codex_app_server_protocol::UserInput;
use codex_core::config::Config;
use codex_model_provider_info::GEMINI_WEB_PROVIDER_ID;
use codex_protocol::ThreadId;
use codex_protocol::config_types::MultiAgentMode;
use codex_protocol::protocol::AgentMessageEvent;
use codex_protocol::protocol::AgentReasoningEvent;
use codex_protocol::protocol::ContextCompactedEvent;
use codex_protocol::protocol::ErrorEvent;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::SessionMeta;
use codex_protocol::protocol::SessionMetaLine;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::TurnCompleteEvent;
use codex_protocol::protocol::TurnStartedEvent;
use codex_protocol::protocol::UserMessageEvent;
use codex_rollout::RolloutItem;
use codex_rollout::append_rollout_item_to_path;
use codex_state::StateRuntime;
use codex_state::ThreadExternalBackend;
use codex_state::ThreadMetadataBuilder;
use codex_thread_store::ReadThreadParams as StoreReadThreadParams;
use codex_thread_store::ThreadStore;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::LegacyAppPathString;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::warn;

fn internal_error(message: String) -> JSONRPCErrorError {
    JSONRPCErrorError {
        code: INTERNAL_ERROR_CODE,
        message,
        data: None,
    }
}

fn invalid_request(message: String) -> JSONRPCErrorError {
    JSONRPCErrorError {
        code: INVALID_REQUEST_ERROR_CODE,
        message,
        data: None,
    }
}

/// Computes the canonical sessions/YYYY/MM/DD/rollout-<ts>-<id>.jsonl path
/// under codex_home.
pub(crate) fn allocate_external_rollout_path(
    codex_home: &Path,
    thread_id: ThreadId,
    now: chrono::DateTime<Utc>,
) -> PathBuf {
    let dir = codex_home
        .join("sessions")
        .join(now.format("%Y").to_string())
        .join(now.format("%m").to_string())
        .join(now.format("%d").to_string());
    let filename = format!(
        "rollout-{}-{thread_id}.jsonl",
        now.format("%Y-%m-%dT%H-%M-%S")
    );
    dir.join(filename)
}

/// Initializes a new rollout file with a SessionMeta line and returns its path.
pub(crate) async fn init_external_rollout(
    codex_home: &Path,
    thread_id: ThreadId,
    cwd: &Path,
    now: chrono::DateTime<Utc>,
) -> anyhow::Result<PathBuf> {
    let rollout_path = allocate_external_rollout_path(codex_home, thread_id, now);
    if let Some(parent) = rollout_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::File::create(&rollout_path).await?;
    let meta_item = RolloutItem::SessionMeta(Box::new(SessionMetaLine {
        meta: SessionMeta {
            id: thread_id,
            session_id: thread_id.into(),
            timestamp: now.to_rfc3339(),
            cwd: cwd.to_path_buf(),
            originator: "mekugi-app-server".to_string(),
            cli_version: env!("CARGO_PKG_VERSION").to_string(),
            source: SessionSource::Exec,
            model_provider: Some(GEMINI_WEB_PROVIDER_ID.to_string()),
            ..SessionMeta::default()
        },
        git: None,
    }));
    append_rollout_item_to_path(&rollout_path, &meta_item).await?;
    Ok(rollout_path)
}

/// Handles thread/start when modelProvider == gemini-web.
pub(crate) async fn start_gemini_web_thread(
    config: &Config,
    state_db: &StateRuntime,
    thread_store: &dyn ThreadStore,
    outgoing: &OutgoingMessageSender,
    request_id: ConnectionRequestId,
    params: &ThreadStartParams,
) -> Result<(), JSONRPCErrorError> {
    let thread_id = ThreadId::new();
    let now = Utc::now();
    let cwd: AbsolutePathBuf = match params.cwd.as_deref() {
        Some(raw) if !raw.is_empty() => AbsolutePathBuf::from_absolute_path(PathBuf::from(raw))
            .map_err(|err| invalid_request(format!("invalid cwd {raw}: {err}")))?,
        _ => config.cwd.clone(),
    };
    let model = params
        .model
        .clone()
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| "gemini-web".to_string());

    let rollout_path = init_external_rollout(&config.codex_home, thread_id, cwd.as_path(), now)
        .await
        .map_err(|err| internal_error(format!("failed to create gemini-web rollout: {err}")))?;

    let metadata =
        ThreadMetadataBuilder::new(thread_id, rollout_path.clone(), now, SessionSource::Exec)
            .with_model_provider(Some(GEMINI_WEB_PROVIDER_ID.to_string()))
            .with_cwd(cwd.to_path_buf())
            .with_cli_version(env!("CARGO_PKG_VERSION").to_string())
            .build(GEMINI_WEB_PROVIDER_ID);

    state_db
        .upsert_thread(&metadata)
        .await
        .map_err(|err| internal_error(format!("failed to persist gemini-web thread: {err}")))?;

    state_db
        .upsert_thread_external_backend(&ThreadExternalBackend {
            thread_id,
            backend_kind: GEMINI_WEB_PROVIDER_ID.to_string(),
            remote_session_id: None,
            remote_response_id: None,
            remote_choice_id: None,
            account_id: None,
            pending_preload_json: None,
            backend_metadata_json: Some(serde_json::json!({ "model": model }).to_string()),
            updated_at: now.timestamp(),
        })
        .await
        .map_err(|err| {
            internal_error(format!(
                "failed to persist gemini-web external backend row: {err}"
            ))
        })?;

    let mut thread = read_external_thread(thread_store, thread_id, false, &cwd).await?;
    thread.status = ThreadStatus::Idle;
    apply_thread_capabilities(&mut thread);

    let cwd_api = LegacyAppPathString::from(cwd.clone());
    let response = ThreadStartResponse {
        thread: thread.clone(),
        disabled_plugin_ids: Vec::new(),
        remote_write_guard: None,
        model,
        model_provider: GEMINI_WEB_PROVIDER_ID.to_string(),
        service_tier: None,
        cwd: cwd_api,
        runtime_workspace_roots: Vec::new(),
        instruction_sources: Vec::new(),
        approval_policy: AskForApproval::Never,
        approvals_reviewer: ApprovalsReviewer::User,
        sandbox: SandboxPolicy::ReadOnly {
            network_access: false,
        },
        active_permission_profile: None,
        reasoning_effort: None,
        multi_agent_mode: MultiAgentMode::ExplicitRequestOnly,
    };

    let mut notif_thread = thread;
    notif_thread.turns.clear();
    outgoing.send_response(request_id, response).await;
    outgoing
        .send_server_notification(ServerNotification::ThreadStarted(
            ThreadStartedNotification {
                thread: notif_thread,
            },
        ))
        .await;
    Ok(())
}

/// Handles thread/resume for an existing gemini-web thread.
pub(crate) async fn resume_gemini_web_thread(
    config: &Config,
    state_db: &StateRuntime,
    thread_store: &dyn ThreadStore,
    outgoing: &OutgoingMessageSender,
    request_id: Option<ConnectionRequestId>,
    thread_id: ThreadId,
) -> Result<(), JSONRPCErrorError> {
    let ext = state_db
        .get_thread_external_backend(thread_id)
        .await
        .map_err(|err| internal_error(format!("failed to read external backend row: {err}")))?
        .ok_or_else(|| invalid_request(format!("external backend row missing for {thread_id}")))?;

    let mut thread = read_external_thread(thread_store, thread_id, true, &config.cwd).await?;
    thread.status = ThreadStatus::Idle;
    apply_thread_capabilities(&mut thread);

    let Some(request_id) = request_id else {
        return Ok(());
    };

    let model = extract_remote_model(&ext).unwrap_or_else(|| "gemini-web".to_string());
    let response = ThreadResumeResponse {
        cwd: thread.cwd.clone(),
        thread,
        disabled_plugin_ids: Vec::new(),
        remote_write_guard: None,
        model,
        model_provider: GEMINI_WEB_PROVIDER_ID.to_string(),
        service_tier: None,
        runtime_workspace_roots: Vec::new(),
        instruction_sources: Vec::new(),
        approval_policy: AskForApproval::Never,
        approvals_reviewer: ApprovalsReviewer::User,
        sandbox: SandboxPolicy::ReadOnly {
            network_access: false,
        },
        active_permission_profile: None,
        reasoning_effort: None,
        multi_agent_mode: MultiAgentMode::ExplicitRequestOnly,
        initial_turns_page: None,
        turns_backwards_cursor: None,
        items_backwards_cursor: None,
        items_revision: None,
    };
    outgoing.send_response(request_id, response).await;
    Ok(())
}

async fn read_external_thread(
    thread_store: &dyn ThreadStore,
    thread_id: ThreadId,
    include_history: bool,
    fallback_cwd: &AbsolutePathBuf,
) -> Result<Thread, JSONRPCErrorError> {
    let stored = thread_store
        .read_thread(StoreReadThreadParams {
            thread_id,
            include_archived: true,
            include_history,
        })
        .await
        .map_err(|err| internal_error(format!("failed to read gemini-web thread: {err}")))?;
    let (mut thread, _) = crate::request_processors::thread_processor::thread_from_stored_thread(
        stored,
        GEMINI_WEB_PROVIDER_ID,
        fallback_cwd,
    )?;
    if thread.model_provider.is_empty() {
        thread.model_provider = GEMINI_WEB_PROVIDER_ID.to_string();
    }
    Ok(thread)
}

fn extract_remote_model(ext: &ThreadExternalBackend) -> Option<String> {
    ext.backend_metadata_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|v| v.get("model").and_then(|m| m.as_str()).map(str::to_string))
}

fn extract_prompt_text(input: &[UserInput]) -> String {
    let mut parts = Vec::new();
    for item in input {
        if let UserInput::Text { text, .. } = item {
            parts.push(text.as_str());
        }
    }
    parts.join("\n")
}

/// Appends a ContextCompacted marker to the rollout file and broadcasts a
/// ContextCompaction item completion notification after a Gemini Web rollover.
pub(crate) async fn record_gemini_web_context_reset(
    state_db: &StateRuntime,
    outgoing: &OutgoingMessageSender,
    thread_id: ThreadId,
) {
    let now_ms = Utc::now().timestamp_millis();
    let item_id = format!("compact-{}", uuid::Uuid::now_v7());
    let turn_id = format!("compact-turn-{}", uuid::Uuid::now_v7());
    if let Ok(Some(meta)) = state_db.get_thread(thread_id).await {
        let item = RolloutItem::EventMsg(EventMsg::ContextCompacted(ContextCompactedEvent));
        if let Err(err) = append_rollout_item_to_path(&meta.rollout_path, &item).await {
            warn!(%thread_id, error = %err, "failed to append gemini-web context reset marker");
        }
    }
    outgoing
        .send_server_notification(ServerNotification::ItemCompleted(
            ItemCompletedNotification::new(
                thread_id.to_string(),
                turn_id,
                ThreadItemPayload::ContextCompaction {
                    id: item_id,
                    summary_free: true,
                    context_tokens: None,
                    context_window: None,
                    summary: None,
                    source_acquisition: None,
                },
                Some(now_ms),
                now_ms,
            ),
        ))
        .await;
}

/// Handles turn/start for a gemini-web thread.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn start_gemini_web_turn(
    external_backend: Arc<ExternalBackendManager>,
    state_db: Arc<StateRuntime>,
    outgoing: Arc<OutgoingMessageSender>,
    thread_id: ThreadId,
    params: TurnStartParams,
) -> Result<TurnStartResponse, JSONRPCErrorError> {
    let ext = state_db
        .get_thread_external_backend(thread_id)
        .await
        .map_err(|err| internal_error(format!("failed to read external backend row: {err}")))?
        .ok_or_else(|| invalid_request(format!("external backend row missing for {thread_id}")))?;
    let meta = state_db
        .get_thread(thread_id)
        .await
        .map_err(|err| internal_error(format!("failed to read thread metadata: {err}")))?
        .ok_or_else(|| invalid_request(format!("thread metadata missing for {thread_id}")))?;

    let prompt = extract_prompt_text(&params.input);
    let turn_id = uuid::Uuid::now_v7().to_string();
    let started_at_utc = Utc::now();
    let started_at_sec = started_at_utc.timestamp();
    let started_at_ms = started_at_utc.timestamp_millis();

    let initial_turn = Turn {
        id: turn_id.clone(),
        root_turn_id: Some(turn_id.clone()),
        items: Vec::new(),
        items_view: TurnItemsView::Full,
        status: TurnStatus::InProgress,
        error: None,
        started_at: Some(started_at_sec),
        completed_at: None,
        duration_ms: None,
    };

    let model = params.model.clone().or_else(|| extract_remote_model(&ext));
    let cwd = meta.cwd.to_string_lossy().to_string();
    let rollout_path = meta.rollout_path.clone();
    let client_user_message_id = params.client_user_message_id.clone();
    let user_input = params.input;
    let turn_for_task = initial_turn.clone();
    let meta_for_task = meta;

    tokio::spawn(async move {
        let thread_id_str = thread_id.to_string();
        outgoing
            .send_server_notification(ServerNotification::ThreadStatusChanged(
                ThreadStatusChangedNotification {
                    thread_id: thread_id_str.clone(),
                    status: ThreadStatus::Active {
                        active_flags: Vec::new(),
                    },
                },
            ))
            .await;

        outgoing
            .send_server_notification(ServerNotification::TurnStarted(TurnStartedNotification {
                thread_id: thread_id_str.clone(),
                turn: turn_for_task,
            }))
            .await;

        let turn_started_rollout = RolloutItem::EventMsg(EventMsg::TurnStarted(TurnStartedEvent {
            turn_attribution: None,
            turn_id: turn_id.clone(),
            root_turn_id: Some(turn_id.clone()),
            trace_id: None,
            started_at: Some(started_at_sec),
            model_context_window: None,
        }));
        let user_msg_rollout = RolloutItem::EventMsg(EventMsg::UserMessage(UserMessageEvent {
            client_id: client_user_message_id.clone(),
            message: prompt.clone(),
            ..UserMessageEvent::default()
        }));
        append_and_index(
            &rollout_path,
            &state_db,
            &meta_for_task,
            &[turn_started_rollout, user_msg_rollout],
        )
        .await;

        let user_item_id = format!("user-{}", uuid::Uuid::now_v7());
        let user_payload = ThreadItemPayload::UserMessage {
            id: user_item_id,
            client_id: client_user_message_id,
            spilled_path: None,
            content: user_input,
        };
        outgoing
            .send_server_notification(ServerNotification::ItemStarted(
                ItemStartedNotification::new(
                    thread_id_str.clone(),
                    turn_id.clone(),
                    user_payload.clone(),
                    started_at_ms,
                ),
            ))
            .await;
        outgoing
            .send_server_notification(ServerNotification::ItemCompleted(
                ItemCompletedNotification::new(
                    thread_id_str.clone(),
                    turn_id.clone(),
                    user_payload,
                    Some(started_at_ms),
                    started_at_ms,
                ),
            ))
            .await;

        let (event_tx, mut event_rx) = mpsc::unbounded_channel::<ExternalRunnerEvent>();
        let outgoing_stream = Arc::clone(&outgoing);
        let state_db_stream = Arc::clone(&state_db);
        let rollout_path_stream = rollout_path.clone();
        let meta_stream = meta_for_task.clone();
        let thread_id_stream = thread_id_str.clone();
        let turn_id_stream = turn_id.clone();

        let stream_task = tokio::spawn(async move {
            let mut started_items: HashSet<String> = HashSet::new();
            let mut last_agent_message: Option<String> = None;

            while let Some(ev) = event_rx.recv().await {
                match ev {
                    ExternalRunnerEvent::ItemDelta {
                        item_id,
                        kind,
                        delta,
                        ..
                    } => {
                        let now_ms = Utc::now().timestamp_millis();
                        if started_items.insert(item_id.clone()) {
                            let payload = if kind == "reasoning" {
                                ThreadItemPayload::Reasoning {
                                    id: item_id.clone(),
                                    summary: Vec::new(),
                                    content: Vec::new(),
                                }
                            } else {
                                ThreadItemPayload::AgentMessage {
                                    moderation: None,
                                    id: item_id.clone(),
                                    text: String::new(),
                                    phase: None,
                                    memory_citation: None,
                                    delivery: None,
                                    questions: None,
                                }
                            };
                            outgoing_stream
                                .send_server_notification(ServerNotification::ItemStarted(
                                    ItemStartedNotification::new(
                                        thread_id_stream.clone(),
                                        turn_id_stream.clone(),
                                        payload,
                                        now_ms,
                                    ),
                                ))
                                .await;
                        }
                        if kind == "reasoning" {
                            outgoing_stream
                                .send_server_notification(ServerNotification::ReasoningTextDelta(
                                    ReasoningTextDeltaNotification {
                                        thread_id: thread_id_stream.clone(),
                                        turn_id: turn_id_stream.clone(),
                                        item_id,
                                        delta,
                                        content_index: 0,
                                    },
                                ))
                                .await;
                        } else {
                            outgoing_stream
                                .send_server_notification(ServerNotification::AgentMessageDelta(
                                    AgentMessageDeltaNotification {
                                        thread_id: thread_id_stream.clone(),
                                        turn_id: turn_id_stream.clone(),
                                        item_id,
                                        delta,
                                    },
                                ))
                                .await;
                        }
                    }
                    ExternalRunnerEvent::ItemCompleted { item, .. } => {
                        let now_ms = Utc::now().timestamp_millis();
                        let item_type = item
                            .get("type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("agent_message");
                        let item_id = item
                            .get("id")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("item-{}", uuid::Uuid::now_v7()));
                        let text = item
                            .get("text")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_string();

                        if item_type == "reasoning" {
                            let payload = ThreadItemPayload::Reasoning {
                                id: item_id,
                                summary: Vec::new(),
                                content: vec![text.clone()],
                            };
                            outgoing_stream
                                .send_server_notification(ServerNotification::ItemCompleted(
                                    ItemCompletedNotification::new(
                                        thread_id_stream.clone(),
                                        turn_id_stream.clone(),
                                        payload,
                                        Some(started_at_ms),
                                        now_ms,
                                    ),
                                ))
                                .await;
                            let rollout_item = RolloutItem::EventMsg(EventMsg::AgentReasoning(
                                AgentReasoningEvent { text },
                            ));
                            append_and_index(
                                &rollout_path_stream,
                                &state_db_stream,
                                &meta_stream,
                                &[rollout_item],
                            )
                            .await;
                        } else {
                            last_agent_message = Some(text.clone());
                            let payload = ThreadItemPayload::AgentMessage {
                                moderation: None,
                                id: item_id,
                                text: text.clone(),
                                phase: None,
                                memory_citation: None,
                                delivery: None,
                                questions: None,
                            };
                            outgoing_stream
                                .send_server_notification(ServerNotification::ItemCompleted(
                                    ItemCompletedNotification::new(
                                        thread_id_stream.clone(),
                                        turn_id_stream.clone(),
                                        payload,
                                        Some(started_at_ms),
                                        now_ms,
                                    ),
                                ))
                                .await;
                            let rollout_item =
                                RolloutItem::EventMsg(EventMsg::AgentMessage(AgentMessageEvent {
                                    moderation: None,
                                    message: text,
                                    phase: None,
                                    memory_citation: None,
                                    delivery: None,
                                    questions: None,
                                }));
                            append_and_index(
                                &rollout_path_stream,
                                &state_db_stream,
                                &meta_stream,
                                &[rollout_item],
                            )
                            .await;
                        }
                    }
                    _ => {}
                }
            }
            last_agent_message
        });

        let run_result = external_backend
            .run_turn(
                Some(state_db.as_ref()),
                thread_id,
                turn_id.clone(),
                prompt,
                cwd,
                model,
                event_tx,
            )
            .await;

        let last_agent_message = stream_task.await.ok().flatten();
        let completed_at_utc = Utc::now();
        let completed_at_sec = completed_at_utc.timestamp();
        let duration_ms = (completed_at_utc.timestamp_millis() - started_at_ms).max(0);

        let (status, turn_error, rollout_error) = match run_result {
            Ok(ExternalRunnerEvent::TurnCompleted { stop_reason, .. }) => {
                if stop_reason.as_deref() == Some("interrupted") {
                    (TurnStatus::Interrupted, None, None)
                } else {
                    (TurnStatus::Completed, None, None)
                }
            }
            Ok(ExternalRunnerEvent::TurnFailed { error, .. }) => {
                let err_event = ErrorEvent {
                    message: error.clone(),
                    codex_error_info: None,
                    misalignment: None,
                    rejected_audio_file_ids: Vec::new(),
                };
                (
                    TurnStatus::Failed,
                    Some(TurnError {
                        message: error,
                        codex_error_info: None,
                        additional_details: None,
                        misalignment: None,
                    }),
                    Some(err_event),
                )
            }
            Ok(other) => {
                let msg = format!("unexpected external runner event: {other:?}");
                (
                    TurnStatus::Failed,
                    Some(TurnError {
                        message: msg.clone(),
                        codex_error_info: None,
                        additional_details: None,
                        misalignment: None,
                    }),
                    Some(ErrorEvent {
                        message: msg,
                        codex_error_info: None,
                        misalignment: None,
                        rejected_audio_file_ids: Vec::new(),
                    }),
                )
            }
            Err(err) => {
                let msg = err.to_string();
                (
                    TurnStatus::Failed,
                    Some(TurnError {
                        message: msg.clone(),
                        codex_error_info: None,
                        additional_details: None,
                        misalignment: None,
                    }),
                    Some(ErrorEvent {
                        message: msg,
                        codex_error_info: None,
                        misalignment: None,
                        rejected_audio_file_ids: Vec::new(),
                    }),
                )
            }
        };

        let turn_complete_rollout =
            RolloutItem::EventMsg(EventMsg::TurnComplete(TurnCompleteEvent {
                root_turn_id: Some(turn_id.clone()),
                turn_id: turn_id.clone(),
                last_agent_message,
                error: rollout_error,
                started_at: Some(started_at_sec),
                completed_at: Some(completed_at_sec),
                duration_ms: Some(duration_ms),
                time_to_first_token_ms: None,
            }));
        append_and_index(
            &rollout_path,
            &state_db,
            &meta_for_task,
            &[turn_complete_rollout],
        )
        .await;

        let completed_turn = Turn {
            id: turn_id,
            root_turn_id: None,
            items: Vec::new(),
            items_view: TurnItemsView::Full,
            status,
            error: turn_error,
            started_at: Some(started_at_sec),
            completed_at: Some(completed_at_sec),
            duration_ms: Some(duration_ms),
        };
        outgoing
            .send_server_notification(ServerNotification::TurnCompleted(
                TurnCompletedNotification {
                    thread_id: thread_id_str.clone(),
                    turn: completed_turn,
                },
            ))
            .await;
        outgoing
            .send_server_notification(ServerNotification::ThreadStatusChanged(
                ThreadStatusChangedNotification {
                    thread_id: thread_id_str,
                    status: ThreadStatus::Idle,
                },
            ))
            .await;
    });

    Ok(TurnStartResponse { turn: initial_turn })
}

async fn append_and_index(
    rollout_path: &Path,
    state_db: &StateRuntime,
    meta: &codex_state::ThreadMetadata,
    items: &[RolloutItem],
) {
    for item in items {
        if let Err(err) = append_rollout_item_to_path(rollout_path, item).await {
            warn!(path = %rollout_path.display(), error = %err, "failed to append gemini-web rollout item");
        }
    }
    if let Err(err) = state_db
        .apply_rollout_items(Box::new(meta.clone()), items, None, Some(Utc::now()))
        .await
    {
        warn!(thread_id = %meta.id, error = %err, "failed to index gemini-web rollout items");
    }
}

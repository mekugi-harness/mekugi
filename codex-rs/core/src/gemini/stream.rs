//! A Gemini exchange can suspend on an out-of-band Devbox call. Yield it as
//! a regular model tool step. The next sample returns the native tool output
//! to that very call instead of making a second Google request.
use super::adapter::Worker;
use super::state_error;
use crate::BackgroundTerminalInfo;
use crate::TurnContext;
use crate::context::ContextualUserFragment;
use crate::context::InternalContextSource;
use crate::context::InternalModelContextFragment;
use crate::context_manager::is_instruction_turn_boundary;
use crate::context_manager::is_user_turn_boundary;
use crate::context_manager::sampled_through;
use crate::session::session::Session;
use codex_api::ApiError;
use codex_api::ResponseEvent;
use codex_api::ResponseStream;
use codex_code_mode::CellId;
use codex_code_mode::devbox::Call;
use codex_code_mode::devbox::Reply;
use codex_code_mode::devbox::Responder;
use codex_code_mode::devbox::TurnSocket;
use codex_history::ResponseItemEnvelope;
use codex_protocol::error::CodexErr;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::error::Result;
use codex_protocol::models::AgentMessageInputContent;
use codex_protocol::models::ContentItem;
use codex_protocol::models::MessagePhase;
use codex_protocol::models::ReasoningItemReasoningSummary;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::WarningEvent;
use codex_protocol::request_user_input::RequestUserInputArgs;
use codex_protocol::request_user_input::RequestUserInputQuestion;
use codex_protocol::request_user_input::RequestUserInputQuestionOption;
use codex_state::ExternalBackend;
use codex_state::StateRuntime;
use codex_utils_string::truncate_middle_with_marker;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::sync::Arc;
use std::sync::Mutex;
use tokio::sync::mpsc;
use uuid::Uuid;

type Events = mpsc::Sender<std::result::Result<ResponseEvent, ApiError>>;

#[derive(Default)]
pub(crate) struct Uploads(pub Mutex<Vec<(String, Arc<str>)>>);

#[derive(Default)]
struct UndeliveredNotices(Mutex<Vec<ResponseItem>>);

pub(crate) struct Yielded(pub String, pub String);

pub(crate) struct Transport {
    socket: Option<Arc<TurnSocket>>,
    session: Arc<Session>,
    turn: Arc<TurnContext>,
    db: Arc<StateRuntime>,
    pending: Arc<Mutex<Option<Pending>>>,
    binding: ExternalBackend,
}

struct Pending {
    worker: Worker,
    call_id: String,
    responder: Responder,
    reply: Option<Reply>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Frame {
    Ready,
    Cursor { cursor: String },
    Thought { text: String },
    Text { text: String },
    Revision { previous: String, text: String },
    Confirm { title: String, options: Vec<String> },
    Notice { message: String },
    Done,
}

impl Transport {
    #[tracing::instrument(skip_all)]
    pub(crate) async fn new(session: &Arc<Session>, turn: &Arc<TurnContext>) -> Result<Self> {
        let db = session
            .state_db()
            .ok_or_else(|| CodexErr::Fatal("Gemini Web needs thread storage.".into()))?;
        let settings = &turn.config.gemini_web;
        let account_id = settings
            .account_id
            .clone()
            .ok_or_else(|| CodexErr::InvalidRequest("Missing Gemini account.".into()))?;
        let binding = ExternalBackend {
            account_id,
            workspace_context: settings.workspace_context.unwrap_or(true),
            mode: settings.mode.unwrap_or_default().as_str().to_string(),
            cursor: None,
        };
        db.bind_external_backend(session.thread_id, &binding)
            .await
            .map_err(state_error)?;
        Ok(Self {
            socket: None,
            session: Arc::clone(session),
            turn: Arc::clone(turn),
            db,
            binding,
            pending: Arc::default(),
        })
    }

    /// Use the native sampling watermark, including after cold resume. A
    /// rollover clears the cursor, so its new preload is sent in full.
    #[tracing::instrument(skip_all)]
    pub(crate) async fn prepare_input(
        &mut self,
        items: &mut Vec<ResponseItemEnvelope>,
    ) -> Result<()> {
        self.binding = self
            .db
            .external_backend(self.session.thread_id)
            .await
            .map_err(state_error)?
            .ok_or_else(|| CodexErr::Fatal("Gemini Web binding disappeared.".into()))?;
        let suspended = self.is_suspended();
        retain_unsampled_items(
            items,
            &self.turn.sub_id,
            suspended,
            self.binding.cursor.is_some(),
            self.binding.workspace_context,
        );
        if suspended {
            return Ok(());
        }
        // Bind only for context-enabled provider requests. A steer or retry
        // replaces the socket, invalidating all previous calls and handles.
        self.socket = None;
        if !self.binding.workspace_context {
            return Ok(());
        }
        let socket = TurnSocket::bind()?;
        let ticket = socket.ticket().simple();
        self.socket = Some(Arc::new(socket));
        let position = items
            .iter()
            .position(is_instruction_turn_boundary)
            .or_else(|| items.iter().rposition(|entry| entry.item.is_user_message()))
            .unwrap_or(items.len());
        let active_cells = self.session.services.code_mode_service.active_cell_ids();
        let active_processes = self.session.list_background_terminals().await;
        let fragment = InternalModelContextFragment::new(
            InternalContextSource::from_static("devbox"),
            devbox_context_text(&ticket.to_string(), &active_cells, &active_processes),
        );
        let item: ResponseItem = ContextualUserFragment::into(fragment);
        items.insert(position, item.into());
        Ok(())
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn open(
        &self,
        mut input: Vec<&ResponseItem>,
        model: &str,
    ) -> Result<ResponseStream> {
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let resumed = pending.is_some();
        let worker = if let Some(mut previous) = pending {
            let mut reply = previous
                .reply
                .ok_or_else(|| CodexErr::Fatal("Missing native Devbox result.".into()))?;
            let mut notices = take_undelivered_notices(&self.session);
            notices.extend(
                input
                    .into_iter()
                    .filter(|item| is_request_input_item(item))
                    .cloned(),
            );
            append_midturn_notices(&mut reply.text, &notices);
            if let Err(err) = previous.responder.respond(reply).await {
                stash_undelivered_notices(&self.session, notices);
                if matches!(
                    err.kind(),
                    ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::TimedOut
                ) {
                    // The Devbox caller timed out or disconnected while the native
                    // tool ran. Keep the live Gemini stream and turn socket open so
                    // Gemini can handle the tool timeout and continue the turn.
                    tracing::warn!(
                        %err,
                        "Devbox caller disconnected before reply; continuing stream"
                    );
                } else {
                    return Err(CodexErr::Fatal(format!("Devbox reply failed: {err}")));
                }
            }
            previous.worker.notify(json!({"tool": false})).await?;
            previous.worker
        } else {
            let files = self
                .turn
                .extension_data
                .remove::<Uploads>()
                .map(|files| {
                    std::mem::take(
                        &mut *files
                            .0
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner),
                    )
                })
                .unwrap_or_default();
            let carried = take_undelivered_notices(&self.session);
            // Pass the real request items, not the top-level model instructions,
            // tool definitions, copied prompts or a transcript reconstructed from disk.
            input.retain(|item| is_request_input_item(item));
            let merged_input = merge_undelivered_notices(&carried, &input);
            let effort = (self.binding.mode == "chat")
                .then(|| {
                    self.turn
                        .reasoning_effort()
                        .cloned()
                        .map(super::clamp_chat_effort)
                })
                .flatten();
            match Worker::start(json!({
                "op": "stream",
                "accountId": self.binding.account_id,
                "cursor": self.binding.cursor,
                "model": model,
                "mode": self.binding.mode,
                "effort": effort,
                "input": merged_input,
                "files": files,
                "media": {
                    "dir": crate::exec_env::session_tmp_path(self.session.session_id()),
                    "limit": codex_utils_image::RetainedImages::LIMIT,
                },
            }))
            .await
            {
                Ok(worker) => worker,
                Err(err) => {
                    stash_undelivered_notices(&self.session, carried);
                    return Err(err);
                }
            }
        };
        let (tx, rx_event) = mpsc::channel(64);
        let mut stream = Step {
            session: Arc::clone(&self.session),
            turn: Arc::clone(&self.turn),
            db: Arc::clone(&self.db),
            binding: self.binding.clone(),
            pending: Arc::clone(&self.pending),
            tx: tx.clone(),
            active: None,
        };
        let socket = self.socket.clone();
        tokio::spawn(async move {
            tokio::select! {
                biased;
                () = tx.closed() => (),
                result = stream.run(worker, socket, resumed) => if let Err(err) = result {
                    let api_err = match err.details() {
                        CodexErrorDetails::Stream(message) => ApiError::Stream(message.clone()),
                        _ => ApiError::InvalidRequest {
                            message: err.to_string(),
                        },
                    };
                    let _ = tx.send(Err(api_err)).await;
                }
            }
        });
        Ok(ResponseStream {
            rx_event,
            upstream_request_id: None,
            routing_affinity: None,
            interrupt: None,
        })
    }

    pub(crate) fn is_suspended(&self) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    pub(crate) fn first_request_guidance(&self) -> Option<String> {
        if self.is_suspended() || !self.binding.workspace_context || self.binding.cursor.is_some() {
            return None;
        }
        let mut helper_guidance = self
            .turn
            .initial_environments
            .primary()
            .filter(|environment| !environment.environment().is_remote())
            .and_then(|environment| {
                crate::exec_env::create_env(
                    environment.shell_environment_policy(),
                    /*thread_id*/ None,
                )
                .remove("PATH")
            })
            .map_or_else(String::new, |path| {
                crate::mekugi_guidance::shell_guidance(path.as_ref())
            });
        if self
            .turn
            .initial_environments
            .primary()
            .is_some_and(|environment| {
                crate::shell_guard::active(&self.turn, environment.environment().is_remote())
            })
        {
            helper_guidance.push_str(
                "\n\nUse `sudo` without `-n` or `--non-interactive` when authentication may be needed.",
            );
        }
        Some(super::guidance::render_first_request_guidance_for_mode(
            &helper_guidance,
            &self.binding.mode,
        ))
    }

    /// Capture the native result before the detached prompt can replace
    /// repeated output with a reference to an earlier item.
    pub(crate) fn capture_result(&self, item: &ResponseItem) {
        let (ResponseItem::CustomToolCallOutput {
            call_id, output, ..
        }
        | ResponseItem::FunctionCallOutput {
            call_id: Some(call_id),
            output,
            ..
        }) = item
        else {
            return;
        };
        let mut suspended = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pending) = suspended.as_mut()
            && pending.call_id == *call_id
        {
            pending.reply = Some(Reply {
                text: output.body.to_text().unwrap_or_default(),
                success: output.success.unwrap_or(true),
                yielded: self
                    .turn
                    .extension_data
                    .remove::<Yielded>()
                    .filter(|cell| cell.0 == *call_id)
                    .map(|cell| cell.1.clone()),
            });
        }
    }
}

struct Step {
    session: Arc<Session>,
    turn: Arc<TurnContext>,
    db: Arc<StateRuntime>,
    binding: ExternalBackend,
    pending: Arc<Mutex<Option<Pending>>>,
    tx: Events,
    active: Option<ResponseItem>,
}

impl Step {
    async fn emit(&self, event: ResponseEvent) -> Result<()> {
        self.tx
            .send(Ok(event))
            .await
            .map_err(|_| CodexErr::TurnAborted)
    }

    #[tracing::instrument(skip_all)]
    async fn run(
        &mut self,
        mut worker: Worker,
        socket: Option<Arc<TurnSocket>>,
        mut ready: bool,
    ) -> Result<()> {
        let response_id = format!("resp_{}", Uuid::new_v4().simple());
        self.emit(ResponseEvent::Created {
            response_id: Some(response_id.clone()),
        })
        .await?;
        let accept = async {
            match socket {
                Some(socket) => socket.accept().await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(accept);
        let mut pending_cursor: Option<String> = None;
        let mut cursor_committed = false;
        let end_turn = loop {
            let frame = tokio::select! {
                request = &mut accept, if ready => {
                    let (call, responder) = request?;
                    if let Some(cursor) = pending_cursor.take() {
                        self.persist_cursor(cursor).await?;
                    }
                    worker.notify(json!({"tool": true})).await?;
                    self.finish_item(MessagePhase::Commentary).await?;
                    let call_id = format!("call_{}", Uuid::new_v4().simple());
                    let mut item = tool_item(call, call_id.clone());
                    self.session.assign_missing_response_item_id(&mut item);
                    *self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                        Some(Pending { worker, call_id, responder, reply: None });
                    self.emit(ResponseEvent::OutputItemAdded(item.clone())).await?;
                    self.emit(ResponseEvent::OutputItemDone(item)).await?;
                    break false;
                }
                frame = worker.read::<Frame>() => frame?,
            };
            match frame {
                Frame::Ready => ready = true,
                Frame::Cursor { cursor } => {
                    if cursor_committed {
                        self.persist_cursor(cursor).await?;
                    } else {
                        pending_cursor = Some(cursor);
                    }
                }
                Frame::Thought { text } => self.delta(text, /*thought*/ true).await?,
                Frame::Text { text } => {
                    cursor_committed = true;
                    if let Some(cursor) = pending_cursor.take() {
                        self.persist_cursor(cursor).await?;
                    }
                    self.delta(text, /*thought*/ false).await?;
                }
                Frame::Revision { previous, text } => {
                    cursor_committed = true;
                    if let Some(cursor) = pending_cursor.take() {
                        self.persist_cursor(cursor).await?;
                    }
                    if let Some(ResponseItem::Message { content, .. }) = &mut self.active
                        && let Some(ContentItem::OutputText { text: current, .. }) =
                            content.first_mut()
                        && current.ends_with(&previous)
                    {
                        current.truncate(current.len() - previous.len());
                        current.push_str(&text);
                    } else {
                        // A tool or thought already closed that commentary.
                        self.delta(text, /*thought*/ false).await?;
                    }
                }
                Frame::Notice { message } => {
                    self.session
                        .send_event(&self.turn, EventMsg::Warning(WarningEvent { message }))
                        .await
                }
                Frame::Confirm { title, options } => {
                    cursor_committed = true;
                    if let Some(cursor) = pending_cursor.take() {
                        self.persist_cursor(cursor).await?;
                    }
                    let choice = self.confirm(title, options).await;
                    worker.notify(json!({"choice": choice})).await?;
                }
                Frame::Done => {
                    if let Some(cursor) = pending_cursor.take() {
                        self.persist_cursor(cursor).await?;
                    }
                    self.finish_item(MessagePhase::FinalAnswer).await?;
                    break true;
                }
            }
        };
        self.emit(ResponseEvent::Completed {
            response_id,
            token_usage: None,
            usage_metadata: None,
            reasoning_removals: None,
            end_turn: Some(end_turn),
        })
        .await
    }

    async fn persist_cursor(&mut self, cursor: String) -> Result<()> {
        self.db
            .update_external_cursor(self.session.thread_id, &self.binding, Some(&cursor))
            .await
            .map_err(state_error)?;
        self.binding.cursor = Some(cursor);
        Ok(())
    }

    async fn delta(&mut self, delta: String, thought: bool) -> Result<()> {
        if delta.is_empty() {
            return Ok(());
        }
        if self
            .active
            .as_ref()
            .is_some_and(|item| matches!(item, ResponseItem::Reasoning { .. }) != thought)
        {
            self.finish_item(MessagePhase::Commentary).await?;
        }
        if self.active.is_none() {
            let mut item = if thought {
                ResponseItem::Reasoning {
                    id: None,
                    summary: vec![],
                    content: None,
                    encrypted_content: None,
                    internal_chat_message_metadata_passthrough: None,
                }
            } else {
                ResponseItem::Message {
                    id: None,
                    role: "assistant".into(),
                    content: vec![],
                    status: None,
                    encrypted_content: None,
                    phase: None,
                    internal_chat_message_metadata_passthrough: None,
                }
            };
            self.session.assign_missing_response_item_id(&mut item);
            self.emit(ResponseEvent::OutputItemAdded(item.clone()))
                .await?;
            if thought {
                self.emit(ResponseEvent::ReasoningSummaryPartAdded { summary_index: 0 })
                    .await?;
            }
            self.active = Some(item);
        }
        let event = match self.active.as_mut() {
            Some(ResponseItem::Reasoning { summary, .. }) => {
                if let Some(ReasoningItemReasoningSummary::SummaryText { text }) =
                    summary.first_mut()
                {
                    text.push_str(&delta);
                } else {
                    summary.push(ReasoningItemReasoningSummary::SummaryText {
                        text: delta.clone(),
                    });
                }
                ResponseEvent::ReasoningSummaryDelta {
                    delta,
                    summary_index: 0,
                }
            }
            Some(ResponseItem::Message { content, .. }) => {
                if let Some(ContentItem::OutputText { text, .. }) = content.first_mut() {
                    text.push_str(&delta);
                } else {
                    content.push(ContentItem::OutputText {
                        text: delta.clone(),
                        annotations: None,
                        logprobs: None,
                    });
                }
                ResponseEvent::OutputTextDelta(delta)
            }
            _ => unreachable!("only provider text and reasoning stream"),
        };
        self.emit(event).await
    }

    async fn finish_item(&mut self, phase: MessagePhase) -> Result<()> {
        if let Some(mut item) = self.active.take() {
            if let ResponseItem::Message { phase: value, .. } = &mut item {
                *value = Some(phase);
            }
            self.emit(ResponseEvent::OutputItemDone(item)).await?;
        }
        Ok(())
    }

    async fn confirm(&self, title: String, options: Vec<String>) -> Option<usize> {
        let id = Uuid::new_v4().to_string();
        let question = RequestUserInputQuestion {
            id: id.clone(),
            header: Some("Gemini Web".into()),
            question: title,
            is_other: false,
            is_secret: false,
            options: Some(
                options
                    .into_iter()
                    .map(|label| RequestUserInputQuestionOption {
                        label,
                        description: None,
                        preview: None,
                        recommended: false,
                    })
                    .collect(),
            ),
        };
        self.session
            .request_user_input(
                &self.turn,
                id,
                RequestUserInputArgs {
                    questions: vec![question],
                    is_blocking: true,
                    auto_resolution_ms: None,
                },
            )
            .await?
            .response
            .answers
            .first()?
            .choice
    }
}

fn hook_additional_context_text(item: &ResponseItem) -> Option<&str> {
    let ResponseItem::Message {
        role,
        content,
        internal_chat_message_metadata_passthrough: Some(meta),
        ..
    } = item
    else {
        return None;
    };
    if role != "developer"
        || !meta.content_item_kinds.as_ref().is_some_and(|kinds| {
            kinds
                .iter()
                .any(|kind| kind.0 == "hooks.additional_context")
        })
    {
        return None;
    }
    match content.as_slice() {
        [ContentItem::InputText { text }] => Some(text.as_str()),
        _ => None,
    }
}

fn tool_item(call: Call, call_id: String) -> ResponseItem {
    let (name, arguments) = match call {
        Call::Exec { input, .. } => {
            return ResponseItem::CustomToolCall {
                id: None,
                call_id,
                status: None,
                name: codex_code_mode::PUBLIC_TOOL_NAME.into(),
                namespace: None,
                input,
                encrypted_content: None,
                internal_chat_message_metadata_passthrough: None,
            };
        }
        Call::Wait {
            cell_id,
            yield_time_ms,
            max_tokens,
            terminate,
            ..
        } => (
            codex_code_mode::WAIT_TOOL_NAME,
            json!({"cell_id": cell_id, "yield_time_ms": yield_time_ms, "max_tokens": max_tokens, "terminate": terminate}),
        ),
    };
    ResponseItem::FunctionCall {
        id: None,
        call_id,
        status: None,
        name: name.into(),
        namespace: None,
        arguments: arguments.to_string(),
        encrypted_content: None,
        encrypted_function_args: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

fn retain_unsampled_items(
    items: &mut Vec<ResponseItemEnvelope>,
    turn_id: &str,
    suspended: bool,
    has_cursor: bool,
    workspace_context: bool,
) {
    let through = (suspended || has_cursor).then(|| sampled_through(items));
    // Compare with the last sampled batch, not every historical value:
    // a hook that changes A -> B -> A must restore A. Never seed a new chat
    // from a previous remote cursor.
    let mut seen_hook_contexts = HashSet::new();
    if let Some(through) = through {
        for entry in items.iter().rev() {
            if entry
                .metadata
                .as_ref()
                .and_then(|m| m.history_sequence)
                .is_none_or(|seq| seq > through)
            {
                continue;
            }
            if let Some(text) = hook_additional_context_text(&entry.item) {
                seen_hook_contexts.insert(text.to_owned());
            } else if !seen_hook_contexts.is_empty() {
                break;
            }
        }
    }
    items.retain(|entry| {
        // The remote already has its own response. A prior failed request
        // can be newer than the sampling watermark; never resubmit it.
        // Unsampled inter-agent messages may carry an earlier turn id (e.g.
        // queued at turn end or shutdown) and must still be delivered.
        if matches!(&entry.item, ResponseItem::Message { role, .. } if role == "assistant")
            || (!matches!(&entry.item, ResponseItem::AgentMessage { .. })
                && is_instruction_turn_boundary(entry)
                && entry.item.turn_id().is_some_and(|id| id != turn_id))
        {
            return false;
        }
        if suspended && !is_request_input_item(&entry.item) {
            return false;
        }
        if through.is_some_and(|through| {
            entry
                .metadata
                .as_ref()
                .and_then(|m| m.history_sequence)
                .is_none_or(|n| n <= through)
        }) {
            return false;
        }
        // Hooks still execute on resume, but unchanged hook guidance that
        // Google already received in this remote conversation is omitted.
        if let Some(text) = hook_additional_context_text(&entry.item) {
            return seen_hook_contexts.insert(text.to_owned());
        }
        true
    });
    if !workspace_context {
        // Omit ambient context, not the user's explicit attachments, reload
        // selection or wake-up. Use native attribution, never text matching.
        items.retain(|entry| {
            is_instruction_turn_boundary(entry)
                || crate::context::is_selected_skill_context(entry)
                || matches!(&entry.item,
                    ResponseItem::FunctionCallOutput { call_id: None, namespace: Some(ns), .. }
                    if ns == "context")
                || matches!(&entry.item,
                    ResponseItem::Message { internal_chat_message_metadata_passthrough: Some(meta), .. }
                    if meta.content_item_kinds.as_ref().is_some_and(|kinds| kinds.iter().any(|kind| kind.0 == "scheduled_wakeup.internal_context")))
        });
    }
}

fn take_undelivered_notices(session: &Session) -> Vec<ResponseItem> {
    session
        .services
        .thread_extension_data
        .remove::<UndeliveredNotices>()
        .map(|stored| {
            std::mem::take(
                &mut *stored
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
        })
        .unwrap_or_default()
}

fn stash_undelivered_notices(session: &Session, notices: Vec<ResponseItem>) {
    if notices.is_empty() {
        return;
    }
    session
        .services
        .thread_extension_data
        .get_or_init(UndeliveredNotices::default)
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .extend(notices);
}

pub(super) fn clear_undelivered_notices(session: &Session) {
    let _ = session
        .services
        .thread_extension_data
        .remove::<UndeliveredNotices>();
}

fn merge_undelivered_notices<'a>(
    carried: &'a [ResponseItem],
    input: &[&'a ResponseItem],
) -> Vec<&'a ResponseItem> {
    if carried.is_empty() {
        return input.to_vec();
    }
    let insert_at = input
        .iter()
        .position(|item| is_user_turn_boundary(item))
        .unwrap_or(input.len());
    let mut merged = Vec::with_capacity(carried.len() + input.len());
    merged.extend_from_slice(&input[..insert_at]);
    merged.extend(carried.iter());
    merged.extend_from_slice(&input[insert_at..]);
    merged
}

fn is_request_input_item(item: &ResponseItem) -> bool {
    matches!(
        item,
        ResponseItem::Message { .. }
            | ResponseItem::AgentMessage { .. }
            | ResponseItem::FunctionCallOutput { call_id: None, .. }
    )
}

fn format_agent_message(
    author: &str,
    recipient: &str,
    content: &[AgentMessageInputContent],
) -> Option<String> {
    let mut parts = Vec::new();
    for part in content {
        if let AgentMessageInputContent::InputText { text } = part
            && !text.is_empty()
        {
            parts.push(text.as_str());
        }
    }
    if parts.is_empty() {
        return None;
    }
    let body = parts.join("\n\n");
    let header = match (author.is_empty(), recipient.is_empty()) {
        (false, false) => format!("Agent message from {author} to {recipient}:"),
        (false, true) => format!("Agent message from {author}:"),
        (true, false) => format!("Agent message to {recipient}:"),
        (true, true) => "Agent message:".to_string(),
    };
    Some(format!("{header}\n{body}"))
}

fn append_midturn_notices<'a>(
    reply_text: &mut String,
    input: impl IntoIterator<Item = &'a ResponseItem>,
) {
    let mut parts: Vec<std::borrow::Cow<'_, str>> = Vec::new();
    for item in input {
        match item {
            ResponseItem::Message { content, .. } => {
                for part in content {
                    if let ContentItem::InputText { text } | ContentItem::OutputText { text, .. } =
                        part
                        && !text.is_empty()
                    {
                        parts.push(std::borrow::Cow::Borrowed(text.as_str()));
                    }
                }
            }
            ResponseItem::AgentMessage {
                author,
                recipient,
                content,
                ..
            } => {
                if let Some(text) = format_agent_message(author, recipient, content) {
                    parts.push(std::borrow::Cow::Owned(text));
                }
            }
            ResponseItem::FunctionCallOutput {
                call_id: None,
                output,
                ..
            } => {
                if let Some(text) = output.body.to_text()
                    && !text.is_empty()
                {
                    parts.push(std::borrow::Cow::Owned(text));
                }
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        return;
    }
    if !reply_text.is_empty() {
        reply_text.push_str("\n\n");
    }
    reply_text.push_str(&parts.join("\n\n"));
}

fn devbox_context_text(
    ticket: &str,
    active_cells: &[CellId],
    active_processes: &[BackgroundTerminalInfo],
) -> String {
    let mut text = format!(
        "Start every Mekugi Devbox exec this turn with:\n// @exec: {{\"receipt\":\"{ticket}\"}}\nFor wait pass ticket \"{ticket}\"."
    );
    if !active_cells.is_empty() {
        let mut cell_ids: Vec<&str> = active_cells.iter().map(CellId::as_str).collect();
        cell_ids.sort_unstable();
        let _ = write!(text, "\nActive cells: {}", cell_ids.join(", "));
    }
    if !active_processes.is_empty() {
        // Bound command and path text across all rows so long commands stay compact.
        let field_bytes = (4096 / (2 * active_processes.len())).clamp(64, 256);
        text.push_str("\nActive processes:");
        for process in active_processes {
            let cmd = sanitize_devbox_field(&process.command, field_bytes);
            let cwd =
                sanitize_devbox_field(&process.cwd.inferred_native_path_string(), field_bytes);
            let _ = write!(text, "\n- session {} ({cwd}): {cmd}", process.process_id);
        }
    }
    text
}

fn sanitize_devbox_field(value: &str, max_bytes: usize) -> String {
    let collapsed = value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('<', "\\u003c");
    truncate_middle_with_marker(&collapsed, max_bytes, "…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use codex_history::CodexHarnessMetadata;
    use codex_protocol::models::FunctionCallOutputPayload;
    use pretty_assertions::assert_eq;

    fn text_message(
        role: &str,
        text: &str,
        seq: u64,
        sampled: Option<u64>,
    ) -> ResponseItemEnvelope {
        ResponseItemEnvelope {
            item: ResponseItem::Message {
                id: None,
                role: role.into(),
                content: vec![ContentItem::InputText { text: text.into() }],
                status: None,
                encrypted_content: None,
                phase: None,
                internal_chat_message_metadata_passthrough: None,
            },
            metadata: Some(CodexHarnessMetadata {
                history_sequence: Some(seq),
                sampled_through_sequence: sampled,
                ..Default::default()
            }),
        }
    }

    #[test]
    fn suspended_prepare_retains_only_unsampled_midturn_messages_without_cursor() {
        let mut items = vec![
            text_message("user", "initial prompt", 1, Some(0)),
            ResponseItemEnvelope {
                item: ResponseItem::CustomToolCall {
                    id: None,
                    call_id: "call_1".into(),
                    status: None,
                    name: "exec".into(),
                    namespace: None,
                    input: "text('ok')".into(),
                    encrypted_content: None,
                    internal_chat_message_metadata_passthrough: None,
                },
                metadata: Some(CodexHarnessMetadata {
                    history_sequence: Some(2),
                    sampled_through_sequence: Some(1),
                    ..Default::default()
                }),
            },
            text_message("developer", "Git: main advanced", 3, Some(1)),
            text_message(
                "user",
                "<codex_internal_context source=\"command_sessions\">\n{\"exit_code\":0}\n</codex_internal_context>",
                4,
                Some(1),
            ),
            ResponseItemEnvelope {
                item: ResponseItem::CustomToolCallOutput {
                    id: None,
                    call_id: "call_1".into(),
                    name: None,
                    output: FunctionCallOutputPayload::from_text("ok".into()),
                    internal_chat_message_metadata_passthrough: None,
                },
                metadata: Some(CodexHarnessMetadata {
                    history_sequence: Some(5),
                    sampled_through_sequence: Some(1),
                    ..Default::default()
                }),
            },
            text_message("assistant", "prior commentary", 6, Some(1)),
        ];

        retain_unsampled_items(
            &mut items, "turn_1", /*suspended*/ true, /*has_cursor*/ false,
            /*workspace_context*/ true,
        );

        let texts: Vec<&str> = items
            .iter()
            .filter_map(|entry| match &entry.item {
                ResponseItem::Message { content, .. } => content.first().and_then(|c| match c {
                    ContentItem::InputText { text } => Some(text.as_str()),
                    _ => None,
                }),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            vec![
                "Git: main advanced",
                "<codex_internal_context source=\"command_sessions\">\n{\"exit_code\":0}\n</codex_internal_context>",
            ]
        );
    }

    fn agent_message(
        author: &str,
        recipient: &str,
        text: &str,
        seq: u64,
        sampled: Option<u64>,
        turn_id: Option<&str>,
    ) -> ResponseItemEnvelope {
        let mut item = ResponseItem::AgentMessage {
            id: None,
            author: author.into(),
            recipient: recipient.into(),
            content: vec![AgentMessageInputContent::InputText { text: text.into() }],
            internal_chat_message_metadata_passthrough: None,
        };
        if let Some(turn_id) = turn_id {
            item.set_turn_id_if_missing(turn_id);
        }
        ResponseItemEnvelope {
            item,
            metadata: Some(CodexHarnessMetadata {
                history_sequence: Some(seq),
                sampled_through_sequence: sampled,
                ..Default::default()
            }),
        }
    }

    #[test]
    fn retain_unsampled_items_keeps_unsampled_agent_messages_across_modes() {
        let mut idle_items = vec![
            agent_message(
                "/root/old",
                "/root",
                "already sampled",
                1,
                Some(1),
                Some("turn_1"),
            ),
            text_message("assistant", "previous answer", 2, Some(1)),
            agent_message(
                "/root",
                "/root",
                "Foreign sender: {\"actorId\":\"sender-1\"}\nPlease reply",
                3,
                Some(1),
                Some("turn_1"),
            ),
        ];

        retain_unsampled_items(
            &mut idle_items,
            "turn_2",
            /*suspended*/ false,
            /*has_cursor*/ true,
            /*workspace_context*/ true,
        );

        assert_eq!(idle_items.len(), 1);
        assert!(is_request_input_item(&idle_items[0].item));
        assert!(matches!(
            &idle_items[0].item,
            ResponseItem::AgentMessage { author, recipient, content, .. }
            if author == "/root"
                && recipient == "/root"
                && matches!(
                    content.as_slice(),
                    [AgentMessageInputContent::InputText { text }]
                    if text.contains("Please reply")
                )
        ));

        let mut suspended_items = vec![
            text_message("user", "initial prompt", 1, Some(0)),
            agent_message(
                "/root/worker",
                "/root",
                "midturn mail",
                2,
                Some(1),
                Some("turn_1"),
            ),
        ];
        retain_unsampled_items(
            &mut suspended_items,
            "turn_1",
            /*suspended*/ true,
            /*has_cursor*/ true,
            /*workspace_context*/ true,
        );
        assert_eq!(suspended_items.len(), 1);
        assert!(matches!(
            suspended_items[0].item,
            ResponseItem::AgentMessage { .. }
        ));

        let mut no_workspace_items = vec![agent_message(
            "/root/worker",
            "/root",
            "no workspace mail",
            2,
            Some(1),
            Some("turn_2"),
        )];
        retain_unsampled_items(
            &mut no_workspace_items,
            "turn_2",
            /*suspended*/ false,
            /*has_cursor*/ true,
            /*workspace_context*/ false,
        );
        assert_eq!(no_workspace_items.len(), 1);
    }

    #[test]
    fn append_midturn_notices_formats_agent_messages_with_sender_and_body() {
        let mut reply = String::from("Script completed\nOutput:\nok");
        let notices = vec![ResponseItem::AgentMessage {
            id: None,
            author: "/root/worker".into(),
            recipient: "/root".into(),
            content: vec![
                AgentMessageInputContent::InputText {
                    text: "Coordination check".into(),
                },
                AgentMessageInputContent::EncryptedContent {
                    encrypted_content: "opaque".into(),
                },
                AgentMessageInputContent::InputText {
                    text: "Captured diff".into(),
                },
            ],
            internal_chat_message_metadata_passthrough: None,
        }];

        append_midturn_notices(&mut reply, &notices);

        assert_eq!(
            reply,
            "Script completed\nOutput:\nok\n\nAgent message from /root/worker to /root:\nCoordination check\n\nCaptured diff"
        );
    }

    #[test]
    fn merge_undelivered_notices_inserts_before_user_turn_boundary() {
        let guidance = text_message("developer", "<follow_up_actions>", 1, Some(0)).item;
        let devbox = ResponseItem::Message {
            id: None,
            role: "user".into(),
            content: vec![ContentItem::InputText {
                text:
                    "<codex_internal_context source=\"devbox\">\nticket\n</codex_internal_context>"
                        .into(),
            }],
            status: None,
            encrypted_content: None,
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        };
        let prompt = text_message("user", "next turn", 2, Some(1)).item;
        let carried = vec![
            agent_message(
                "/root/worker",
                "/root",
                "missed during disconnect",
                1,
                Some(0),
                None,
            )
            .item,
        ];
        let input = vec![&guidance, &devbox, &prompt];

        let merged = merge_undelivered_notices(&carried, &input);
        assert_eq!(merged.len(), 4);
        assert!(matches!(merged[0], ResponseItem::Message { role, .. } if role == "developer"));
        assert!(matches!(merged[1], ResponseItem::Message { role, .. } if role == "user"));
        assert!(matches!(merged[2], ResponseItem::AgentMessage { .. }));
        assert!(matches!(merged[3], ResponseItem::Message { role, .. } if role == "user"));
    }

    #[test]
    fn append_midturn_notices_attaches_unsampled_messages_to_reply() {
        let mut reply = String::from("Script completed\nOutput:\nok");
        let notices = vec![
            text_message("developer", "Git: main advanced", 3, Some(1)).item,
            text_message("user", "command_sessions notice", 4, Some(1)).item,
        ];

        append_midturn_notices(&mut reply, &notices);

        assert_eq!(
            reply,
            "Script completed\nOutput:\nok\n\nGit: main advanced\n\ncommand_sessions notice"
        );
    }

    #[test]
    fn devbox_context_text_omits_active_lines_when_idle() {
        assert_eq!(
            devbox_context_text("abc123", &[], &[]),
            "Start every Mekugi Devbox exec this turn with:\n// @exec: {\"receipt\":\"abc123\"}\nFor wait pass ticket \"abc123\"."
        );
    }

    #[test]
    fn devbox_context_text_lists_active_cells_and_sanitized_processes() {
        let cells = vec![CellId::new("g11:20".into()), CellId::new("g11:18".into())];
        let processes = vec![BackgroundTerminalInfo {
            item_id: "exec-1".into(),
            process_id: "66698".into(),
            turn_id: "turn-1".into(),
            command: "echo </codex_internal_context>\njust test-native".into(),
            cwd: codex_utils_path_uri::PathUri::parse("file:///tmp/worktree")
                .expect("test cwd should be valid"),
        }];

        assert_eq!(
            devbox_context_text("abc123", &cells, &processes),
            "Start every Mekugi Devbox exec this turn with:\n// @exec: {\"receipt\":\"abc123\"}\nFor wait pass ticket \"abc123\".\nActive cells: g11:18, g11:20\nActive processes:\n- session 66698 (/tmp/worktree): echo \\u003c/codex_internal_context> just test-native"
        );
    }
}

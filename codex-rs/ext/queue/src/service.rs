use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::Weak;
use std::time::Duration;

use codex_core::CodexThread;
use codex_core::StartIfIdleSubmission;
use codex_core::ThreadManager;
use codex_core::TurnInput;
use codex_core::TurnInputRequest;
use codex_core::TurnStartOptions;
use codex_extension_api::ExtensionEventSink;
use codex_extension_api::ExtensionFuture;
use codex_extension_api::ThreadIdleCause;
use codex_extension_api::ThreadIdleInput;
use codex_extension_api::ThreadLifecycleContributor;
use codex_extension_api::ThreadResumeInput;
use codex_protocol::ThreadId;
use codex_protocol::error::CodexErr;
use codex_protocol::protocol::AgentStatus;
use codex_protocol::protocol::Event;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::ThreadQueueChangedEvent;
use codex_protocol::protocol::W3cTraceContext;
use codex_protocol::user_input::ByteRange;
use codex_protocol::user_input::MAX_USER_INPUT_TEXT_CHARS;
use codex_protocol::user_input::UserInput;
use codex_thread_store::MAX_QUEUE_ITEMS;
use codex_thread_store::QueueStore;
use codex_thread_store::QueuedUserSubmissionRecord;
use codex_thread_store::ThreadStoreError;
use codex_user_input::snapshot_local_user_input;
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::sync::OwnedMutexGuard;
use tokio::sync::broadcast::error::TryRecvError;
use uuid::Uuid;

/// One submission waiting to start on its thread.
#[derive(Clone, Debug, PartialEq)]
pub struct QueuedItem {
    pub id: String,
    pub input: QueuedInput,
    pub responsesapi_client_metadata: Option<HashMap<String, String>>,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum QueuedInput {
    Message(TurnInput),
    ShellCommand(String),
    Compact { request_id: Option<String> },
}

#[derive(Debug, Error)]
pub enum QueueServiceError {
    #[error("queue storage failed: {0}")]
    Storage(#[from] ThreadStoreError),
    #[error("queued submission payload is invalid: {0}")]
    InvalidPayload(#[from] serde_json::Error),
    #[error("local queued attachment is invalid: {0}")]
    InvalidAttachment(#[from] std::io::Error),
    #[error("Core failed to submit queued user message: {0}")]
    CoreSubmissionError(#[from] CodexErr),
    #[error("only user input can be added to the user-message queue")]
    InvalidInput,
    #[error("use a shell submission to replace a queued shell command")]
    ShellUpdate,
    #[error("a queued compaction cannot be replaced by a message")]
    CompactUpdate,
    #[error(
        "queued user input exceeds the maximum length of {MAX_USER_INPUT_TEXT_CHARS} characters ({actual_chars} provided)"
    )]
    InputTooLarge { actual_chars: usize },
}

#[derive(Clone)]
pub struct QueuedItemService {
    queue: Arc<dyn QueueStore>,
    thread_manager: Weak<ThreadManager>,
    event_sink: Arc<dyn ExtensionEventSink>,
    dispatch_locks: Arc<StdMutex<HashMap<ThreadId, Weak<Mutex<()>>>>>,
    resumed_threads: Arc<StdMutex<HashSet<ThreadId>>>,
}

impl QueuedItemService {
    pub fn new(
        queue: Arc<dyn QueueStore>,
        thread_manager: Weak<ThreadManager>,
        event_sink: Arc<dyn ExtensionEventSink>,
    ) -> Self {
        Self {
            queue,
            thread_manager,
            event_sink,
            dispatch_locks: Arc::new(StdMutex::new(HashMap::new())),
            resumed_threads: Arc::new(StdMutex::new(HashSet::new())),
        }
    }

    // Check SQLite's inexpensive data version every 10 seconds, then use the
    // durable revision index to discover only changed threads. Independent
    // dispatch tasks keep a blocked or failed thread from starving other queues.
    pub(crate) async fn watch_external_messages(service: Weak<Self>) {
        let mut last_version = None;
        let mut last_revision = 0;
        let mut dispatches: HashMap<ThreadId, tokio::task::JoinHandle<()>> = HashMap::new();
        let mut interval = tokio::time::interval(Duration::from_secs(/*secs*/ 10));
        let mut manager_initialized = false;
        let mut thread_created = None;
        let mut newly_loaded_threads = HashSet::new();
        loop {
            interval.tick().await;
            let Some(service) = service.upgrade() else {
                return;
            };
            let Some(manager) = service.thread_manager.upgrade() else {
                if manager_initialized {
                    return;
                }
                drop(service);
                tokio::time::sleep(Duration::from_millis(/*millis*/ 1)).await;
                interval.reset_immediately();
                continue;
            };
            manager_initialized = true;
            let thread_created =
                thread_created.get_or_insert_with(|| manager.subscribe_thread_created());
            loop {
                match thread_created.try_recv() {
                    Ok(thread_id) => {
                        newly_loaded_threads.insert(thread_id);
                    }
                    Err(TryRecvError::Lagged(_)) => {
                        newly_loaded_threads.extend(manager.list_thread_ids().await);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Closed) => return,
                }
            }
            newly_loaded_threads.extend(
                service
                    .resumed_threads
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .drain(),
            );

            let version = match service.queue.change_version().await {
                Ok(version) => version,
                Err(error) => {
                    tracing::warn!(%error, "failed to check queue change version");
                    continue;
                }
            };
            let version_changed = last_version != Some(version);
            if !version_changed && newly_loaded_threads.is_empty() {
                continue;
            }

            let thread_ids = manager.list_thread_ids().await;
            let mut changes = Vec::new();
            let mut observed_revision = last_revision;
            if version_changed {
                match service
                    .queue
                    .changes_since(last_revision, &thread_ids)
                    .await
                {
                    Ok(changed_threads) => {
                        if let Some((_, revision)) = changed_threads.last() {
                            observed_revision = *revision;
                        }
                        changes.extend(changed_threads);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "failed to discover changed thread queues");
                        continue;
                    }
                }
            }
            if !newly_loaded_threads.is_empty() {
                let created_threads = thread_ids
                    .iter()
                    .copied()
                    .filter(|thread_id| newly_loaded_threads.contains(thread_id))
                    .collect::<Vec<_>>();
                match service
                    .queue
                    .changes_since(/*revision*/ 0, &created_threads)
                    .await
                {
                    Ok(changed_threads) => changes.extend(changed_threads),
                    Err(error) => {
                        tracing::warn!(%error, "failed to discover newly loaded thread queues");
                        continue;
                    }
                }
            }
            last_version = Some(version);
            last_revision = observed_revision;
            newly_loaded_threads.clear();
            dispatches.retain(|_, dispatch| !dispatch.is_finished());

            let mut changed_threads = HashSet::new();
            for (thread_id, _) in changes {
                if !changed_threads.insert(thread_id) {
                    continue;
                }
                service.emit_changed(thread_id);
                if dispatches
                    .get(&thread_id)
                    .is_some_and(|dispatch| !dispatch.is_finished())
                {
                    continue;
                }
                let service = Arc::downgrade(&service);
                let dispatch = tokio::spawn(async move {
                    loop {
                        {
                            let Some(service) = service.upgrade() else {
                                return;
                            };
                            let Some(manager) = service.thread_manager.upgrade() else {
                                return;
                            };
                            let Ok(thread) = manager.get_thread(thread_id).await else {
                                return;
                            };
                            if matches!(
                                thread.agent_status().await,
                                AgentStatus::Running
                                    | AgentStatus::Interrupted
                                    | AgentStatus::Shutdown
                                    | AgentStatus::NotFound
                            ) {
                                return;
                            }
                            match service
                                .queue
                                .list_page(thread_id, /*offset*/ 0, /*limit*/ 1)
                                .await
                            {
                                Ok(items) if items.is_empty() => return,
                                Ok(_) => service.wake_if_loaded(thread_id).await,
                                Err(error) => {
                                    tracing::warn!(%thread_id, %error, "failed to check queued user input");
                                }
                            }
                        }
                        tokio::time::sleep(Duration::from_secs(/*secs*/ 10)).await;
                    }
                });
                dispatches.insert(thread_id, dispatch);
            }
        }
    }

    fn dispatch_lock(&self, thread_id: ThreadId) -> Arc<Mutex<()>> {
        let mut locks = self
            .dispatch_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        locks.retain(|_, lock| lock.strong_count() != 0);
        if let Some(lock) = locks.get(&thread_id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        locks.insert(thread_id, Arc::downgrade(&lock));
        lock
    }

    async fn dispatch_guard(&self, thread_id: ThreadId) -> OwnedMutexGuard<()> {
        self.dispatch_lock(thread_id).lock_owned().await
    }

    pub async fn enqueue(
        &self,
        thread_id: ThreadId,
        input: TurnInput,
    ) -> Result<QueuedItem, QueueServiceError> {
        self.enqueue_with_metadata(thread_id, input, /*responsesapi_client_metadata*/ None)
            .await
    }

    pub async fn enqueue_with_metadata(
        &self,
        thread_id: ThreadId,
        input: TurnInput,
        responsesapi_client_metadata: Option<HashMap<String, String>>,
    ) -> Result<QueuedItem, QueueServiceError> {
        let input = prepare_queued_user_input(input).await?;
        let payload = queued_input_payload(&input, responsesapi_client_metadata.as_ref())?;
        self.enqueue_payload(thread_id, payload).await
    }

    pub async fn enqueue_shell_command(
        &self,
        thread_id: ThreadId,
        command: String,
    ) -> Result<QueuedItem, QueueServiceError> {
        let payload = shell_command_payload(&command)?;
        self.enqueue_payload(thread_id, payload).await
    }

    pub async fn enqueue_compact(
        &self,
        thread_id: ThreadId,
        request_id: Option<String>,
    ) -> Result<QueuedItem, QueueServiceError> {
        let mut payload = serde_json::json!({ "compact": true });
        if let Some(request_id) = request_id {
            payload["context_reset_request_id"] = request_id.into();
        }
        self.enqueue_payload(thread_id, payload.to_string()).await
    }

    async fn enqueue_payload(
        &self,
        thread_id: ThreadId,
        payload: String,
    ) -> Result<QueuedItem, QueueServiceError> {
        let item = {
            let _dispatch_guard = self.dispatch_guard(thread_id).await;
            let item = QueuedItem::try_from(self.queue.enqueue(thread_id, payload).await?)?;
            self.emit_changed(thread_id);
            item
        };
        self.wake_if_loaded(thread_id).await;
        Ok(item)
    }

    pub async fn list(&self, thread_id: ThreadId) -> Result<Vec<QueuedItem>, QueueServiceError> {
        self.list_page(thread_id, /*offset*/ 0, MAX_QUEUE_ITEMS)
            .await
    }

    pub async fn list_page(
        &self,
        thread_id: ThreadId,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<QueuedItem>, QueueServiceError> {
        self.queue
            .list_page(thread_id, offset, limit)
            .await?
            .into_iter()
            .map(QueuedItem::try_from)
            .collect()
    }

    pub async fn update(
        &self,
        thread_id: ThreadId,
        queued_item_id: String,
        input: TurnInput,
    ) -> Result<Option<QueuedItem>, QueueServiceError> {
        self.update_with_metadata(
            thread_id,
            queued_item_id,
            input,
            /*responsesapi_client_metadata*/ None,
        )
        .await
    }

    /// Omitted or empty metadata preserves the input's attribution, not the current controller's.
    pub async fn update_with_metadata(
        &self,
        thread_id: ThreadId,
        queued_item_id: String,
        mut input: TurnInput,
        mut responsesapi_client_metadata: Option<HashMap<String, String>>,
    ) -> Result<Option<QueuedItem>, QueueServiceError> {
        responsesapi_client_metadata =
            responsesapi_client_metadata.filter(|metadata| !metadata.is_empty());
        let _dispatch_guard = self.dispatch_guard(thread_id).await;
        let previous = self
            .list(thread_id)
            .await?
            .into_iter()
            .find(|item| item.id == queued_item_id);
        match previous.as_ref().map(|item| &item.input) {
            Some(QueuedInput::ShellCommand(_)) => return Err(QueueServiceError::ShellUpdate),
            Some(QueuedInput::Compact { .. }) => return Err(QueueServiceError::CompactUpdate),
            Some(QueuedInput::Message(_)) | None => {}
        }
        if let TurnInput::UserInput { client_id, .. } = &mut input {
            *client_id = previous.as_ref().and_then(|item| match &item.input {
                QueuedInput::Message(TurnInput::UserInput { client_id, .. }) => client_id.clone(),
                _ => None,
            });
        }
        if responsesapi_client_metadata.is_none() {
            responsesapi_client_metadata =
                previous.and_then(|item| item.responsesapi_client_metadata);
        }
        let input = prepare_queued_user_input(input).await?;
        let payload = queued_input_payload(&input, responsesapi_client_metadata.as_ref())?;
        let item = self
            .queue
            .update(thread_id, queued_item_id, payload)
            .await?
            .map(QueuedItem::try_from)
            .transpose()?;
        if item.is_some() {
            self.emit_changed(thread_id);
        }
        Ok(item)
    }

    pub async fn delete(
        &self,
        thread_id: ThreadId,
        queued_item_id: String,
    ) -> Result<bool, QueueServiceError> {
        let _dispatch_guard = self.dispatch_guard(thread_id).await;
        self.delete_locked(thread_id, queued_item_id).await
    }

    async fn delete_locked(
        &self,
        thread_id: ThreadId,
        queued_item_id: String,
    ) -> Result<bool, QueueServiceError> {
        let deleted = self.queue.delete(thread_id, queued_item_id).await?;
        if deleted {
            self.emit_changed(thread_id);
        }
        Ok(deleted)
    }

    async fn delete_many_locked(
        &self,
        thread_id: ThreadId,
        queued_item_ids: Vec<String>,
    ) -> Result<bool, QueueServiceError> {
        let deleted = !self
            .queue
            .take(thread_id, queued_item_ids)
            .await?
            .is_empty();
        if deleted {
            self.emit_changed(thread_id);
        }
        Ok(deleted)
    }

    pub async fn reorder(
        &self,
        thread_id: ThreadId,
        ordered_ids: Vec<String>,
    ) -> Result<(), QueueServiceError> {
        let _dispatch_guard = self.dispatch_guard(thread_id).await;
        self.queue.reorder(thread_id, ordered_ids).await?;
        self.emit_changed(thread_id);
        Ok(())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub async fn take(
        &self,
        thread_id: ThreadId,
        queued_item_ids: Vec<String>,
    ) -> Result<Vec<QueuedItem>, QueueServiceError> {
        if queued_item_ids.len() > MAX_QUEUE_ITEMS {
            return Err(ThreadStoreError::InvalidRequest {
                message: format!("queue cannot contain more than {MAX_QUEUE_ITEMS} submissions"),
            }
            .into());
        }
        if queued_item_ids.is_empty() {
            return Ok(Vec::new());
        }
        let _dispatch_guard = self.dispatch_guard(thread_id).await;
        let records = self.queue.take(thread_id, queued_item_ids).await?;
        if !records.is_empty() {
            self.emit_changed(thread_id);
        }
        records.into_iter().map(QueuedItem::try_from).collect()
    }

    /// Starts the selected queued message only when its thread is idle.
    pub async fn start(
        &self,
        thread: &CodexThread,
        queued_item_id: Option<String>,
        trace: Option<W3cTraceContext>,
    ) -> Result<StartIfIdleSubmission, QueueServiceError> {
        let thread_id = thread.startup_metadata().thread_id;
        let _dispatch_guard = self.dispatch_guard(thread_id).await;
        let item = self
            .list(thread_id)
            .await?
            .into_iter()
            .find(|item| queued_item_id.as_ref().is_none_or(|id| item.id == *id))
            .ok_or_else(|| ThreadStoreError::InvalidRequest {
                message: queued_item_id.as_ref().map_or_else(
                    || "queue is empty".to_string(),
                    |id| format!("queued submission not found: {id}"),
                ),
            })?;
        let queued_item_id = item.id.clone();
        let submission = submit_queued(thread, item, trace).await?;
        if matches!(submission, StartIfIdleSubmission::Started { .. }) {
            self.delete_locked(thread_id, queued_item_id).await?;
        }
        Ok(submission)
    }

    async fn dispatch_if_idle(
        &self,
        thread_id: ThreadId,
        compact_to_continue: Option<&str>,
    ) -> Result<(), QueueServiceError> {
        let Some(manager) = self.thread_manager.upgrade() else {
            return Ok(());
        };
        let Ok(thread) = manager.get_thread(thread_id).await else {
            return Ok(());
        };

        loop {
            let records = self
                .queue
                .list_page(thread_id, /*offset*/ 0, MAX_QUEUE_ITEMS)
                .await?;
            if records.is_empty() {
                if let Some(compact_turn_id) = compact_to_continue {
                    thread
                        .continue_turn_if_idle(
                            TurnInputRequest::user_input(Vec::new()),
                            compact_turn_id.to_owned(),
                        )
                        .await?;
                }
                return Ok(());
            }

            let mut iter = records.into_iter();
            let first = loop {
                let Some(record) = iter.next() else {
                    break None;
                };
                let queued_item_id = record.id.clone();
                let item = match QueuedItem::try_from(record) {
                    Ok(item) => item,
                    Err(error) => {
                        tracing::warn!(%queued_item_id, %error, "discarding invalid queued item");
                        self.delete_locked(thread_id, queued_item_id).await?;
                        continue;
                    }
                };
                if matches!(item.input, QueuedInput::Message(ref input) if !matches!(input, TurnInput::UserInput { .. }))
                {
                    tracing::warn!(%queued_item_id, "discarding non-user queued input");
                    self.delete_locked(thread_id, queued_item_id).await?;
                    continue;
                }
                break Some(item);
            };
            let Some(first) = first else {
                continue;
            };

            let (item, consumed_ids) = coalesce_leading_messages(first, iter);
            let queued_item_id = item.id.clone();
            match submit_queued(&thread, item, None).await {
                Ok(StartIfIdleSubmission::Started { .. }) => {
                    self.delete_many_locked(thread_id, consumed_ids).await?;
                    return Ok(());
                }
                Ok(StartIfIdleSubmission::NotSubmitted { reason }) => {
                    tracing::warn!(
                        %thread_id,
                        %queued_item_id,
                        ?reason,
                        "core could not start queued user input"
                    );
                    return Ok(());
                }
                Err(error) => {
                    tracing::warn!(
                        %thread_id,
                        %queued_item_id,
                        %error,
                        "core could not start queued user input"
                    );
                    return Ok(());
                }
            }
        }
    }

    async fn wake_if_loaded(&self, thread_id: ThreadId) {
        let Some(manager) = self.thread_manager.upgrade() else {
            return;
        };
        if let Ok(thread) = manager.get_thread(thread_id).await
            && !matches!(thread.agent_status().await, AgentStatus::Interrupted)
        {
            thread
                .emit_thread_idle_lifecycle_if_idle(ThreadIdleCause::Completed)
                .await;
        }
    }

    fn emit_changed(&self, thread_id: ThreadId) {
        self.event_sink.emit(Event {
            id: Uuid::now_v7().to_string(),
            msg: EventMsg::ThreadQueueChanged(ThreadQueueChangedEvent { thread_id }),
        });
    }
}

fn user_input_text_chars(content: &[UserInput]) -> usize {
    content
        .iter()
        .filter_map(|item| match item {
            UserInput::Text { text, .. } => Some(text.chars().count()),
            _ => None,
        })
        .sum()
}

fn coalesce_leading_messages(
    first: QueuedItem,
    remaining: impl Iterator<Item = QueuedUserSubmissionRecord>,
) -> (QueuedItem, Vec<String>) {
    let first_id = first.id.clone();
    let QueuedInput::Message(TurnInput::UserInput {
        mut content,
        client_id,
    }) = first.input
    else {
        return (first, vec![first_id]);
    };

    let mut consumed_ids = vec![first_id];
    let mut total_chars = user_input_text_chars(&content);
    let mut has_text = content
        .iter()
        .any(|item| matches!(item, UserInput::Text { .. }));
    let mut metadata = first.responsesapi_client_metadata;

    for record in remaining {
        let Ok(next) = QueuedItem::try_from(record) else {
            break;
        };
        let QueuedInput::Message(TurnInput::UserInput {
            content: next_content,
            ..
        }) = next.input
        else {
            break;
        };

        let next_has_text = next_content
            .iter()
            .any(|item| matches!(item, UserInput::Text { .. }));
        let separator_chars = usize::from(has_text && next_has_text);
        let next_chars = user_input_text_chars(&next_content);
        let merged_chars = total_chars
            .saturating_add(separator_chars)
            .saturating_add(next_chars);
        if merged_chars > MAX_USER_INPUT_TEXT_CHARS {
            break;
        }

        append_user_input_with_newline(&mut content, has_text, next_content, next_has_text);
        total_chars = merged_chars;
        has_text |= next_has_text;
        if let Some(next_metadata) = next.responsesapi_client_metadata {
            metadata
                .get_or_insert_with(HashMap::new)
                .extend(next_metadata);
        }
        consumed_ids.push(next.id);
    }

    (
        QueuedItem {
            id: first.id,
            input: QueuedInput::Message(TurnInput::UserInput { content, client_id }),
            responsesapi_client_metadata: metadata,
        },
        consumed_ids,
    )
}

fn append_user_input_with_newline(
    target: &mut Vec<UserInput>,
    target_has_text: bool,
    next_content: Vec<UserInput>,
    next_has_text: bool,
) {
    let mut next_iter = next_content.into_iter().peekable();
    if target_has_text && next_has_text {
        match (target.last_mut(), next_iter.peek()) {
            (
                Some(UserInput::Text {
                    text,
                    text_elements,
                }),
                Some(UserInput::Text { .. }),
            ) => {
                if let Some(UserInput::Text {
                    text: next_text,
                    text_elements: next_elements,
                }) = next_iter.next()
                {
                    text.push('\n');
                    let offset = text.len();
                    text.push_str(&next_text);
                    text_elements.extend(next_elements.into_iter().map(|elem| {
                        elem.map_range(|range| ByteRange {
                            start: offset + range.start,
                            end: offset + range.end,
                        })
                    }));
                }
            }
            (Some(UserInput::Text { text, .. }), _) => {
                text.push('\n');
            }
            (_, Some(UserInput::Text { .. })) => {
                if let Some(UserInput::Text {
                    text: next_text,
                    text_elements: next_elements,
                }) = next_iter.next()
                {
                    let mut text = String::with_capacity(1 + next_text.len());
                    text.push('\n');
                    text.push_str(&next_text);
                    let text_elements = next_elements
                        .into_iter()
                        .map(|elem| {
                            elem.map_range(|range| ByteRange {
                                start: 1 + range.start,
                                end: 1 + range.end,
                            })
                        })
                        .collect();
                    target.push(UserInput::Text {
                        text,
                        text_elements,
                    });
                }
            }
            _ => {
                target.push(UserInput::Text {
                    text: "\n".to_string(),
                    text_elements: Vec::new(),
                });
            }
        }
    }
    target.extend(next_iter);
}

fn shell_command_payload(command: &str) -> Result<String, QueueServiceError> {
    let command = command.trim();
    if command.is_empty() {
        return Err(QueueServiceError::InvalidInput);
    }
    let actual_chars = command.chars().count();
    if actual_chars > MAX_USER_INPUT_TEXT_CHARS {
        return Err(QueueServiceError::InputTooLarge { actual_chars });
    }
    // Keep a separate encoding so older readers never send it to a model.
    Ok(serde_json::json!({ "shell_command": command }).to_string())
}

async fn submit_queued(
    thread: &CodexThread,
    item: QueuedItem,
    trace: Option<W3cTraceContext>,
) -> Result<StartIfIdleSubmission, QueueServiceError> {
    match item.input {
        QueuedInput::Message(input @ TurnInput::UserInput { .. }) => Ok(thread
            .start_turn_if_idle(
                TurnInputRequest::new(input)
                    .with_responses_metadata(item.responsesapi_client_metadata)
                    .with_trace(trace)
                    .on_start(TurnStartOptions {
                        turn_trigger: Some("queue".to_string()),
                        ..Default::default()
                    }),
            )
            .await?),
        QueuedInput::ShellCommand(command) => Ok(thread.start_shell_if_idle(command).await?),
        QueuedInput::Compact { request_id } => Ok(thread.start_compact_if_idle(request_id).await?),
        QueuedInput::Message(_) => Err(QueueServiceError::InvalidInput),
    }
}

async fn prepare_queued_user_input(mut input: TurnInput) -> Result<TurnInput, QueueServiceError> {
    let TurnInput::UserInput { content, client_id } = &mut input else {
        return Err(QueueServiceError::InvalidInput);
    };
    if content.is_empty() {
        return Err(QueueServiceError::InvalidInput);
    }
    let actual_chars = user_input_text_chars(content);
    if actual_chars > MAX_USER_INPUT_TEXT_CHARS {
        return Err(QueueServiceError::InputTooLarge { actual_chars });
    }
    client_id.get_or_insert_with(|| Uuid::now_v7().to_string());
    if !content.iter().any(|item| {
        matches!(
            item,
            UserInput::LocalImage { .. }
                | UserInput::LocalAudio { .. }
                | UserInput::LocalFile { .. }
        )
    }) {
        return Ok(input);
    }

    tokio::task::spawn_blocking(move || {
        let mut input = input;
        if let TurnInput::UserInput { content, .. } = &mut input {
            for item in content {
                snapshot_local_user_input(item)?;
            }
        }
        Ok::<TurnInput, std::io::Error>(input)
    })
    .await
    .map_err(|error| QueueServiceError::InvalidAttachment(std::io::Error::other(error)))?
    .map_err(QueueServiceError::InvalidAttachment)
}

impl<C> ThreadLifecycleContributor<C> for QueuedItemService
where
    C: Send + Sync + 'static,
{
    fn on_thread_resume<'a>(&'a self, input: ThreadResumeInput<'a>) -> ExtensionFuture<'a, ()> {
        Box::pin(async move {
            if let Ok(thread_id) = ThreadId::from_string(input.thread_store.level_id()) {
                self.resumed_threads
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(thread_id);
            }
        })
    }

    fn on_thread_idle<'a>(&'a self, input: ThreadIdleInput<'a>) -> ExtensionFuture<'a, ()> {
        Box::pin(async move {
            if input.cause == ThreadIdleCause::Interrupted {
                return;
            }
            let Ok(thread_id) = ThreadId::from_string(input.thread_store.level_id()) else {
                tracing::warn!(
                    level_id = input.thread_store.level_id(),
                    "queue extension received an invalid thread id"
                );
                return;
            };
            let _guard = self.dispatch_guard(thread_id).await;
            if let Err(error) = self
                .dispatch_if_idle(thread_id, input.compact_to_continue)
                .await
            {
                tracing::warn!(%thread_id, %error, "failed to dispatch queued user input");
            }
        })
    }
}

fn queued_input_payload(
    input: &TurnInput,
    metadata: Option<&HashMap<String, String>>,
) -> Result<String, QueueServiceError> {
    let Some(metadata) = metadata else {
        return Ok(serde_json::to_string(input)?);
    };
    let mut payload = serde_json::to_value(input)?;
    // Keep TurnInput's wire shape so older readers can still execute the input.
    payload["UserInput"]["responsesapi_client_metadata"] = serde_json::to_value(metadata)?;
    Ok(serde_json::to_string(&payload)?)
}

impl TryFrom<QueuedUserSubmissionRecord> for QueuedItem {
    type Error = QueueServiceError;

    fn try_from(record: QueuedUserSubmissionRecord) -> Result<Self, Self::Error> {
        let mut payload: serde_json::Value = serde_json::from_str(&record.payload)?;
        if let Some(command) = payload.get_mut("shell_command") {
            return Ok(QueuedItem {
                id: record.id,
                input: QueuedInput::ShellCommand(serde_json::from_value(command.take())?),
                responsesapi_client_metadata: None,
            });
        }
        if payload.get("compact").and_then(serde_json::Value::as_bool) == Some(true) {
            return Ok(QueuedItem {
                id: record.id,
                input: QueuedInput::Compact {
                    request_id: payload
                        .get_mut("context_reset_request_id")
                        .map(|id| serde_json::from_value(id.take()))
                        .transpose()?,
                },
                responsesapi_client_metadata: None,
            });
        }
        let responsesapi_client_metadata = payload
            .get_mut("UserInput")
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|input| input.remove("responsesapi_client_metadata"))
            .map(serde_json::from_value)
            .transpose()?;
        Ok(QueuedItem {
            id: record.id,
            input: QueuedInput::Message(serde_json::from_value(payload)?),
            responsesapi_client_metadata,
        })
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;

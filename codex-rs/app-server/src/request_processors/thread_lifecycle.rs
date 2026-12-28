use super::mcp_processor::McpRequests;
use super::thread_processor::THREAD_ITEMS_MAX_LIMIT;
use super::thread_processor::thread_turns_page_size;
use super::*;
use crate::bespoke_event_handling::complete_command_execution_item;
use crate::extensions::send_thread_warning;
use crate::thread_state::ListenerStateCandidate;
use crate::thread_state::ListenerSubscriptionPolicy;
use crate::thread_state::SubscriptionState;
use codex_app_server_protocol::CommandExecutionStatus;
use codex_app_server_protocol::McpToolCallStatus;
use codex_app_server_protocol::ThreadItem;
use codex_app_server_protocol::ThreadQueueChangedNotification;
use codex_core::AwayModeState;
use codex_core::ThreadEvictionOutcome;
use codex_core::ThreadEvictionPolicy;
use codex_core::ThreadRegistration;
use codex_extension_api::ThreadIdleCause;
use codex_protocol::config_types::MultiAgentMode;
use codex_protocol::models::plaintext_agent_message_content;
use codex_protocol::protocol::MultiAgentVersion;
use codex_protocol::protocol::SessionSource;
use codex_thread_store::ThreadHistoryHead;
use futures::FutureExt;
use std::borrow::Cow;
use tokio::task::JoinSet;
use tokio::time::Instant;

#[cfg(test)]
#[path = "thread_listener_shutdown_tests.rs"]
pub(super) mod listener_shutdown_tests;

#[cfg(test)]
#[path = "thread_replay_tests.rs"]
mod replay_tests;

#[derive(Clone)]
pub(super) struct ListenerTaskContext {
    pub(super) thread_manager: Arc<ThreadManager>,
    pub(super) thread_store: Arc<dyn ThreadStore>,
    pub(super) thread_state_manager: ThreadStateManager,
    pub(super) outgoing: Arc<OutgoingMessageSender>,
    pub(super) pending_thread_unloads: PendingThreadUnloads,
    pub(super) thread_watch_manager: ThreadWatchManager,
    pub(super) codex_home: PathBuf,
    pub(super) skills_watcher: Arc<SkillsWatcher>,
}

/// Only new, persistent Main starts register an auto-title source.
pub(super) struct AutoTitle {
    pub(super) thread_id: ThreadId,
    pub(super) permit: Arc<ThreadListState>,
}

impl AutoTitle {
    async fn generate(
        &self,
        thread: &CodexThread,
        manager: &ThreadManager,
        outgoing: &OutgoingMessageSender,
        turn: &str,
        prompt: &str,
    ) -> Option<()> {
        let store = manager.thread_store();
        let has_name = || async {
            store
                .read_thread(StoreReadThreadParams {
                    thread_id: self.thread_id,
                    include_archived: false,
                    include_history: false,
                })
                .await
                .is_ok_and(|existing| existing.name.is_some())
        };
        if has_name().await {
            return None;
        }
        let codex_core::title::GeneratedTitle { title, description } = thread
            .generate_title(turn, prompt)
            .await
            .or_else(|| codex_core::title::GeneratedTitle::provisional(prompt))?;
        let _permit = self.permit.acquire_exclusive().await.ok()?;
        if has_name().await {
            return None;
        }
        for attempt in 0..2 {
            match manager
                .update_thread_metadata(
                    self.thread_id,
                    StoreThreadMetadataPatch {
                        name: Some(Some(title.clone())),
                        description: description.clone().map(Some),
                        ..Default::default()
                    },
                    false,
                )
                .await
            {
                Ok(_) => break,
                Err(err) if attempt == 0 => {
                    let msg = err.to_string().to_ascii_lowercase();
                    if !(msg.contains("rollout")
                        || msg.contains("empty")
                        || msg.contains("unavailable"))
                    {
                        tracing::warn!(
                            thread_id = %self.thread_id,
                            "failed to persist auto-generated thread title: {err}"
                        );
                        return None;
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    if has_name().await {
                        return None;
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        thread_id = %self.thread_id,
                        "failed to persist auto-generated thread title after retry: {err}"
                    );
                    return None;
                }
            }
        }
        outgoing
            .send_server_notification(ServerNotification::ThreadNameUpdated(
                ThreadNameUpdatedNotification {
                    thread_id: self.thread_id.to_string(),
                    thread_name: Some(title),
                    thread_description: description,
                },
            ))
            .await;
        Some(())
    }
}

// The active listener watches retaining subscriptions. After shutdown the relay
// watches all notification recipients, including passive observers.
struct UnloadingState {
    delay: Duration,
    subscribers: watch::Receiver<(SubscriptionState, Instant)>,
    relay_only: bool,
    thread_status_rx: watch::Receiver<ThreadStatus>,
    is_active: (bool, Instant),
    retain_while_away: Option<watch::Receiver<AwayModeState>>,
}

impl UnloadingState {
    fn new(
        delay: Duration,
        subscribers: watch::Receiver<(SubscriptionState, Instant)>,
        thread_status_rx: watch::Receiver<ThreadStatus>,
        retain_while_away: Option<watch::Receiver<AwayModeState>>,
    ) -> Self {
        let is_active = (
            matches!(*thread_status_rx.borrow(), ThreadStatus::Active { .. }),
            Instant::now(),
        );
        Self {
            delay,
            subscribers,
            relay_only: false,
            thread_status_rx,
            is_active,
            retain_while_away,
        }
    }

    fn unloading_target(&mut self) -> Option<(Instant, ThreadEvictionPolicy)> {
        let is_active = matches!(*self.thread_status_rx.borrow(), ThreadStatus::Active { .. });
        if self.is_active.0 != is_active {
            self.is_active = (is_active, Instant::now());
        }
        if is_active
            || self
                .retain_while_away
                .as_ref()
                .is_some_and(|away| away.borrow().enabled)
        {
            return None;
        }
        let (state, since) = *self.subscribers.borrow();
        let policy = match state {
            SubscriptionState::Owned => return None,
            SubscriptionState::Observed if self.relay_only => return None,
            SubscriptionState::Observed => ThreadEvictionPolicy::PreserveSessionState,
            SubscriptionState::Unsubscribed => ThreadEvictionPolicy::Standard,
        };
        Some((since.max(self.is_active.1).checked_add(self.delay)?, policy))
    }

    fn due_policy(&mut self) -> Option<ThreadEvictionPolicy> {
        let (target, policy) = self.unloading_target()?;
        (target <= Instant::now()).then_some(policy)
    }

    fn note_thread_activity_observed(&mut self) {
        if !self.is_active.0 {
            // A zero delay still needs backoff when a live resource prevents eviction.
            let backoff = Duration::from_secs(/*secs*/ 1).saturating_sub(self.delay);
            self.is_active = (false, Instant::now() + backoff);
        }
    }

    async fn wait_for_unloading_trigger(&mut self) -> bool {
        loop {
            let unloading_target = self.unloading_target().map(|(target, _)| target);
            if let Some(target) = unloading_target
                && target <= Instant::now()
            {
                tokio::task::yield_now().await;
                return true;
            }
            let unloading_sleep = async {
                if let Some(target) = unloading_target {
                    tokio::time::sleep_until(target).await;
                } else {
                    futures::future::pending::<()>().await;
                }
            };
            tokio::select! {
                _ = unloading_sleep => return true,
                changed = async {
                    match &mut self.retain_while_away {
                        Some(away) => away.changed().await,
                        None => std::future::pending().await,
                    }
                } => {
                    if changed.is_err() {
                        self.retain_while_away = None;
                    }
                },
                changed = self.subscribers.changed() => {
                    if changed.is_err() {
                        return false;
                    }
                },
                changed = self.thread_status_rx.changed() => {
                    if changed.is_err() {
                        return false;
                    }
                },
            }
        }
    }
}

pub(super) enum ThreadShutdownResult {
    Complete,
    SubmitFailed,
    TimedOut,
}

pub(super) enum EnsureConversationListenerResult {
    Attached,
    ConnectionClosed,
}

pub(super) fn thread_closing_for_resume(thread_id: impl std::fmt::Display) -> JSONRPCErrorError {
    invalid_request(format!(
        "thread {thread_id} is closing; retry thread/resume after the thread is closed"
    ))
}

/// Marks this exact runtime after listener startup, even after its app-server state is removed.
struct ListenerStarted;

enum ListenerStartup<'a> {
    Active,
    Subscribe {
        connection_id: ConnectionId,
        raw_events_enabled: bool,
    },
    Created {
        connection_ids: &'a [ConnectionId],
        raw_events_enabled: bool,
    },
}

enum ListenerStartOutcome {
    Started { attached: bool },
    Stale,
    Rejected,
}

impl ListenerStartOutcome {
    fn into_subscription(
        self,
        thread_id: ThreadId,
    ) -> Result<EnsureConversationListenerResult, JSONRPCErrorError> {
        match self {
            Self::Started { attached: true } => Ok(EnsureConversationListenerResult::Attached),
            Self::Started { attached: false } => {
                Ok(EnsureConversationListenerResult::ConnectionClosed)
            }
            Self::Stale => Err(invalid_request(format!(
                "thread {thread_id} is closing; retry after the thread is closed"
            ))),
            Self::Rejected => Err(thread_closing_for_resume(thread_id)),
        }
    }
}

#[expect(
    clippy::await_holding_invalid_type,
    reason = "listener state creation must be serialized against pending unloads"
)]
pub(super) async fn attach_created_thread_listener(
    listener_task_context: ListenerTaskContext,
    thread_id: ThreadId,
    thread: Arc<CodexThread>,
    connection_ids: Vec<ConnectionId>,
) {
    let config_snapshot = thread.config_snapshot().await;
    let raw_events_enabled = if let Some(parent_thread_id) = config_snapshot.parent_thread_id {
        !connection_ids.is_empty()
            && listener_task_context
                .thread_state_manager
                .thread_state(parent_thread_id)
                .await
                .lock()
                .await
                .experimental_raw_events
    } else {
        false
    };
    loop {
        let pending = listener_task_context.pending_thread_unloads.lock().await;
        if let Some(unload) = pending.get(&thread_id) {
            let mut completion = unload.subscribe();
            drop(pending);
            let _ = completion.changed().await;
            continue;
        }
        if connection_ids.is_empty()
            && (thread.multi_agent_version() != Some(MultiAgentVersion::V2)
                || (config_snapshot.ephemeral
                    && !matches!(config_snapshot.session_source, SessionSource::SubAgent(_))))
        {
            return;
        }
        let listener_state = listener_task_context
            .thread_state_manager
            .created_listener_state(thread_id)
            .await;
        drop(pending);
        match start_listener(
            listener_task_context.clone(),
            thread_id,
            Arc::clone(&thread),
            listener_state,
            ListenerStartup::Created {
                connection_ids: &connection_ids,
                raw_events_enabled,
            },
        )
        .await
        {
            ListenerStartOutcome::Started { .. } | ListenerStartOutcome::Rejected => return,
            ListenerStartOutcome::Stale => continue,
        }
    }
}

pub(super) async fn ensure_conversation_listener(
    listener_task_context: ListenerTaskContext,
    conversation_id: ThreadId,
    connection_id: ConnectionId,
    raw_events_enabled: bool,
) -> Result<EnsureConversationListenerResult, JSONRPCErrorError> {
    let conversation = match listener_task_context
        .thread_manager
        .get_thread(conversation_id)
        .await
    {
        Ok(conv) => conv,
        Err(_) => {
            return Err(invalid_request(format!(
                "thread not found: {conversation_id}"
            )));
        }
    };
    if conversation.has_shutdown_status() {
        return Err(thread_closing_for_resume(conversation_id));
    }
    let state = listener_task_context
        .thread_state_manager
        .thread_state(conversation_id)
        .await;
    let feature_use = Arc::clone(&listener_task_context.thread_state_manager.feature_use);
    let root_state = listener_task_context
        .thread_state_manager
        .thread_state(conversation.agent_root_id())
        .await;
    {
        let mut root_state = root_state.lock().await;
        let pending = Arc::clone(&feature_use);
        if conversation.install_feature_use_recorder(
            move |recipient, fact| {
                if let Ok(mut features) = feature_use.lock() {
                    features.record(recipient.to_string(), fact);
                } else {
                    tracing::warn!("native feature accounting unavailable");
                }
            },
            move |thread| {
                pending
                    .lock()
                    .map(|mut features| features.take_pending(&thread.to_string()))
                    .unwrap_or_default()
            },
        ) {
            root_state.control_owner = Some(connection_id);
        }
    }
    start_listener(
        listener_task_context,
        conversation_id,
        conversation,
        ListenerStateCandidate::Existing(state),
        ListenerStartup::Subscribe {
            connection_id,
            raw_events_enabled,
        },
    )
    .await
    .into_subscription(conversation_id)
}

pub(super) fn log_listener_attach_result(
    result: Result<EnsureConversationListenerResult, JSONRPCErrorError>,
    thread_id: ThreadId,
    connection_id: ConnectionId,
    thread_kind: &'static str,
) {
    match result {
        Ok(EnsureConversationListenerResult::Attached) => {}
        Ok(EnsureConversationListenerResult::ConnectionClosed) => {
            tracing::debug!(
                thread_id = %thread_id,
                connection_id = ?connection_id,
                "skipping auto-attach for closed connection"
            );
        }
        Err(err) => {
            tracing::warn!(
                "failed to attach listener for {thread_kind} {thread_id}: {message}",
                message = err.message
            );
        }
    }
}

pub(super) async fn ensure_listener_task_running(
    listener_task_context: ListenerTaskContext,
    conversation_id: ThreadId,
    conversation: Arc<CodexThread>,
    thread_state: Arc<Mutex<ThreadState>>,
) -> Result<(), JSONRPCErrorError> {
    start_listener(
        listener_task_context,
        conversation_id,
        conversation,
        ListenerStateCandidate::Existing(thread_state),
        ListenerStartup::Active,
    )
    .await
    .into_subscription(conversation_id)
    .map(|_| ())
}

#[expect(
    clippy::await_holding_invalid_type,
    reason = "listener installation and removal must be serialized against subscriptions"
)]
async fn start_listener(
    listener_task_context: ListenerTaskContext,
    conversation_id: ThreadId,
    conversation: Arc<CodexThread>,
    listener_state: ListenerStateCandidate,
    startup: ListenerStartup<'_>,
) -> ListenerStartOutcome {
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    let (drained_tx, drained_rx) = watch::channel(false);
    let config_snapshot = conversation.config_snapshot().await;
    let config = conversation.config().await;
    let environments = conversation.environment_selections().await;
    let watch_registration = listener_task_context
        .skills_watcher
        .register_thread_config(
            config.as_ref(),
            listener_task_context.thread_manager.as_ref(),
            &environments,
        )
        .await;
    let is_v2_child = conversation.multi_agent_version() == Some(MultiAgentVersion::V2)
        && matches!(config_snapshot.session_source, SessionSource::SubAgent(_));
    // A family can follow up with a memory-only child. There is no saved
    // transcript from which an idle eviction could restore that child.
    let memory_only_child = is_v2_child && config_snapshot.ephemeral;
    let thread_settings_baseline = thread_settings_from_config_snapshot(&config_snapshot).ok();
    let thread_state = Arc::clone(listener_state.state());
    let (mut listener_command_rx, listener_generation, mut unloading_state, attached) = {
        let (created, connection_ids, raw_events_enabled) = match &startup {
            ListenerStartup::Active => (false, &[][..], false),
            ListenerStartup::Subscribe {
                connection_id,
                raw_events_enabled,
            } => (
                false,
                std::slice::from_ref(connection_id),
                *raw_events_enabled,
            ),
            ListenerStartup::Created {
                connection_ids,
                raw_events_enabled,
            } => (true, *connection_ids, *raw_events_enabled),
        };
        // Child creation notifications run concurrently. Core already knows the ancestry
        // even when a nested parent's listener has not been installed yet.
        let mut ancestors = Vec::new();
        let subscription_policy = if created
            && is_v2_child
            && !config_snapshot.ephemeral
            && let Some(parent) = config_snapshot.parent_thread_id
        {
            ancestors.push(parent);
            // The agent registry retains paths even after a parent loses its resident slot.
            if let Some(path) = conversation.session_source().get_agent_path()
                && let Some((mut ancestor, _)) = path.rsplit_once('/')
            {
                while let Some((next, _)) = ancestor.rsplit_once('/')
                    && !next.is_empty()
                {
                    if let Ok(id) = conversation.resolve_agent_reference(next).await {
                        ancestors.push(id);
                    }
                    ancestor = next;
                }
            }
            ListenerSubscriptionPolicy::ObserveChild(&ancestors)
        } else if created {
            ListenerSubscriptionPolicy::OnlyWhenInstalling
        } else {
            ListenerSubscriptionPolicy::Always
        };
        // Publish the drain receiver before a cold resume can start a replacement.
        let _admission_guard = if created {
            Some(ThreadState::lock_goal_resume(&thread_state).await)
        } else {
            None
        };
        let (pending, mut state) = loop {
            let pending = if created || !connection_ids.is_empty() {
                let pending = listener_task_context.pending_thread_unloads.lock().await;
                if pending.contains_key(&conversation_id) {
                    return ListenerStartOutcome::Stale;
                }
                Some(pending)
            } else {
                None
            };
            let state = thread_state.lock().await;
            if !state.listener_matches(&conversation)
                && let Some(mut drain) = state.pending_shutdown_drain()
            {
                drop(state);
                drop(pending);
                let _ = drain.wait_for(|drained| *drained).await;
                continue;
            }
            break (pending, state);
        };
        if created || !connection_ids.is_empty() {
            match listener_task_context
                .thread_manager
                .thread_registration(conversation_id, &conversation)
                .await
            {
                ThreadRegistration::Current => {}
                // Core can remove a closed child while listener setup awaits I/O. Drain its
                // captured runtime only if it cannot supersede a newer listener.
                ThreadRegistration::Absent
                    if state.cancel_tx.is_some() && !state.listener_matches(&conversation) =>
                {
                    return ListenerStartOutcome::Rejected;
                }
                ThreadRegistration::Absent if created && conversation.has_shutdown_status() => {}
                ThreadRegistration::Absent | ThreadRegistration::Replaced => {
                    return ListenerStartOutcome::Rejected;
                }
            }
        }
        let installed = listener_task_context
            .thread_state_manager
            .subscribe_and_install_listener(
                conversation_id,
                &listener_state,
                conversation.agent_root_id(),
                connection_ids,
                subscription_policy,
                |attached| {
                    let listener_matches = state.listener_matches(&conversation);
                    if !created && conversation.has_shutdown_status() {
                        return Err(());
                    }
                    // Each runtime can have only one event reader. A created runtime may
                    // have shut down before its first reader drains the queued events.
                    if !listener_matches
                        && !conversation
                            .thread_extension_data()
                            .insert_if(ListenerStarted, |existing| existing.is_none())
                    {
                        return Err(());
                    }
                    if attached && raw_events_enabled {
                        state.set_experimental_raw_events(/*enabled*/ true);
                    }
                    if listener_matches {
                        return Ok(None);
                    }
                    let (listener_command_rx, listener_generation) = state.set_listener(
                        cancel_tx,
                        drained_rx,
                        &conversation,
                        watch_registration,
                        thread_settings_baseline,
                        config_snapshot.history_mode,
                    );
                    let Some(listener_command_tx) = state.listener_command_tx() else {
                        tracing::warn!(
                            "thread listener command sender missing immediately after listener registration"
                        );
                        return Ok(None);
                    };
                    listener_task_context
                        .thread_state_manager
                        .register_listener_command_tx(conversation_id, listener_command_tx);
                    Ok(Some((listener_command_rx, listener_generation)))
                },
            )
            .await;
        let ((listener_command_rx, listener_generation), subscribers, attached) = match installed {
            Ok(Some((Some(listener), subscribers, attached))) => (listener, subscribers, attached),
            Ok(Some((None, _, attached))) => return ListenerStartOutcome::Started { attached },
            Ok(None) => return ListenerStartOutcome::Stale,
            Err(()) => return ListenerStartOutcome::Rejected,
        };
        drop(pending);
        // A cold V2 resume can install the child's listener before its creation callback runs.
        if created || is_v2_child {
            listener_task_context
                .thread_watch_manager
                .upsert_thread(&conversation_id.to_string())
                .await;
        }
        listener_task_context
            .thread_watch_manager
            .set_pending_questions(
                &conversation_id.to_string(),
                conversation.has_pending_async_questions().await,
            )
            .await;
        let thread_status_rx = listener_task_context
            .thread_watch_manager
            .subscribe(conversation_id)
            .await;
        // Keep the live family state across disconnects without pinning idle delegates.
        let retain_while_away = (conversation.away_mode().root_thread_id == Some(conversation_id))
            .then(|| conversation.watch_away_mode());
        (
            listener_command_rx,
            listener_generation,
            UnloadingState::new(
                config.thread_unload_delay,
                subscribers,
                thread_status_rx,
                retain_while_away,
            ),
            attached,
        )
    };
    let ListenerTaskContext {
        outgoing,
        thread_manager,
        thread_store,
        thread_state_manager,
        pending_thread_unloads,
        thread_watch_manager,
        codex_home,
        ..
    } = listener_task_context;
    let outgoing_for_task = Arc::clone(&outgoing);
    let verify_mcp_results = config_snapshot.history_mode
        == codex_protocol::protocol::ThreadHistoryMode::Paginated
        && conversation.rollout_path().is_some();
    tokio::spawn(async move {
        let family_activity = (!config_snapshot.session_source.is_internal()).then(|| {
            crate::thread_activity::FamilyActivity::new(
                Arc::downgrade(&conversation),
                conversation_id,
                thread_watch_manager.clone(),
            )
        });
        let mut can_auto_title = conversation
            .thread_extension_data()
            .get::<AutoTitle>()
            .is_some_and(|title| title.thread_id == conversation_id);
        let mut deferred_title_prompt: Option<(String, String)> = None;
        let mut title_task = std::future::pending::<()>().boxed();
        let mut replays = JoinSet::new();
        let mut image_jobs = JoinSet::new();
        let images = if config_snapshot.ephemeral {
            conversation
                .thread_extension_data()
                .get_or_init(codex_utils_image::RetainedImages::ephemeral)
        } else {
            Arc::new(codex_utils_image::RetainedImages::new(
                &codex_home,
                conversation_id,
            ))
        };
        let mut mcp_turn_id = String::new();
        let mut mcp_result_ids = Vec::new();
        let shutdown_complete = loop {
            tokio::select! {
                biased;
                _ = &mut cancel_rx => {
                    // Listener was superseded or the thread is being torn down.
                    break false;
                }
                () = &mut title_task => {
                    title_task = std::future::pending().boxed();
                }
                listener_command = listener_command_rx.recv() => {
                    let Some(listener_command) = listener_command else {
                        break false;
                    };
                    handle_thread_listener_command(
                        conversation_id,
                        Some(&conversation),
                        codex_home.as_path(),
                        &thread_state_manager,
                        &thread_state,
                        &thread_watch_manager,
                        &outgoing_for_task,
                        &pending_thread_unloads,
                        Some(&mut replays),
                        listener_command,
                    )
                    .await;
                }
                Some(result) = image_jobs.join_next(), if !image_jobs.is_empty() => {
                    if let Err(error) = result {
                        warn!("image retention failed: {error}");
                    }
                }
                Some(result) = replays.join_next(), if !replays.is_empty() => {
                    if let Err(error) = result {
                        warn!("thread resume replay task failed: {error}");
                    }
                }
                event = conversation.next_event() => {
                    let event = match event {
                        Ok(event) => event,
                        Err(err) => {
                            tracing::warn!("thread.next_event() failed with: {err}");
                            break false;
                        }
                    };

                    if let EventMsg::ItemCompleted(completed) = &event.msg {
                        thread_state_manager.image_captures.capture(
                            &mut image_jobs, &completed.item, &images, config_snapshot.cwd().as_path(),
                            conversation_id, conversation.startup_metadata().session_id,
                        );
                    }
                    if can_auto_title {
                        let prompt_to_generate = match &event.msg {
                            EventMsg::UserMessage(user) if deferred_title_prompt.is_none() => {
                                let cleaned = codex_core::title::clean_title_prompt(&user.message);
                                if cleaned.is_empty() {
                                    None
                                } else if conversation.has_rollout_budget() {
                                    deferred_title_prompt = Some((event.id.clone(), cleaned));
                                    None
                                } else {
                                    Some(cleaned)
                                }
                            }
                            EventMsg::RawResponseCompleted(_)
                                if deferred_title_prompt
                                    .as_ref()
                                    .is_some_and(|(turn_id, _)| turn_id == &event.id) =>
                            {
                                deferred_title_prompt.take().map(|(_, prompt)| prompt)
                            }
                            _ => None,
                        };
                        if let Some(cleaned_prompt) = prompt_to_generate {
                            can_auto_title = false;
                            if let Some(title) =
                                conversation.thread_extension_data().remove::<AutoTitle>()
                            {
                                let thread = Arc::clone(&conversation);
                                let manager = Arc::clone(&thread_manager);
                                let outgoing = Arc::clone(&outgoing_for_task);
                                let turn = event.id.clone();
                                title_task = async move {
                                    title
                                        .generate(
                                            &thread,
                                            &manager,
                                            &outgoing,
                                            &turn,
                                            &cleaned_prompt,
                                        )
                                        .await;
                                }
                                .boxed();
                            }
                        }
                    }
                    // Track the event before emitting any typed translations
                    // so thread-local state such as raw event opt-in stays
                    // synchronized with the conversation.
                    let (raw_events_enabled, terminal_summary, stale_terminal, live_items) = {
                        let mut thread_state = thread_state.lock().await;
                        thread_state.track_current_turn_event(&event.id, &event.msg);
                        let terminal = matches!(event.msg, EventMsg::TurnComplete(_) | EventMsg::TurnAborted(_))
                            .then(|| thread_state.turn_summaries.get(&event.id).cloned().unwrap_or_default());
                        let stale_terminal = terminal.is_some()
                            && thread_state.last_started_turn_id.as_deref().is_some_and(|id| id != event.id);
                        (thread_state.experimental_raw_events, terminal, stale_terminal, thread_state.live_items.clone())
                    };
                    // Plaintext agent mail is part of the standard transcript,
                    // not a request for the rest of the raw provider stream.
                    // Mekugi family consumers also project provider usage from completed responses.
                    if !raw_events_enabled && matches!(
                        &event.msg,
                        EventMsg::RawResponseItem(_) | EventMsg::RawResponseCompleted(_) | EventMsg::PrivateSessionEvent(_)
                    ) && !(config.family.is_some() && matches!(&event.msg, EventMsg::RawResponseCompleted(_)))
                      && !matches!(
                        &event.msg,
                        EventMsg::RawResponseItem(raw)
                            if matches!(&raw.item, ResponseItem::AgentMessage { content, .. }
                                if plaintext_agent_message_content(content).is_some())
                    )
                    {
                        continue;
                    }
                    let subscribed_connection_ids = thread_state_manager
                        .subscribed_connection_ids(conversation_id)
                        .await;
                    let mut thread_outgoing = ThreadScopedOutgoingMessageSender::new(
                        outgoing_for_task.clone(),
                        subscribed_connection_ids,
                        conversation_id,
                    );

                    thread_outgoing.live_items = live_items;
                    if !stale_terminal {
                        thread_outgoing.family_activity.clone_from(&family_activity);
                    }

                    // Publish the committed receipt before turn/completed so completion
                    // remains the last notification for this terminal result.
                    if let Some(summary) = terminal_summary
                        && let Some(db) = super::thread_read_state::publish(
                            &event, conversation_id, &conversation, &summary,
                        ).await
                    {
                        super::thread_read_state::notify(
                            &db,
                            &outgoing_for_task, conversation_id,
                        ).await;
                    }
                    let is_shutdown_complete = matches!(event.msg, EventMsg::ShutdownComplete);
                    let batch = if verify_mcp_results
                        && let EventMsg::McpToolCallEnd(call) = &event.msg
                        && call.is_success() && !call.turn_id.is_empty()
                    {
                        if mcp_turn_id != call.turn_id {
                            mcp_turn_id.clone_from(&call.turn_id);
                            mcp_result_ids.clear();
                        }
                        mcp_result_ids.push(call.call_id.clone());
                        (mcp_result_ids.len() == THREAD_ITEMS_MAX_LIMIT).then(|| ThreadItemsReadParams {
                            defer_images: false,
                            thread_id: conversation_id.to_string(),
                            turn_id: mcp_turn_id.clone(),
                            item_ids: std::mem::take(&mut mcp_result_ids),
                            defer_output: None,
                        })
                    } else {
                        None
                    };
                    apply_bespoke_event_handling(
                        event,
                        conversation_id,
                        conversation.clone(),
                        thread_manager.clone(),
                        thread_outgoing,
                        thread_state.clone(),
                        thread_watch_manager.clone(),
                    )
                    .await;
                    if is_shutdown_complete {
                        break true;
                    }
                    // Storage may hold only a preview. A failed lookup leaves the live results intact.
                    if let Some(batch) = batch
                        && let Ok(saved) = ThreadRequestProcessor::read_thread_items(thread_store.as_ref(), batch).await
                    {
                        let mut state = thread_state.lock().await;
                        if state.listener_generation == listener_generation {
                            state.release_saved_mcp_results(&saved.data);
                        }
                    }
                }
                idle_guard = async {
                    if unloading_state.wait_for_unloading_trigger().await {
                        // Keep serving listener commands while a cold resume attaches its subscriber.
                        Some(ThreadState::lock_goal_resume(&thread_state).await)
                    } else {
                        None
                    }
                }, if !memory_only_child => {
                    let Some(_idle_guard) = idle_guard else {
                        break false;
                    };
                    if unloading_state.due_policy().is_none() {
                        continue;
                    }
                    if matches!(conversation.agent_status().await, AgentStatus::Running) {
                        unloading_state.note_thread_activity_observed();
                        continue;
                    }
                    let policy = {
                        let mut pending_thread_unloads = pending_thread_unloads.lock().await;
                        if pending_thread_unloads.contains_key(&conversation_id) {
                            continue;
                        }
                        let Some(policy) = unloading_state.due_policy() else {
                            continue;
                        };
                        pending_thread_unloads.insert(conversation_id, watch::channel(()).0);
                        policy
                    };
                    if is_v2_child {
                        let _requests = if policy == ThreadEvictionPolicy::PreserveSessionState {
                            let requests = conversation.thread_extension_data().get_or_init(tokio::sync::RwLock::<McpRequests>::default);
                            // Only this listener starts response handlers. Keep delivering
                            // their queued resolutions while any observer is subscribed.
                            let pending_responses = {
                                let state = thread_state.lock().await;
                                !state.response_tasks.is_empty() || !state.tracked_approvals.is_empty() || !state.shell_guard_requests.is_empty()
                            };
                            let guard = requests.try_write_owned();
                            if pending_responses || guard.is_err() {
                                pending_thread_unloads.lock().await.remove(&conversation_id);
                                unloading_state.note_thread_activity_observed();
                                continue;
                            }
                            guard.ok()
                        } else {
                            None
                        };
                        let eviction = thread_manager.try_evict_v2_thread_with_policy(Arc::clone(&conversation), policy);
                        tokio::pin!(eviction);
                        let result = match tokio::time::timeout(
                            Duration::from_secs(/*secs*/ 10), &mut eviction,
                        ).await {
                            Ok(result) => result,
                            Err(_) => {
                                warn!(event.name = "codex.app_server.thread_shutdown_slow", "thread {conversation_id} shutdown is taking longer than expected; continuing to wait");
                                eviction.await
                            }
                        };
                        let outcome = match result {
                            Ok(ThreadEvictionOutcome::Busy) => {
                                pending_thread_unloads.lock().await.remove(&conversation_id);
                                unloading_state.note_thread_activity_observed();
                                continue;
                            }
                            Ok(outcome @ (ThreadEvictionOutcome::Evicted | ThreadEvictionOutcome::NotCurrent)) => outcome,
                            Err(err) => {
                                warn!("failed to evict thread {conversation_id}: {err}");
                                pending_thread_unloads.lock().await.remove(&conversation_id);
                                unloading_state.note_thread_activity_observed();
                                continue;
                            }
                        };
                        {
                            let mut pending = pending_thread_unloads.lock().await;
                            if !thread_state_manager.remove_unowned_listener(
                                conversation_id, &thread_state, listener_generation,
                            ).await {
                                pending.remove(&conversation_id);
                                break false;
                            }
                        }
                        outgoing_for_task
                            .cancel_requests_for_thread(conversation_id, /*error*/ None)
                            .await;
                        // A runtime removed by someone else may already have a replacement.
                        if outcome == ThreadEvictionOutcome::Evicted {
                            thread_watch_manager
                                .remove_thread(&conversation_id.to_string())
                                .await;
                            outgoing_for_task
                                .send_server_notification(ServerNotification::ThreadClosed(
                                    ThreadClosedNotification { thread_id: conversation_id.to_string() },
                                ))
                                .await;
                        }
                        pending_thread_unloads.lock().await.remove(&conversation_id);
                        return;
                    }
                    unload_thread_without_subscribers(
                        thread_manager.clone(),
                        outgoing_for_task.clone(),
                        pending_thread_unloads.clone(),
                        thread_state_manager.clone(),
                        thread_watch_manager.clone(),
                        conversation_id,
                        conversation.clone(),
                    )
                    .await;
                    break false;
                }
            }
        };
        // Dropping the set aborts replay workers before this listener retires.
        drop(replays);
        image_jobs.shutdown().await;
        // The thread owns its event sender, so waiting for channel closure retains
        // the runtime. Keep only the notification relay after ShutdownComplete.
        drop(conversation);
        drop(config);
        drop(thread_manager);
        unloading_state.retain_while_away = None;

        if shutdown_complete {
            // Close registration and take the queue under the same lock used by turn/interrupt.
            // Detached finalizers can publish their terminal events after this listener retires.
            let pending_interrupts = {
                let mut state = thread_state.lock().await;
                if state.listener_generation == listener_generation {
                    state.listener_shutdown = true;
                    std::mem::take(&mut state.pending_interrupts)
                } else {
                    Vec::new()
                }
            };
            for (_, request_id) in pending_interrupts {
                outgoing_for_task
                    .send_error(
                        request_id,
                        internal_error("thread shut down before turn interruption completed"),
                    )
                    .await;
            }
            drained_tx.send_replace(true);
            let relay_command = |command| {
                handle_thread_listener_command(
                    conversation_id,
                    /*conversation*/ None,
                    codex_home.as_path(),
                    &thread_state_manager,
                    &thread_state,
                    &thread_watch_manager,
                    &outgoing_for_task,
                    &pending_thread_unloads,
                    /*replays*/ None,
                    command,
                )
            };
            // The relay no longer holds the runtime. Every recipient, including an
            // automatic observer, can still be waiting for a late request resolution.
            unloading_state.relay_only = true;
            unloading_state.is_active = (false, Instant::now());
            loop {
                tokio::select! {
                    biased;
                    _ = &mut cancel_rx => break,
                    listener_command = listener_command_rx.recv() => {
                        let Some(listener_command) = listener_command else {
                            break;
                        };
                        relay_command(listener_command).await;
                    }
                    // Keep relaying commands while waiting for a cold resume or goal mutation.
                    resume_guard = async {
                        if unloading_state.wait_for_unloading_trigger().await {
                            Some(ThreadState::lock_goal_resume(&thread_state).await)
                        } else {
                            None
                        }
                    } => {
                        {
                            let Some(resume_guard) = resume_guard else {
                                break;
                            };
                            // A goal mutation may have queued a command between the select's
                            // receive poll and the lock acquisition. Deliver it before cleanup.
                            if !listener_command_rx.is_empty() {
                                continue;
                            }
                            let mut pending = pending_thread_unloads.lock().await;
                            if unloading_state.due_policy().is_none() {
                                continue;
                            }
                            if let Some(existing) = pending.get(&conversation_id) {
                                let mut completion = existing.subscribe();
                                drop(pending);
                                drop(resume_guard);
                                tokio::select! {
                                    _ = &mut cancel_rx => break,
                                    _ = completion.changed() => continue,
                                }
                            }
                            if !thread_state_manager.remove_unowned_listener(
                                conversation_id, &thread_state, listener_generation,
                            ).await {
                                break;
                            }
                            // Fence this thread while cleanup awaits without blocking other threads.
                            pending.insert(conversation_id, watch::channel(()).0);
                        }
                        // A producer may still hold the retired sender. Deliver every command
                        // it queued successfully and let later sends take their fallback.
                        listener_command_rx.close();
                        while let Some(command) = listener_command_rx.recv().await {
                            relay_command(command).await;
                        }
                        outgoing_for_task
                            .cancel_requests_for_thread(conversation_id, /*error*/ None)
                            .await;
                        thread_watch_manager
                            .remove_thread(&conversation_id.to_string())
                            .await;
                        pending_thread_unloads.lock().await.remove(&conversation_id);
                        return;
                    }
                }
            }
        }

        let mut thread_state = thread_state.lock().await;
        if thread_state.listener_generation == listener_generation {
            thread_state_manager.unregister_listener_command_tx(conversation_id);
            thread_state.clear_listener();
        }
    });
    ListenerStartOutcome::Started { attached }
}

pub(super) async fn wait_for_thread_shutdown(thread: &Arc<CodexThread>) -> ThreadShutdownResult {
    match tokio::time::timeout(Duration::from_secs(10), thread.shutdown_and_wait()).await {
        Ok(Ok(())) => ThreadShutdownResult::Complete,
        Ok(Err(_)) => ThreadShutdownResult::SubmitFailed,
        Err(_) => ThreadShutdownResult::TimedOut,
    }
}

pub(super) async fn unload_thread_without_subscribers(
    thread_manager: Arc<ThreadManager>,
    outgoing: Arc<OutgoingMessageSender>,
    pending_thread_unloads: PendingThreadUnloads,
    thread_state_manager: ThreadStateManager,
    thread_watch_manager: ThreadWatchManager,
    thread_id: ThreadId,
    thread: Arc<CodexThread>,
) {
    info!("thread {thread_id} has no subscribers and is idle; shutting down");

    // Any pending app-server -> client requests for this thread can no longer be
    // answered; cancel their callbacks before shutdown/unload.
    outgoing
        .cancel_requests_for_thread(thread_id, /*error*/ None)
        .await;
    thread_state_manager.remove_thread_state(thread_id).await;

    tokio::spawn(async move {
        // The deadline bounds our warning, not background cleanup. Keep polling the
        // same future so even delayed shutdown submission can eventually finish.
        let shutdown = thread.shutdown_and_wait();
        tokio::pin!(shutdown);
        let result = match tokio::time::timeout(Duration::from_secs(/*secs*/ 10), &mut shutdown)
            .await
        {
            Ok(result) => result,
            Err(_) => {
                warn!(
                    event.name = "codex.app_server.thread_shutdown_slow",
                    "thread {thread_id} shutdown is taking longer than expected; continuing to wait"
                );
                shutdown.await
            }
        };
        match result {
            Ok(()) => {
                // A delayed unload can finish after thread/revert replaces this runtime under
                // the same thread ID. Only the runtime that scheduled this unload may remove it.
                if thread_manager
                    .remove_thread_if_matches(&thread_id, &thread)
                    .await
                    .is_none()
                {
                    info!("thread {thread_id} was replaced or removed before teardown finalized");
                    pending_thread_unloads.lock().await.remove(&thread_id);
                    return;
                }
                thread_watch_manager
                    .remove_thread(&thread_id.to_string())
                    .await;
                let notification = ThreadClosedNotification {
                    thread_id: thread_id.to_string(),
                };
                outgoing
                    .send_server_notification(ServerNotification::ThreadClosed(notification))
                    .await;
                pending_thread_unloads.lock().await.remove(&thread_id);
            }
            Err(_) => {
                pending_thread_unloads.lock().await.remove(&thread_id);
                warn!("failed to submit Shutdown to thread {thread_id}");
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
async fn handle_thread_listener_command(
    conversation_id: ThreadId,
    conversation: Option<&Arc<CodexThread>>,
    codex_home: &Path,
    thread_state_manager: &ThreadStateManager,
    thread_state: &Arc<Mutex<ThreadState>>,
    thread_watch_manager: &ThreadWatchManager,
    outgoing: &Arc<OutgoingMessageSender>,
    pending_thread_unloads: &PendingThreadUnloads,
    replays: Option<&mut JoinSet<()>>,
    listener_command: ThreadListenerCommand,
) {
    match listener_command {
        ThreadListenerCommand::SendThreadResumeResponse {
            request: resume_request,
            completion_tx,
        } => {
            let (Some(conversation), Some(replays)) = (conversation, replays) else {
                // Dropping the completion sender returns the closing error.
                return;
            };
            handle_pending_thread_resume_request(
                conversation_id,
                conversation,
                codex_home,
                thread_state_manager,
                thread_state,
                thread_watch_manager,
                outgoing,
                pending_thread_unloads,
                replays,
                *resume_request,
            )
            .await;
            // The resume response is complete even if its replay is later cancelled.
            let _ = completion_tx.send(());
        }
        ThreadListenerCommand::EmitThreadQueueChanged => {
            let subscribed_connection_ids = thread_state_manager
                .subscribed_connection_ids(conversation_id)
                .await;
            let outgoing = ThreadScopedOutgoingMessageSender::new(
                Arc::clone(outgoing),
                subscribed_connection_ids,
                conversation_id,
            );
            outgoing
                .send_server_notification(ServerNotification::ThreadQueueChanged(
                    ThreadQueueChangedNotification {
                        thread_id: conversation_id.to_string(),
                    },
                ))
                .await;
        }
        ThreadListenerCommand::EmitWarning { message } => {
            send_thread_warning(outgoing, thread_state_manager, conversation_id, message).await;
        }
        ThreadListenerCommand::CompleteLateCommandApproval {
            turn_id,
            item_id,
            completion_item,
        } => {
            let subscribers = thread_state_manager
                .subscribed_connection_ids(conversation_id)
                .await;
            let mut outgoing = ThreadScopedOutgoingMessageSender::new(
                Arc::clone(outgoing),
                subscribers,
                conversation_id,
            );
            outgoing
                .live_items
                .clone_from(&thread_state.lock().await.live_items);
            complete_command_execution_item(
                &conversation_id,
                turn_id,
                item_id,
                *completion_item,
                CommandExecutionStatus::Declined,
                /*completed_at_ms*/ None,
                &outgoing,
                thread_state,
            )
            .await;
        }
        ThreadListenerCommand::ResolveServerRequest {
            request_id,
            completion_tx,
        } => {
            resolve_pending_server_request(
                conversation_id,
                thread_state_manager,
                outgoing,
                request_id,
            )
            .await;
            let _ = completion_tx.send(());
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[expect(
    clippy::await_holding_invalid_type,
    reason = "running-thread resume subscription must be serialized against pending unloads"
)]
async fn handle_pending_thread_resume_request(
    conversation_id: ThreadId,
    conversation: &Arc<CodexThread>,
    _codex_home: &Path,
    thread_state_manager: &ThreadStateManager,
    thread_state: &Arc<Mutex<ThreadState>>,
    thread_watch_manager: &ThreadWatchManager,
    outgoing: &Arc<OutgoingMessageSender>,
    pending_thread_unloads: &PendingThreadUnloads,
    replays: &mut JoinSet<()>,
    mut pending: crate::thread_state::PendingThreadResumeRequest,
) {
    let (active_turn_metadata, mut active_turn, active_page_params, mut unfinished) = {
        let state = thread_state.lock().await;
        let active_page_params = pending.initial_turns_page.as_ref().filter(|params| {
            pending
                .paginated_initial_turns_page
                .as_ref()
                .is_none_or(|page| {
                    params.sort_direction != Some(SortDirection::Asc)
                        || (page.next_cursor.is_none()
                            && page.data.len() < thread_turns_page_size(params.limit))
                        || state.active_turn_id().is_some_and(|active_turn_id| {
                            page.data.iter().any(|turn| turn.id == active_turn_id)
                        })
                })
        });
        let items_view = if pending.include_turns {
            Some(TurnItemsView::Full)
        } else {
            active_page_params.map(|params| params.items_view.unwrap_or(TurnItemsView::Summary))
        };
        let active_turn =
            items_view.and_then(|view| state.active_turn_snapshot_with_items_view(view));
        (
            state.active_turn_metadata_snapshot(),
            active_turn,
            active_page_params,
            state
                .live_items
                .as_ref()
                .map(crate::live_items::LiveItems::snapshot)
                .unwrap_or_default(),
        )
    };
    if let Some(store) = pending.resume_cursor_store.as_deref()
        && let Some(turn) = &mut active_turn
        && turn.items_view == TurnItemsView::Full
    {
        let stored = pending.paginated_turns.iter_mut().flatten().chain(
            pending
                .paginated_initial_turns_page
                .iter_mut()
                .flat_map(|page| &mut page.data),
        );
        if let Err(error) = restore_evicted_payloads(store, conversation_id, turn, stored).await {
            outgoing.send_error(pending.request_id, error).await;
            return;
        }
    }
    if let Some(turn) = &mut active_turn {
        crate::live_items::overlay(turn, &unfinished);
    }
    let active_id = active_turn.as_ref().map(|turn| turn.id.clone());
    tracing::debug!(
        thread_id = %conversation_id,
        request_id = ?pending.request_id,
        active_turn_present = active_turn_metadata.is_some(),
        active_turn_id = ?active_turn_metadata.as_ref().map(|turn| turn.turn_id.as_str()),
        active_turn_status = ?active_turn_metadata.as_ref().map(|turn| &turn.status),
        "composing running thread resume response"
    );
    let has_live_in_progress_turn =
        matches!(conversation.agent_status().await, AgentStatus::Running)
            || active_turn_metadata
                .as_ref()
                .is_some_and(|turn| matches!(turn.status, TurnStatus::InProgress));

    let request_id = pending.request_id;
    let connection_id = request_id.connection_id;
    let mut thread = pending.thread_summary;
    if pending.include_turns {
        if let Some(turns) = pending.paginated_turns.take() {
            thread.turns = turns;
        } else {
            populate_thread_turns_from_history(
                &mut thread,
                &pending.history_items,
                /*active_turn*/ None,
            );
        }
        if let Some(active_turn) = active_turn.as_ref() {
            merge_turn_history_with_active_turn(&mut thread.turns, active_turn.clone());
        }
    }

    let thread_status = thread_watch_manager
        .loaded_status_for_thread(&thread.id)
        .await;

    set_thread_status_and_interrupt_stale_turns(
        &mut thread,
        thread_status.clone(),
        has_live_in_progress_turn,
    );
    let mut initial_turns_page = if let Some(mut page) = pending.paginated_initial_turns_page.take()
    {
        if let (Some(active_turn), Some(params)) = (active_turn, active_page_params) {
            let sort_direction = params.sort_direction.unwrap_or(SortDirection::Desc);
            let active_turn_is_in_page = page.data.iter().any(|turn| turn.id == active_turn.id);
            if matches!(sort_direction, SortDirection::Desc)
                && !active_turn_is_in_page
                && let Some(page_with_active_slot) =
                    pending.paginated_initial_turns_page_with_active_slot.take()
            {
                page = page_with_active_slot;
            }
            merge_active_turn_into_page(&mut page, active_turn, params);
        }
        super::thread_processor::normalize_thread_turns_status(
            &mut page.data,
            thread_status,
            has_live_in_progress_turn,
        );
        Some(page)
    } else if let Some(params) = pending.initial_turns_page.as_ref() {
        match super::thread_processor::build_thread_resume_initial_turns_page(
            &pending.history_items,
            thread.status.clone(),
            has_live_in_progress_turn,
            active_turn,
            params,
        ) {
            Ok(page) => Some(page),
            Err(error) => {
                outgoing.send_error(request_id, error).await;
                return;
            }
        }
    } else {
        None
    };
    let token_usage_turn_id = pending.cold_resume_token_usage_turn_id.or_else(|| {
        pending
            .include_turns
            .then(|| restored_token_usage_turn_id(&pending.history_items, thread.turns.as_slice()))
    });
    if pending.initial_turns_page.is_none() {
        initial_turns_page = None;
    }
    // The forwarded event ID may differ from the inline review's persisted turn ID.
    if let Some(active_id) = active_id {
        for turn in thread
            .turns
            .iter()
            .chain(initial_turns_page.iter().flat_map(|page| &page.data))
            .filter(|turn| turn.id == active_id)
        {
            unfinished.retain(|start| !turn.items.iter().any(|item| item.id() == start.item.id()));
        }
    }
    if pending.redact_resume_payloads {
        unfinished.retain_mut(|start| retain_redacted_resume_item(&mut start.item));
        redact_thread_resume_payloads(&mut thread.turns);
        if let Some(initial_turns_page) = initial_turns_page.as_mut() {
            redact_thread_resume_payloads(&mut initial_turns_page.data);
        }
    }

    {
        let pending_thread_unloads = pending_thread_unloads.lock().await;
        if pending_thread_unloads.contains_key(&conversation_id)
            || matches!(conversation.agent_status().await, AgentStatus::Shutdown)
        {
            drop(pending_thread_unloads);
            outgoing
                .send_error(request_id, thread_closing_for_resume(conversation_id))
                .await;
            return;
        }
        if !thread_state_manager
            .try_add_connection_to_thread(conversation_id, connection_id)
            .await
        {
            tracing::debug!(
                thread_id = %conversation_id,
                connection_id = ?connection_id,
                "skipping running thread resume for closed connection"
            );
            return;
        }
    }

    let history_head = if let Some(thread_store) = pending.resume_cursor_store.as_ref() {
        match super::thread_processor::ThreadRequestProcessor::read_history_head(
            thread_store.as_ref(),
            conversation_id,
        )
        .await
        {
            Ok(history_head) => history_head,
            Err(error) => {
                outgoing.send_error(request_id, error).await;
                return;
            }
        }
    } else {
        ThreadHistoryHead::default()
    };

    let config_snapshot = pending.config_snapshot;
    let sandbox = config_snapshot.sandbox_policy().into();
    let cwd = match thread_cwd_for_api(config_snapshot.cwd()) {
        Ok(cwd) => cwd,
        Err(error) => {
            outgoing.send_error(request_id, error).await;
            return;
        }
    };
    let ThreadConfigSnapshot {
        model,
        disabled_plugin_ids,
        remote_write_guard,
        model_provider_id,
        service_tier,
        approval_policy,
        approvals_reviewer,
        active_permission_profile,
        workspace_roots,
        reasoning_effort,
        ..
    } = config_snapshot;
    let instruction_sources = pending.instruction_sources;
    let active_permission_profile =
        thread_response_active_permission_profile(active_permission_profile);
    let session_id = conversation.startup_metadata().session_id.to_string();
    thread.session_id = session_id;

    super::token_usage_replay::set_thread_usage(&mut thread, conversation).await;
    let response = ThreadResumeResponse {
        thread,
        disabled_plugin_ids,
        remote_write_guard,
        model,
        model_provider: model_provider_id,
        service_tier,
        cwd,
        runtime_workspace_roots: codex_utils_path_uri::LegacyAppPathString::from_abs_paths(
            &workspace_roots,
        ),
        instruction_sources,
        approval_policy: approval_policy.into(),
        approvals_reviewer: approvals_reviewer.into(),
        sandbox,
        active_permission_profile,
        reasoning_effort,
        multi_agent_mode: MultiAgentMode::ExplicitRequestOnly,
        initial_turns_page,
        turns_backwards_cursor: history_head.turns_backwards_cursor,
        items_backwards_cursor: history_head.items_backwards_cursor,
        items_revision: history_head.items_revision,
    };
    // Retire the previous replay before the new response can reach this client.
    // The connection retains the receipt for any write already queued.
    let mut stopped = thread_state_manager
        .begin_resume_replay(conversation_id, connection_id)
        .await;
    outgoing.send_response(request_id, response).await;
    if let Some(stop) = &mut stopped {
        let recipients = [connection_id];
        for item in unfinished {
            tokio::select! {
                biased;
                _ = stop.changed() => return,
                () = outgoing.send_server_notification_to_connections(
                    &recipients,
                    ServerNotification::ItemStarted(item),
                ) => {}
            }
        }
    }
    // Warm metadata-only resumes skip history reconstruction. Cold paginated children can
    // replay usage using attribution captured before the listener was attached.
    if let Some(token_usage_turn_id) = token_usage_turn_id {
        // Rejoining a loaded thread has the same UI contract as a cold resume, but
        // uses the live conversation state instead of reconstructing a new session.
        send_thread_token_usage_update_to_connection(
            outgoing,
            connection_id,
            conversation_id,
            conversation.as_ref(),
            token_usage_turn_id,
        )
        .await;
    }
    let requests = outgoing.pending_requests_for_thread(conversation_id).await;
    if let Some(mut stopped) = stopped.filter(|_| !requests.is_empty()) {
        let outgoing = Arc::clone(outgoing);
        replays.spawn(async move {
            tokio::select! {
                biased;
                _ = stopped.changed() => {}
                _ = outgoing.replay_requests_to_connection(connection_id, requests) => {}
            }
        });
    }
    // Give queued input a chance to start before releasing the next same-thread RPC.
    conversation
        .emit_thread_idle_lifecycle_if_idle(ThreadIdleCause::Completed)
        .await;
}

pub(crate) fn populate_thread_turns_from_history(
    thread: &mut Thread,
    items: &[RolloutItem],
    active_turn: Option<&Turn>,
) {
    let mut turns = build_legacy_api_turns_from_rollout_items(items);
    if let Some(active_turn) = active_turn {
        merge_turn_history_with_active_turn(&mut turns, active_turn.clone());
    }
    thread.turns = turns;
}

pub(super) async fn resolve_pending_server_request(
    conversation_id: ThreadId,
    thread_state_manager: &ThreadStateManager,
    outgoing: &Arc<OutgoingMessageSender>,
    request_id: RequestId,
) {
    let subscribed_connection_ids = thread_state_manager
        .subscribed_connection_ids(conversation_id)
        .await;
    let outgoing = ThreadScopedOutgoingMessageSender::new(
        outgoing.clone(),
        subscribed_connection_ids,
        conversation_id,
    );
    outgoing.resolve_server_request(request_id).await;
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct HistoryItemId<'a>(Cow<'a, str>);

pub(super) async fn restore_evicted_payloads<'a>(
    store: &dyn ThreadStore,
    thread_id: ThreadId,
    turn: &mut Turn,
    stored: impl Iterator<Item = &'a mut Turn>,
) -> Result<(), JSONRPCErrorError> {
    restore_evicted_mcp_results(store, thread_id, turn).await?;
    restore_evicted_agent_text(store, thread_id, turn, stored).await
}

async fn restore_evicted_agent_text<'a>(
    store: &dyn ThreadStore,
    thread_id: ThreadId,
    turn: &mut Turn,
    stored: impl Iterator<Item = &'a mut Turn>,
) -> Result<(), JSONRPCErrorError> {
    // Live history skips empty assistant completions, so every empty slot was evicted.
    let mut missing: HashMap<_, _> = turn
        .items
        .iter_mut()
        .filter_map(|item| match &mut item.payload {
            ThreadItemPayload::AgentMessage { id, text, .. } if text.is_empty() => {
                Some((HistoryItemId(Cow::Borrowed(id)), text))
            }
            _ => None,
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    for stored in stored.filter(|stored| stored.id == turn.id) {
        let saved = stored
            .items
            .iter()
            .filter(|item| missing.contains_key(&HistoryItemId(Cow::Borrowed(item.id()))))
            .cloned()
            .collect::<Vec<_>>();
        fill_agent_text(&mut missing, saved);
        if missing.is_empty() {
            return Ok(());
        }
    }
    // The prepared page can predate some of the listener's items. Fetch only those gaps.
    let ids: Vec<_> = missing.keys().cloned().collect();
    for chunk in ids.chunks(THREAD_ITEMS_MAX_LIMIT) {
        let saved = read_evicted_items(store, thread_id, &turn.id, chunk).await?;
        fill_agent_text(&mut missing, saved.data.into_iter().map(|entry| entry.item));
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(internal_error(format!(
            "saved history is missing completed assistant items for turn {}",
            turn.id
        )))
    }
}

fn fill_agent_text(
    missing: &mut HashMap<HistoryItemId<'_>, &mut String>,
    items: impl IntoIterator<Item = ThreadItem>,
) {
    for item in items {
        if let ThreadItemPayload::AgentMessage { id, text, .. } = item.payload
            && !text.is_empty()
            && let Some(slot) = missing.remove(&HistoryItemId(Cow::Owned(id)))
        {
            *slot = text;
        }
    }
}

async fn restore_evicted_mcp_results(
    store: &dyn ThreadStore,
    thread_id: ThreadId,
    turn: &mut Turn,
) -> Result<(), JSONRPCErrorError> {
    let mut missing: HashMap<_, _> = turn
        .items
        .iter_mut()
        .filter_map(|item| match &mut item.payload {
            ThreadItemPayload::McpToolCall {
                id,
                status: McpToolCallStatus::Completed,
                result,
                ..
            } if result.is_none() => Some((HistoryItemId(Cow::Borrowed(id)), result)),
            _ => None,
        })
        .collect();
    // A prepared page may contain a stale result for the same call ID.
    let ids: Vec<_> = missing.keys().cloned().collect();
    for chunk in ids.chunks(THREAD_ITEMS_MAX_LIMIT) {
        let saved = read_evicted_items(store, thread_id, &turn.id, chunk).await?;
        for entry in saved.data {
            if let ThreadItemPayload::McpToolCall {
                id,
                status: McpToolCallStatus::Completed,
                result: Some(result),
                ..
            } = entry.item.payload
                && let Some(slot) = missing.remove(&HistoryItemId(Cow::Owned(id)))
            {
                *slot = Some(result);
            }
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(internal_error(format!(
            "saved history is missing completed MCP results for turn {}",
            turn.id
        )))
    }
}

async fn read_evicted_items(
    store: &dyn ThreadStore,
    thread_id: ThreadId,
    turn_id: &str,
    ids: &[HistoryItemId<'_>],
) -> Result<codex_app_server_protocol::ThreadItemsReadResponse, JSONRPCErrorError> {
    let params = ThreadItemsReadParams {
        defer_images: false,
        thread_id: thread_id.to_string(),
        turn_id: turn_id.to_owned(),
        item_ids: ids.iter().map(|id| id.0.to_string()).collect(),
        defer_output: None,
    };
    ThreadRequestProcessor::read_thread_items(store, params).await
}

pub(super) fn merge_turn_history_with_active_turn(turns: &mut Vec<Turn>, active_turn: Turn) {
    let mut active_turn = active_turn;
    if let Some(stored) = turns.iter_mut().find(|turn| turn.id == active_turn.id) {
        merge_active_items(stored, &mut active_turn);
        *stored = active_turn;
    } else {
        turns.push(active_turn);
    }
}

/// The listener can start after work has already emitted retained items. The
/// store supplies that prefix, and the listener adds current and pending items.
fn merge_active_items(stored: &mut Turn, active: &mut Turn) {
    if stored.items_view != TurnItemsView::Full || active.items_view != TurnItemsView::Full {
        return;
    }
    // The listener sees starts and hooks that storage may omit or record in
    // completion order. Keep its order even when a stored payload wins.
    let positions: HashMap<_, _> = active
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| (item.id().to_string(), index))
        .collect();
    let mut retained = Vec::new();
    let mut after = 0;
    for item in std::mem::take(&mut stored.items) {
        if let Some(&index) = positions.get(item.id()) {
            let live = &mut active.items[index];
            if live.completed_at_ms.is_none() && item.completed_at_ms.is_some() {
                *live = item;
            }
            // Parallel commands can complete out of order. Never move the
            // insertion point backwards and reorder stored-only items.
            after = after.max(index + 1);
        } else {
            retained.push((after, item));
        }
    }
    if retained.is_empty() {
        return;
    }

    // Items before the first shared ID form the prefix the listener missed.
    let mut merged = Vec::with_capacity(active.items.len() + retained.len());
    let mut live = std::mem::take(&mut active.items).into_iter();
    let mut consumed = 0;
    for (offset, item) in retained {
        merged.extend(live.by_ref().take(offset - consumed));
        consumed = offset;
        merged.push(item);
    }
    merged.extend(live);
    active.items = merged;
}

fn merge_active_turn_into_page(
    page: &mut codex_app_server_protocol::TurnsPage,
    mut active_turn: Turn,
    params: &codex_app_server_protocol::ThreadResumeInitialTurnsPageParams,
) {
    super::thread_processor::apply_thread_turns_items_view(
        std::slice::from_mut(&mut active_turn),
        params.items_view.unwrap_or(TurnItemsView::Summary),
    );
    let sort_direction = params.sort_direction.unwrap_or(SortDirection::Desc);
    if let Some(stored) = page.data.iter_mut().find(|turn| turn.id == active_turn.id) {
        merge_active_items(stored, &mut active_turn);
        *stored = active_turn;
        return;
    }
    match sort_direction {
        SortDirection::Asc => page.data.push(active_turn),
        SortDirection::Desc => page.data.insert(0, active_turn),
    }
}

pub(super) fn set_thread_status_and_interrupt_stale_turns(
    thread: &mut Thread,
    loaded_status: ThreadStatus,
    has_live_in_progress_turn: bool,
) {
    let status = resolve_thread_status(loaded_status, has_live_in_progress_turn);
    if !matches!(status, ThreadStatus::Active { .. }) {
        for turn in &mut thread.turns {
            if matches!(turn.status, TurnStatus::InProgress) {
                turn.status = TurnStatus::Interrupted;
            }
        }
    }
    thread.status = status;
}

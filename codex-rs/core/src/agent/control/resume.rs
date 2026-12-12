//! Reopens an agent only when its runtime is absent, then returns its effective state.
//! Restores recorded ancestor ownership before loading a suspended descendant.

use super::LocalAgentControl;
use crate::CodexThread;
use crate::agent_communication::AgentCommunicationContext;
use crate::agent_communication::AgentCommunicationKind;
use crate::session::session::Session;
use crate::session_prefix::format_inter_agent_completion_message;
use crate::thread_manager::LoadedSuspendedAgent;
use codex_history::RolloutItem;
use codex_protocol::ThreadId;
use codex_protocol::error::CodexErr;
use codex_protocol::error::Result as CodexResult;
use codex_protocol::items::CollabAgentTool;
use codex_protocol::items::CollabAgentToolCallStatus;
use codex_protocol::items::TurnItem;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::AgentMailOutcome;
use codex_protocol::protocol::AgentStatus;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::MultiAgentVersion;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::SubAgentActivityKind;
use codex_protocol::protocol::SubAgentSource;
use codex_thread_store::ReadThreadParams;
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::sync::Arc;

impl LocalAgentControl {
    /// A cold parent can outlive both a worker and its unread mailbox. Reconcile
    /// accepted assignments against the parent's own saved outcomes before the
    /// first turn. Never load or restart a worker to inspect its status.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn restore_missing_results(&self, parent: &Session, history: &[RolloutItem]) {
        let registry = &self.runtime.registry;
        let Some(recipient) = registry
            .agent_metadata_for_thread(parent.thread_id)
            .and_then(|metadata| metadata.agent_path)
        else {
            return;
        };
        let mut pending = BTreeMap::new();
        for record in history {
            let (id, kind) = match record {
                RolloutItem::EventMsg(EventMsg::SubAgentActivity(event)) => {
                    (event.agent_thread_id, event.kind)
                }
                RolloutItem::EventMsg(EventMsg::ItemCompleted(event))
                    if event.thread_id == parent.thread_id =>
                {
                    match &event.item {
                        TurnItem::SubAgentActivity(item) => (item.agent_thread_id, item.kind),
                        TurnItem::CollabAgentToolCall(call)
                            if call.tool == CollabAgentTool::FollowupTask
                                && call.status == CollabAgentToolCallStatus::Completed
                                && call.sender_thread_id == parent.thread_id =>
                        {
                            let [id] = call.receiver_thread_ids.as_slice() else {
                                continue;
                            };
                            (*id, SubAgentActivityKind::Started)
                        }
                        _ => continue,
                    }
                }
                RolloutItem::ResponseItem(item) => {
                    if let ResponseItem::AgentMessage {
                        author,
                        recipient: target,
                        ..
                    } = &item.item
                        && target == recipient.as_str()
                        && item
                            .metadata
                            .as_ref()
                            .and_then(|metadata| metadata.agent_mail.as_ref())
                            .is_some_and(|mail| mail.outcome.is_some())
                    {
                        pending.remove(author);
                    }
                    continue;
                }
                _ => continue,
            };
            let Some(path) = registry
                .agent_metadata_for_thread(id)
                .and_then(|metadata| metadata.agent_path)
            else {
                continue;
            };
            if path.rsplit_once('/').map(|(owner, _)| owner) != Some(recipient.as_str()) {
                continue;
            }
            match kind {
                SubAgentActivityKind::Started => {
                    pending.insert(path.to_string(), (id, path));
                }
                SubAgentActivityKind::Completed => {
                    pending.remove(path.as_str());
                }
                SubAgentActivityKind::Interacted | SubAgentActivityKind::Interrupted => {}
            }
        }
        if pending.is_empty() {
            return;
        }
        // A surviving worker or a result retained across local eviction still
        // owns delivery. Only synthesize an interruption when both are gone.
        let Ok(state) = self.runtime.upgrade() else {
            return;
        };
        let queued = parent.input_queue.pending_wait_activity(None).await;
        for (id, sender) in pending.into_values() {
            if queued.results.contains(&id) || state.get_thread(id).await.is_ok() {
                continue;
            }
            let Some(message) = format_inter_agent_completion_message(
                recipient.clone(),
                sender.clone(),
                &AgentStatus::Interrupted,
            ) else {
                continue;
            };
            let mut context = AgentCommunicationContext::new(AgentCommunicationKind::Result, id);
            context.result_outcome = Some(AgentMailOutcome::Interrupted);
            if let Err(error) = self
                .send_result(
                    parent.thread_id,
                    recipient.clone(),
                    sender,
                    message,
                    context,
                )
                .await
            {
                tracing::warn!(%id, %error, "failed to restore interrupted assignment");
            }
        }
    }

    /// Load ancestors first so each child inherits its actual parent's runtime and permissions.
    pub(crate) async fn load_suspended_child(
        &self,
        root: &Arc<CodexThread>,
        child_id: ThreadId,
    ) -> CodexResult<LoadedSuspendedAgent> {
        let root_id = root.startup_metadata().thread_id;
        if child_id == root_id || root.multi_agent_version() != Some(MultiAgentVersion::V2) {
            return Err(CodexErr::InvalidRequest(
                "expected a named V2 descendant".to_owned(),
            ));
        }
        let state = self.runtime.upgrade()?;
        let mut chain = Vec::new();
        let mut visited = HashSet::new();
        let mut id = child_id;
        while id != root_id {
            if !visited.insert(id) {
                return Err(CodexErr::InvalidRequest(
                    "cycle in stored agent ancestry".into(),
                ));
            }
            let stored = state
                .read_stored_thread(ReadThreadParams {
                    thread_id: id,
                    include_archived: false,
                    include_history: false,
                })
                .await?;
            let SessionSource::SubAgent(SubAgentSource::ThreadSpawn {
                parent_thread_id,
                agent_path: Some(path),
                ..
            }) = &stored.source
            else {
                return Err(CodexErr::InvalidRequest(format!(
                    "thread {id} is not a named child of {root_id}"
                )));
            };
            if stored
                .parent_thread_id
                .is_some_and(|parent| parent != *parent_thread_id)
                || stored
                    .agent_path
                    .as_deref()
                    .is_some_and(|name| name != path.as_str())
            {
                return Err(CodexErr::InvalidRequest(format!(
                    "inconsistent stored ancestry for {id}"
                )));
            }
            chain.push(id);
            id = *parent_thread_id;
        }
        chain.reverse();
        let mut thread = Arc::clone(root);
        let mut residency = None;
        for id in chain {
            let config = thread.session.get_config().await;
            // Usually root resume registered the name from the graph. This also handles
            // stores without a graph, using the same identity restoration path.
            self.restore_agent_identities(&config, &state, vec![id])
                .await;
            let config = config.as_ref().clone();
            let pin = self
                .ensure_v2_agent_loaded(config, id, Some(thread))
                .await?;
            thread = state.get_thread(id).await?;
            // Allow an idle ancestor to give up its slot while its child reloads at capacity.
            if id == child_id {
                residency = pin;
            }
        }
        Ok(LoadedSuspendedAgent {
            thread,
            _residency: residency,
        })
    }
}

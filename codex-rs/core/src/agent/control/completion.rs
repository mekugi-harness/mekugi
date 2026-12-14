//! Delivers terminal child results and completion activity to the agent tree.
//!
//! Sessions capture terminal state; the controller owns routing and queue-only delivery.
//! Unconsumed results remain available to the source writer through graceful suspension.

use super::LocalAgentControl;
use crate::TurnStartOptions;
use crate::agent::api::AgentTurnOutcome;
use crate::agent_communication::AgentCommunicationContext;
use crate::agent_communication::AgentCommunicationKind;
use crate::agent_communication::FinalCaptureAttachment;
use crate::session_prefix::format_guardian_interruption_message;
use crate::session_prefix::format_inter_agent_completion_message;
use codex_protocol::AgentPath;
use codex_protocol::ResponseItemId;
use codex_protocol::ThreadId;
use codex_protocol::items::SubAgentActivityItem;
use codex_protocol::protocol::AgentMailOutcome;
use codex_protocol::protocol::AgentStatus;
use codex_protocol::protocol::CodexErrorInfo;
use codex_protocol::protocol::InterAgentCommunication;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::SubAgentActivityKind;
use codex_protocol::protocol::SubAgentSource;
use codex_rollout_trace::AgentResultTracePayload;
use codex_rollout_trace::ThreadTraceContext;
use std::sync::Arc;
use tracing::debug;

impl LocalAgentControl {
    /// Routes a captured terminal outcome without retaining the child's live turn context.
    pub(crate) async fn notify_parent_of_terminal_turn(
        &self,
        outcome: AgentTurnOutcome,
        trace: &ThreadTraceContext,
    ) {
        let SessionSource::SubAgent(SubAgentSource::ThreadSpawn {
            parent_thread_id,
            agent_path: Some(child_agent_path),
            ..
        }) = &outcome.source
        else {
            return;
        };
        let parent_thread_id = *parent_thread_id;
        let status = outcome.status;
        let Some(parent_agent_path) = child_agent_path
            .as_str()
            .rsplit_once('/')
            .and_then(|(parent, _)| AgentPath::try_from(parent).ok())
        else {
            return;
        };

        let activity_id = format!("subagent-completed-{}", outcome.turn_id);
        if matches!(status, AgentStatus::Completed(_))
            && let Some(parent_turn_id) = outcome.parent_turn_id
        {
            let initiating_thread_id = match outcome.initiating_agent_path.as_ref() {
                Some(initiating_agent_path) if initiating_agent_path != &parent_agent_path => {
                    self.runtime.resolve_agent_reference(
                        outcome.thread_id,
                        &outcome.source,
                        initiating_agent_path.as_str(),
                    )
                    .await
                    .inspect_err(|err| {
                        debug!(
                            "failed to resolve completed activity initiator {initiating_agent_path}: {err}"
                        );
                    })
                    .ok()
                }
                _ => Some(parent_thread_id),
            };
            if let Some(initiating_thread_id) = initiating_thread_id
                && let Err(err) = self
                    .emit_sub_agent_activity(
                        initiating_thread_id,
                        parent_turn_id,
                        SubAgentActivityItem {
                            assignment: None,
                            model: None,
                            reasoning_effort: None,
                            id: activity_id.clone(),
                            kind: SubAgentActivityKind::Completed,
                            agent_thread_id: outcome.thread_id,
                            agent_path: child_agent_path.clone(),
                        },
                    )
                    .await
            {
                debug!(
                    "failed to emit completed activity to initiating thread {initiating_thread_id}: {err}"
                );
            }
        }

        let message = match (&status, &outcome.error_info) {
            (AgentStatus::Errored(error), Some(CodexErrorInfo::TooManyDenials)) => {
                Some(format_guardian_interruption_message(
                    parent_agent_path.clone(),
                    child_agent_path.clone(),
                    error,
                ))
            }
            _ => format_inter_agent_completion_message(
                parent_agent_path.clone(),
                child_agent_path.clone(),
                &status,
            ),
        };
        let Some(mut message) = message else {
            return;
        };
        let mut context =
            AgentCommunicationContext::new(AgentCommunicationKind::Result, outcome.thread_id);
        context.result_outcome = match (&status, &outcome.error_info) {
            (AgentStatus::Completed(_), _) => Some(AgentMailOutcome::Completed { activity_id }),
            (AgentStatus::Errored(_), Some(CodexErrorInfo::TooManyDenials))
            | (AgentStatus::Interrupted | AgentStatus::Shutdown, _) => {
                Some(AgentMailOutcome::Interrupted)
            }
            (AgentStatus::Errored(_) | AgentStatus::NotFound, _) => Some(AgentMailOutcome::Failed),
            (AgentStatus::PendingInit | AgentStatus::Running, _) => None,
        };
        if let AgentStatus::Completed(answer) = &status {
            context.result_operation = Some(outcome.turn_id.clone());
            let sources = answer
                .as_deref()
                .map(crate::context_sources::completion_sources)
                .unwrap_or_default();
            if !sources.is_empty() {
                match FinalCaptureAttachment::freeze(
                    outcome.change_history_dir.clone(),
                    parent_thread_id,
                    sources,
                )
                .await
                {
                    Ok((capture, diagnostics)) => {
                        if !capture.changes.is_empty() {
                            context.final_capture = Some(Arc::new(capture));
                        }
                        for error in diagnostics {
                            message.push_str(&format!("\nCONTENT NOT ATTACHED: {error}\n"));
                        }
                    }
                    Err(error) => message.push_str(&format!("\nCONTENT NOT ATTACHED: {error}\n")),
                }
            }
        }
        let trace_message = trace.is_enabled().then(|| message.clone());
        let delivery = self
            .send_result(
                parent_thread_id,
                parent_agent_path,
                child_agent_path.clone(),
                message,
                context,
            )
            .await;
        if let Err(err) = delivery {
            debug!("failed to notify parent thread {parent_thread_id}: {err}");
            return;
        }
        if let Some(message) = trace_message {
            trace.record_agent_result_interaction(
                outcome.turn_id.as_str(),
                parent_thread_id,
                &AgentResultTracePayload {
                    child_agent_path: child_agent_path.as_str(),
                    message: &message,
                    status: &status,
                },
            );
        }
    }

    pub(super) async fn send_result(
        &self,
        parent: ThreadId,
        recipient: AgentPath,
        sender: AgentPath,
        message: String,
        context: AgentCommunicationContext,
    ) -> codex_protocol::error::Result<String> {
        let mut communication = InterAgentCommunication::new(
            sender,
            recipient,
            Vec::new(),
            message,
            /*trigger_turn*/ false,
        );
        communication.id = Some(ResponseItemId::with_suffix("amsg", uuid::Uuid::now_v7()));
        self.send_inter_agent_communication(
            parent,
            communication,
            context,
            TurnStartOptions::default(),
        )
        .await
    }
}

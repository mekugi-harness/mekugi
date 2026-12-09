use codex_protocol::ThreadId;
use codex_protocol::items::CollabAgentTool;
use codex_protocol::items::CollabAgentToolCallItem;
use codex_protocol::items::CollabAgentToolCallStatus;

use crate::tools::context::ToolInvocation;

/// Records private collaborator analytics without emitting another public tool item.
pub(super) struct ToolCallAnalytics {
    item: CollabAgentToolCallItem,
}

impl ToolCallAnalytics {
    pub(super) fn new(invocation: &ToolInvocation, tool: CollabAgentTool) -> Self {
        Self {
            item: CollabAgentToolCallItem {
                observation: None,
                id: invocation.call_id.clone(),
                tool,
                status: CollabAgentToolCallStatus::Interrupted,
                sender_thread_id: invocation.session.thread_id,
                receiver_thread_ids: Vec::new(),
                receiver_agents: Vec::new(),
                prompt: None,
                model: None,
                reasoning_effort: None,
                agents_states: Default::default(),
            },
        }
    }

    pub(super) fn set_receiver(&mut self, thread_id: ThreadId) {
        self.item.receiver_thread_ids = vec![thread_id];
    }

    // Reuse the invocation identity without changing the private analytics payload.
    pub(super) fn observation(
        &self,
        names: Vec<String>,
        prompt: Option<String>,
        status: CollabAgentToolCallStatus,
    ) -> CollabAgentToolCallItem {
        CollabAgentToolCallItem {
            status,
            prompt,
            observation: Some(super::CollabAgentObservation {
                agent_names: names,
                wait: None,
            }),
            ..self.item.clone()
        }
    }

    pub(super) fn finish<T, E>(mut self, result: &Result<T, E>) {
        self.item.status = if result.is_ok() {
            CollabAgentToolCallStatus::Completed
        } else {
            CollabAgentToolCallStatus::Failed
        };
    }
}

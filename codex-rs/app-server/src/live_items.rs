//! Unfinished typed notifications supplement the persisted history builder.
//! A fresh handle per turn isolates stale command callbacks from later turns.
use codex_app_server_protocol::ItemStartedNotification;
use codex_app_server_protocol::ServerNotification;
use codex_app_server_protocol::ThreadItem;
use codex_app_server_protocol::ThreadItemPayload;
use codex_app_server_protocol::Turn;
use codex_app_server_protocol::TurnItemsView;
use codex_core::CodexThread;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::Weak;

#[derive(Clone)]
pub(crate) struct LiveItems(Arc<Mutex<Pending>>);

struct Pending {
    turn_id: String,
    items: Vec<ItemStartedNotification>,
}

impl LiveItems {
    pub(crate) fn new(turn_id: &str) -> Self {
        Self(Arc::new(Mutex::new(Pending {
            turn_id: turn_id.to_owned(),
            items: Vec::new(),
        })))
    }

    pub(crate) fn observe(&self, notification: &ServerNotification) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .observe(notification);
    }

    pub(crate) fn latest_action(&self, thread: &Weak<CodexThread>) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .items
            .iter()
            .rev()
            .find_map(|start| crate::thread_activity::action(&start.item.payload, thread))
    }

    pub(crate) fn snapshot(&self) -> Vec<ItemStartedNotification> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .items
            .clone()
    }
}

impl Pending {
    fn update_item(&mut self, turn_id: &str, item_id: &str, update: impl FnOnce(&mut ThreadItem)) {
        if turn_id == self.turn_id
            && let Some(start) = self.items.iter_mut().find(|s| s.item.id() == item_id)
        {
            update(&mut start.item);
        }
    }

    fn observe(&mut self, notification: &ServerNotification) {
        match notification {
            ServerNotification::ItemStarted(start) if self.turn_id == start.turn_id => {
                if !self.items.iter().any(|s| s.item.id() == start.item.id()) {
                    self.items.push(start.clone());
                }
            }
            ServerNotification::ItemCompleted(end) if self.turn_id == end.turn_id => {
                self.items.retain(|s| s.item.id() != end.item.id());
            }
            ServerNotification::AgentMessageDelta(notification) => {
                self.update_item(&notification.turn_id, &notification.item_id, |item| {
                    if let ThreadItemPayload::AgentMessage { text, .. } = &mut item.payload {
                        text.push_str(&notification.delta);
                    }
                });
            }
            ServerNotification::ReasoningSummaryTextDelta(notification) => {
                self.update_item(&notification.turn_id, &notification.item_id, |item| {
                    if let ThreadItemPayload::Reasoning { summary, .. } = &mut item.payload {
                        append_indexed_text(
                            summary,
                            notification.summary_index,
                            &notification.delta,
                        );
                    }
                });
            }
            ServerNotification::ReasoningSummaryPartAdded(notification) => {
                self.update_item(&notification.turn_id, &notification.item_id, |item| {
                    if let ThreadItemPayload::Reasoning { summary, .. } = &mut item.payload {
                        append_indexed_text(summary, notification.summary_index, "");
                    }
                });
            }
            ServerNotification::ReasoningTextDelta(notification) => {
                self.update_item(&notification.turn_id, &notification.item_id, |item| {
                    if let ThreadItemPayload::Reasoning { content, .. } = &mut item.payload {
                        append_indexed_text(
                            content,
                            notification.content_index,
                            &notification.delta,
                        );
                    }
                });
            }
            ServerNotification::CommandExecutionOutputDelta(notification) => {
                self.update_item(&notification.turn_id, &notification.item_id, |item| {
                    if let ThreadItemPayload::CommandExecution {
                        aggregated_output, ..
                    } = &mut item.payload
                    {
                        append_capped_command_output(aggregated_output, &notification.delta);
                    }
                });
            }
            ServerNotification::FileChangePatchUpdated(notification) => {
                self.update_item(&notification.turn_id, &notification.item_id, |item| {
                    if let ThreadItemPayload::FileChange { changes, .. } = &mut item.payload {
                        changes.clone_from(&notification.changes);
                    }
                });
            }

            _ => {}
        }
    }
}

/// Integrate after evicted payloads have been restored. An empty in-flight
/// agent message has not been evicted and should not trigger a store lookup.
pub(crate) fn overlay(turn: &mut Turn, pending: &[ItemStartedNotification]) {
    if pending.is_empty() || turn.items_view == TurnItemsView::NotLoaded {
        return;
    }
    for start in pending {
        if let Some(item) = turn
            .items
            .iter_mut()
            .find(|item| item.id() == start.item.id())
        {
            // Keep approval state and original media from the history builder.
            if item.completed_at_ms.is_none()
                && matches!(
                    start.item.payload,
                    ThreadItemPayload::AgentMessage { .. }
                        | ThreadItemPayload::Reasoning { .. }
                        | ThreadItemPayload::CommandExecution { .. }
                        | ThreadItemPayload::FileChange { .. }
                )
            {
                item.payload.clone_from(&start.item.payload);
                item.started_at_ms = start.item.started_at_ms;
            }
        } else {
            turn.items.push(start.item.clone());
        }
    }
    if turn.items_view == TurnItemsView::Summary {
        turn.items = turn.items_view.project_items(&turn.items);
    }
}

const COMMAND_OUTPUT_CHAR_LIMIT: usize = 20_000;
const TRUNCATED_OUTPUT_PREFIX: &str = "[output truncated]\n";
fn append_indexed_text(parts: &mut Vec<String>, index: i64, delta: &str) {
    let Ok(index) = usize::try_from(index) else {
        return;
    };
    // A malformed provider index could otherwise allocate millions of empty strings.
    if index >= 1024 {
        return;
    }
    if parts.len() <= index {
        parts.resize(index + 1, String::new());
    }
    parts[index].push_str(delta);
}

fn append_capped_command_output(output: &mut Option<String>, delta: &str) {
    if delta.is_empty() {
        return;
    }
    let output = output.get_or_insert_with(String::new);
    if let Some(start) = excess_output_bytes(delta) {
        output.clear();
        output.push_str(TRUNCATED_OUTPUT_PREFIX);
        output.push_str(&delta[start..]);
        return;
    }
    let truncated = output.starts_with(TRUNCATED_OUTPUT_PREFIX);
    output.push_str(delta);
    let prefix_len = if truncated {
        TRUNCATED_OUTPUT_PREFIX.len()
    } else {
        0
    };
    if let Some(start) = excess_output_bytes(&output[prefix_len..]) {
        output.replace_range(..prefix_len + start, TRUNCATED_OUTPUT_PREFIX);
    }
}

fn excess_output_bytes(text: &str) -> Option<usize> {
    if text.len() <= COMMAND_OUTPUT_CHAR_LIMIT {
        return None;
    }
    text.char_indices()
        .rev()
        .nth(COMMAND_OUTPUT_CHAR_LIMIT)
        .map(|(offset, ch)| offset + ch.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codex_app_server_protocol::ItemCompletedNotification;
    use pretty_assertions::assert_eq;

    #[test]
    fn replay_ignores_stale_turns_and_drops_completed_items() {
        let live = LiveItems::new("turn-1");
        let mut stale = started(agent_message("old", ""));
        stale.turn_id = "turn-0".to_string();
        live.observe(&ServerNotification::ItemStarted(stale));
        let first = started(agent_message("a", ""));
        let second = started(agent_message("b", ""));
        for item in [&first, &second, &first] {
            live.observe(&ServerNotification::ItemStarted(item.clone()));
        }
        live.observe(&ServerNotification::ItemCompleted(completed(
            agent_message("a", "done"),
        )));
        assert_eq!(live.snapshot(), vec![second]);
    }

    #[test]
    fn bounded_command_tail_preserves_multibyte_characters() {
        let mut output = None;
        append_capped_command_output(&mut output, &"界".repeat(20_010));
        append_capped_command_output(&mut output, "β");
        assert_eq!(
            output,
            Some(format!("{TRUNCATED_OUTPUT_PREFIX}{}β", "界".repeat(19_999)))
        );
    }

    #[test]
    fn malformed_reasoning_index_does_not_grow_snapshot() {
        let mut parts = Vec::new();
        append_indexed_text(&mut parts, i64::MAX, "bad");
        append_indexed_text(&mut parts, -1, "bad");
        append_indexed_text(&mut parts, 1, "good");
        assert_eq!(parts, ["", "good"]);
    }
    fn started(payload: ThreadItemPayload) -> ItemStartedNotification {
        ItemStartedNotification::new(
            "thread-1".to_string(),
            "turn-1".to_string(),
            payload,
            /*started_at_ms*/ 100,
        )
    }

    fn completed(payload: ThreadItemPayload) -> ItemCompletedNotification {
        ItemCompletedNotification::new(
            "thread-1".to_string(),
            "turn-1".to_string(),
            payload,
            /*started_at_ms*/ None,
            /*completed_at_ms*/ 200,
        )
    }

    fn agent_message(id: &str, text: &str) -> ThreadItemPayload {
        ThreadItemPayload::AgentMessage {
            moderation: None,
            id: id.to_string(),
            text: text.to_string(),
            phase: None,
            memory_citation: None,
            delivery: None,
            questions: None,
        }
    }
}

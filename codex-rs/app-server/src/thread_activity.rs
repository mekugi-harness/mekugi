//! One bounded action per live runtime. Roster observation does not subscribe
//! clients to child requests, replay history, or keep a child loaded.
use crate::live_items::LiveItems;
use crate::outgoing_message::OutgoingMessageSender;
use codex_app_server_protocol::CollabAgentTool;
use codex_app_server_protocol::CommandDisplay;
use codex_app_server_protocol::CommandStepDetail;
use codex_app_server_protocol::CommandStepKind;
use codex_app_server_protocol::ServerNotification;
use codex_app_server_protocol::ThreadActivityUpdatedNotification;
use codex_app_server_protocol::ThreadItemPayload;
use codex_core::CodexThread;
use codex_protocol::ThreadId;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::Weak;

const MAX_LABEL_BYTES: usize = 160;

struct DisplayedWait {
    turn_id: String,
    item_id: String,
}

#[derive(Clone)]
pub(crate) struct FamilyActivity {
    thread: Weak<CodexThread>,
    thread_id: ThreadId,
    // Only the identity behind the displayed label. LiveItems owns pending calls.
    displayed_wait: Arc<Mutex<Option<DisplayedWait>>>,
}

impl FamilyActivity {
    pub(crate) fn new(thread: Weak<CodexThread>, thread_id: ThreadId) -> Self {
        Self {
            thread,
            thread_id,
            displayed_wait: Default::default(),
        }
    }

    pub(crate) async fn publish(
        &self,
        notification: &ServerNotification,
        live_items: Option<&LiveItems>,
        outgoing: &OutgoingMessageSender,
    ) {
        let mut wait = None;
        let action = match notification {
            ServerNotification::ItemStarted(n) => {
                let Some(action) = action(&n.item.payload, &self.thread) else {
                    return;
                };
                if is_wait(&n.item.payload) {
                    wait = Some(DisplayedWait {
                        turn_id: n.turn_id.clone(),
                        item_id: n.item.id().to_owned(),
                    });
                }
                Some(action)
            }
            ServerNotification::ItemCompleted(n) if is_wait(&n.item.payload) => {
                if !self
                    .displayed_wait
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .is_some_and(|wait| wait.turn_id == n.turn_id && wait.item_id == n.item.id())
                {
                    return;
                }
                live_items
                    .and_then(LiveItems::latest_wait)
                    .and_then(|item| {
                        wait = Some(DisplayedWait {
                            turn_id: n.turn_id.clone(),
                            item_id: item.id().to_owned(),
                        });
                        action(&item, &self.thread)
                    })
            }
            ServerNotification::ItemCompleted(n) => {
                let Some(action) = action(&n.item.payload, &self.thread) else {
                    return;
                };
                Some(action)
            }
            ServerNotification::TurnStarted(_) | ServerNotification::TurnCompleted(_) => None,
            ServerNotification::FileChangePatchUpdated(n) if !n.changes.is_empty() => {
                Some("Preparing edits".to_owned())
            }
            ServerNotification::CodeModeInputDelta(n) if n.offset == 0 => {
                Some("Preparing a tool call".to_owned())
            }
            _ => return,
        };
        let Some(thread) = self.thread.upgrade() else {
            return;
        };
        // Distinct waits can render the same text. Transfer ownership even if
        // the notification itself is deduplicated below.
        *self
            .displayed_wait
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = wait;
        let root = thread.agent_root_id();
        let update = ThreadActivityUpdatedNotification {
            root_thread_id: root.to_string(),
            thread_id: self.thread_id.to_string(),
            activity: action,
        };
        if !thread
            .thread_extension_data()
            .insert_if(update.clone(), |previous| {
                previous.and_then(|n| n.activity.as_ref()) != update.activity.as_ref()
            })
        {
            return;
        }
        outgoing
            .send_family_notification(root, ServerNotification::ThreadActivityUpdated(update))
            .await;
    }
}

pub(crate) fn is_wait(item: &ThreadItemPayload) -> bool {
    matches!(
        item,
        ThreadItemPayload::CollabAgentToolCall {
            tool: CollabAgentTool::Wait,
            ..
        }
    )
}

// Only agent-to-agent activity takes a subject. All other details stay in the
// transcript, including streamed text and tool inputs and outputs.
fn action(item: &ThreadItemPayload, thread: &Weak<CodexThread>) -> Option<String> {
    use ThreadItemPayload as Item;
    let label = match item {
        Item::UserMessage { .. } | Item::HookPrompt { .. } | Item::HookRun { .. } => return None,
        Item::FunctionCallOutput {
            source_receipts, ..
        } => {
            if source_receipts.last()?.diagnostic.is_some() {
                "Source not attached"
            } else {
                "Source attached"
            }
        }
        Item::AgentMessage { .. } => "Writing",
        Item::Reasoning { .. } => "Thinking",
        Item::CommandExecution { display, .. } => return Some(command_action(display.as_ref())),
        Item::FileChange { .. } => "Editing files",
        Item::McpToolCall { .. } | Item::DynamicToolCall { .. } => "Calling a tool",
        Item::CollabAgentToolCall {
            tool,
            receiver_thread_ids,
            observation,
            ..
        } => {
            use codex_app_server_protocol::CollabAgentTool::*;
            let (verb, generic) = match tool {
                SpawnAgent => ("Spawning", "Spawning an agent"),
                SendInput => ("Sending input to", "Sending input"),
                ResumeAgent => ("Resuming", "Resuming an agent"),
                Wait => ("Waiting for", "Waiting for agents"),
                CloseAgent => ("Closing", "Closing an agent"),
                SendMessage => ("Messaging", "Messaging an agent"),
                FollowupTask => ("Assigning follow-up to", "Assigning follow-up"),
                InterruptAgent => ("Interrupting", "Interrupting an agent"),
                ListAgents => return Some("Listing agents".to_owned()),
                InspectAgent => ("Inspecting", "Inspecting an agent"),
            };
            let names = receiver_thread_ids
                .iter()
                .enumerate()
                .filter_map(|(index, id)| {
                    observation
                        .as_ref()
                        .and_then(|observation| observation.agent_names.get(index))
                        .and_then(|name| recipient_name(name))
                        .map(str::to_owned)
                        .or_else(|| {
                            thread
                                .upgrade()?
                                .known_agent_name(ThreadId::from_string(id).ok()?)
                        })
                });
            return Some(with_recipients(verb, generic, names));
        }
        Item::SubAgentActivity {
            agent_path, kind, ..
        } => {
            use codex_app_server_protocol::SubAgentActivityKind::*;
            let (verb, generic) = match kind {
                Started => ("Spawning", "Spawning an agent"),
                Interacted => ("Contacting", "Contacting an agent"),
                Interrupted => ("Interrupting", "Interrupting an agent"),
                Completed => ("Agent finished:", "Agent finished"),
            };
            return Some(with_recipients(verb, generic, recipient_name(agent_path)));
        }
        Item::AgentMail { recipient, .. } => {
            return Some(with_recipients(
                "Mail for",
                "Receiving agent mail",
                recipient_name(recipient),
            ));
        }
        Item::AgentSideQuestion(item) => {
            return Some(with_recipients(
                "Asking",
                "Asking an agent",
                recipient_name(&item.target),
            ));
        }
        Item::WebSearch(_) => "Searching the web",
        Item::ImageView { .. } => "Viewing an image",
        Item::Sleep(_) => "Waiting",
        Item::ImageGeneration(_) => "Generating an image",
        Item::EnteredReviewMode { .. } | Item::ExitedReviewMode { .. } => "Reviewing",
        Item::ContextCompaction {
            summary_free: true, ..
        }
        | Item::ContextResetOutcome { .. } => "Resetting context",
        Item::ContextCompaction { .. } => "Compacting context",
    };
    Some(label.to_owned())
}

fn command_action(display: Option<&CommandDisplay>) -> String {
    use CommandStepKind::*;
    let Some(display) = display else {
        return "Running a command".to_owned();
    };
    let label = match display.step_kinds.first() {
        Some(Read) => {
            return match display.step_details.first() {
                Some(Some(CommandStepDetail::Reads { targets }))
                    if !targets.is_empty()
                        && targets.iter().all(|target| {
                            target.path != "-" && !target.path.contains(['*', '?', '[', '{'])
                        }) =>
                {
                    format!(
                        "Reading {} {}",
                        targets.len(),
                        if targets.len() == 1 { "file" } else { "files" }
                    )
                }
                _ => "Reading files".to_owned(),
            };
        }
        Some(Search) => "Searching patterns",
        Some(List) => "Listing files",
        Some(Inspect) => "Inspecting environment",
        Some(Stage) => "Staging changes",
        Some(Commit) => "Committing changes",
        Some(Skill) => "Reading a skill",
        Some(Run) | None => "Running a command",
    };
    label.to_owned()
}

fn recipient_name(reference: &str) -> Option<&str> {
    if let Some((_, name)) = reference.rsplit_once('/') {
        return (!name.is_empty()).then_some(name);
    }
    (!reference.is_empty() && ThreadId::from_string(reference).is_err()).then_some(reference)
}

fn with_recipients(
    verb: &str,
    generic: &str,
    names: impl IntoIterator<Item = impl AsRef<str>>,
) -> String {
    let mut label = verb.to_owned();
    let mut separator = " ";
    for name in names {
        let name = name.as_ref();
        if label.len() + separator.len() + name.len() > MAX_LABEL_BYTES {
            break;
        }
        label.push_str(separator);
        label.push_str(name);
        separator = ", ";
    }
    if label.len() == verb.len() {
        generic.to_owned()
    } else {
        label
    }
}

#[cfg(test)]
#[path = "thread_activity_tests.rs"]
mod tests;

//! One bounded action per live runtime. Roster observation does not subscribe
//! clients to child requests, replay history, or keep a child loaded.
use crate::live_items::LiveItems;
use crate::outgoing_message::OutgoingMessageSender;
use crate::reasoning_title::ReasoningTitle;
use crate::reasoning_title::bound_label;
use crate::thread_status::ThreadWatchManager;
use codex_app_server_protocol::CommandDisplay;
use codex_app_server_protocol::CommandStepDetail;
use codex_app_server_protocol::CommandStepKind;
use codex_app_server_protocol::ServerNotification;
use codex_app_server_protocol::ThreadActiveFlag;
use codex_app_server_protocol::ThreadActivityUpdatedNotification;
use codex_app_server_protocol::ThreadItemPayload;
use codex_core::CodexThread;
use codex_protocol::ThreadId;
use codex_protocol::protocol::LiveActivityEvent;
use codex_protocol::protocol::LiveActivityKind;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::Weak;

pub(crate) const MAX_LABEL_BYTES: usize = 160;
const MAX_CODE_MODE_SCAN_BYTES: usize = 16 * 1024;

struct ActiveLiveActivity {
    id: String,
    kind: LiveActivityKind,
    /// The next action or, by default, the command being awaited.
    wait_label: Option<String>,
}

#[derive(Default)]
struct DraftActivity {
    item_id: String,
    source: String,
    scan_from: usize,
    call_label: Option<&'static str>,
    preview: bool,
}

#[derive(Default)]
struct ActivityState {
    waiting_for_response: bool,
    waiting_for_retry: bool,
    live_activities: Vec<ActiveLiveActivity>,
    draft: Option<DraftActivity>,
    /// Held between events until the next summary, a steering user message, or
    /// the end of the turn.
    reasoning: ReasoningTitle,
}

impl ActivityState {
    fn work_wait(&self) -> Option<ThreadActiveFlag> {
        match self.live_activities.last().map(|activity| activity.kind) {
            Some(LiveActivityKind::CommandWait | LiveActivityKind::ForegroundCommand) => {
                Some(ThreadActiveFlag::WaitingOnCommand)
            }
            Some(LiveActivityKind::ReminderWait) => Some(ThreadActiveFlag::WaitingOnReminder),
            Some(LiveActivityKind::FsRead | LiveActivityKind::FsEdit) => None,
            None if self.waiting_for_retry => Some(ThreadActiveFlag::WaitingOnRetry),
            None => None,
        }
    }

    /// A new thought means the model moved on, as when steering detaches a cell
    /// from its command. Open waits then no longer describe the agent.
    fn note_thought(&mut self) {
        for activity in &mut self.live_activities {
            activity.wait_label = None;
        }
    }
}

#[derive(Clone)]
pub(crate) struct FamilyActivity {
    watch: ThreadWatchManager,
    thread: Weak<CodexThread>,
    thread_id: ThreadId,
    // Tracks non-item live activities and streamed tool-call drafts. LiveItems owns open items.
    state: Arc<Mutex<ActivityState>>,
}

impl FamilyActivity {
    pub(crate) fn new(
        thread: Weak<CodexThread>,
        thread_id: ThreadId,
        watch: ThreadWatchManager,
    ) -> Self {
        Self {
            watch,
            thread,
            thread_id,
            state: Default::default(),
        }
    }

    pub(crate) async fn publish(
        &self,
        notification: &ServerNotification,
        live_items: Option<&LiveItems>,
        outgoing: &OutgoingMessageSender,
    ) {
        let (next, clear_wait) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match notification {
                ServerNotification::ItemStarted(n) => {
                    if matches!(n.item.payload, ThreadItemPayload::UserMessage { .. }) {
                        state.reasoning = ReasoningTitle::default();
                        (self.resolve_activity(&state, live_items), false)
                    } else {
                        let Some(started_action) = action(&n.item.payload, &self.thread) else {
                            return;
                        };
                        (
                            self.resolve_activity(&state, live_items)
                                .or(Some(started_action.label)),
                            false,
                        )
                    }
                }
                ServerNotification::ItemCompleted(n) => {
                    if state
                        .draft
                        .as_ref()
                        .is_some_and(|draft| draft.item_id == n.item.id())
                    {
                        state.draft = None;
                    }
                    match &n.item.payload {
                        ThreadItemPayload::Reasoning { id, summary, .. }
                            if state.reasoning.complete(id, summary) =>
                        {
                            state.note_thought();
                        }
                        ThreadItemPayload::UserMessage { .. } => {
                            state.reasoning = ReasoningTitle::default();
                        }
                        _ => {}
                    }
                    (self.resolve_activity(&state, live_items), false)
                }
                ServerNotification::ReasoningSummaryPartAdded(n) => {
                    if !state.reasoning.append(&n.item_id, n.summary_index, "") {
                        return;
                    }
                    state.note_thought();
                    (self.resolve_activity(&state, live_items), false)
                }
                ServerNotification::ReasoningSummaryTextDelta(n) => {
                    if !state
                        .reasoning
                        .append(&n.item_id, n.summary_index, &n.delta)
                    {
                        return;
                    }
                    state.note_thought();
                    (self.resolve_activity(&state, live_items), false)
                }
                ServerNotification::TurnStarted(_) | ServerNotification::TurnCompleted(_) => {
                    let had_wait = state.work_wait().is_some();
                    *state = ActivityState::default();
                    (None, had_wait)
                }
                ServerNotification::FileChangePatchUpdated(n) => {
                    // Preview frames interleave with input deltas for the same call.
                    // Keep the source so the next delta can complete a split call.
                    if let Some(draft) = state.draft.as_mut().filter(|d| d.item_id == n.item_id) {
                        draft.preview = !n.changes.is_empty();
                    } else if !n.changes.is_empty() {
                        state.draft = Some(DraftActivity {
                            item_id: n.item_id.clone(),
                            preview: true,
                            ..Default::default()
                        });
                    } else {
                        return;
                    }
                    (self.resolve_activity(&state, live_items), false)
                }
                ServerNotification::CodeModeInputDelta(n) => {
                    if n.offset == 0 {
                        state.draft = None;
                    }
                    let draft = state.draft.get_or_insert_with(|| DraftActivity {
                        item_id: n.call_id.clone(),
                        ..Default::default()
                    });
                    if draft.item_id != n.call_id || draft.source.len() != n.offset as usize {
                        return;
                    }
                    let remaining = MAX_CODE_MODE_SCAN_BYTES - draft.source.len();
                    let delta = &n.delta[..n.delta.floor_char_boundary(remaining)];
                    if !draft.append(delta) && n.offset != 0 {
                        return;
                    }
                    (self.resolve_activity(&state, live_items), false)
                }
                _ => return,
            }
        };
        if clear_wait {
            self.watch
                .note_work_wait(&self.thread_id.to_string(), None)
                .await;
        }
        self.emit(next, outgoing).await;
    }

    pub(crate) async fn publish_live_activity(
        &self,
        event: &LiveActivityEvent,
        live_items: Option<&LiveItems>,
        outgoing: &OutgoingMessageSender,
    ) {
        let (next, previous_wait, wait) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let previous_wait = state.work_wait();
            match event {
                LiveActivityEvent::RetryWait { waiting } => state.waiting_for_retry = *waiting,
                LiveActivityEvent::ResponseWaitStarted => state.waiting_for_response = true,
                LiveActivityEvent::ResponseWaitEnded => state.waiting_for_response = false,
                LiveActivityEvent::Started {
                    activity_id,
                    kind,
                    commands,
                    label,
                } => {
                    state.live_activities.push(ActiveLiveActivity {
                        id: activity_id.clone(),
                        kind: *kind,
                        wait_label: label
                            .as_ref()
                            .map(|label| {
                                let text = codex_secrets::redact_secrets(label.clone());
                                bound_label(
                                    &text.split_whitespace().collect::<Vec<_>>().join(" "),
                                    MAX_LABEL_BYTES,
                                )
                            })
                            .or_else(|| command_wait_label(commands)),
                    });
                }
                LiveActivityEvent::Completed { activity_id } => {
                    state.live_activities.retain(|item| item.id != *activity_id);
                }
                LiveActivityEvent::DraftFinished { call_id } => {
                    if state
                        .draft
                        .as_ref()
                        .is_none_or(|draft| draft.item_id != *call_id)
                    {
                        return;
                    }
                    state.draft = None;
                }
            }
            (
                self.resolve_activity(&state, live_items),
                previous_wait,
                state.work_wait(),
            )
        };
        if previous_wait != wait {
            self.watch
                .note_work_wait(&self.thread_id.to_string(), wait)
                .await;
        }
        self.emit(next, outgoing).await;
    }

    /// Waits on agents, named commands, retries and a silent model describe the
    /// thread better than its last thought. Otherwise the reasoning title says
    /// what the agent is doing, and generic operation labels only fill in
    /// without one.
    fn resolve_activity(
        &self,
        state: &ActivityState,
        live_items: Option<&LiveItems>,
    ) -> Option<String> {
        let operation = if let Some(active) = state.live_activities.last() {
            Some(match &active.wait_label {
                Some(label) => Action {
                    label: label.clone(),
                    outranks_reasoning: true,
                },
                None => Action::generic(live_activity_action(active.kind)),
            })
        } else if let Some(draft) = &state.draft {
            Some(Action::generic(if draft.preview {
                "Preparing edits"
            } else {
                draft.call_label.unwrap_or("Preparing a tool call")
            }))
        } else {
            live_items.and_then(|items| items.latest_action(&self.thread))
        };
        if let Some(action) = &operation
            && action.outranks_reasoning
        {
            return Some(action.label.clone());
        }
        if state.waiting_for_retry
            && let Some(message) = self
                .thread
                .upgrade()
                .and_then(|thread| thread.active_retry_wait_message())
        {
            return Some(message);
        }
        if operation.is_none() && state.waiting_for_response {
            return Some("Waiting for model response".to_owned());
        }
        state
            .reasoning
            .get()
            .map(str::to_owned)
            .or(operation.map(|action| action.label))
    }

    async fn emit(&self, action: Option<String>, outgoing: &OutgoingMessageSender) {
        let Some(thread) = self.thread.upgrade() else {
            return;
        };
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

fn live_activity_action(kind: LiveActivityKind) -> &'static str {
    match kind {
        LiveActivityKind::CommandWait | LiveActivityKind::ForegroundCommand => {
            "Waiting for a command"
        }
        LiveActivityKind::ReminderWait => "Waiting for a reminder",
        LiveActivityKind::FsRead => "Reading files",
        LiveActivityKind::FsEdit => "Editing files",
    }
}

/// Family members see this label, so secrets are redacted and only the start of
/// the script is shown. Leading setup such as `cd` does not identify a command.
fn command_wait_label(commands: &[String]) -> Option<String> {
    let (first, rest) = commands.split_first()?;
    let script = codex_secrets::redact_secrets(first.clone());
    let steps = codex_shell_command::bash::display_steps(&script);
    let start = steps
        .and_then(|(steps, _)| {
            let step = steps.into_iter().find(|step| {
                !matches!(
                    step.split_whitespace().next(),
                    Some("cd" | "set" | "export" | "source" | ".")
                )
            })?;
            // Steps are slices of the script.
            Some(step.as_ptr() as usize - script.as_ptr() as usize)
        })
        .unwrap_or(0);
    let mut lines = script[start..].trim().lines();
    let mut command = lines.next()?.trim_end().to_owned();
    if lines.next().is_some() {
        command.push_str(" …");
    }
    let prefix = "Waiting for ";
    let suffix = match rest.len() {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let command = bound_label(&command, MAX_LABEL_BYTES - prefix.len() - suffix.len());
    Some(format!("{prefix}{command}{suffix}"))
}

impl DraftActivity {
    // Only an opening parenthesis can introduce a call. Resume after the
    // last one outside comments and strings, retaining split members.
    fn append(&mut self, delta: &str) -> bool {
        self.source.push_str(delta);
        if !delta.contains('(') {
            return false;
        }
        let source = self.source.as_str();
        let bytes = source.as_bytes();
        let len = bytes.len();
        let mut i = self.scan_from;
        let mut changed = false;
        while i < len {
            match bytes[i] {
                b'/' if i + 1 < len && bytes[i + 1] == b'/' => {
                    i += 2;
                    while i < len && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
                b'/' if i + 1 < len && bytes[i + 1] == b'*' => {
                    i += 2;
                    while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                        i += 1;
                    }
                    i = (i + 2).min(len);
                }
                b'\'' | b'"' | b'`' => {
                    let quote = bytes[i];
                    i += 1;
                    while i < len {
                        if bytes[i] == b'\\' {
                            i = (i + 2).min(len);
                        } else if bytes[i] == quote {
                            i += 1;
                            break;
                        } else {
                            i += 1;
                        }
                    }
                }
                b if is_ident_start(b) => {
                    let start = i;
                    i += 1;
                    while i < len && is_ident_continue(bytes[i]) {
                        i += 1;
                    }
                    let root = &source[start..i];
                    if matches!(root, "tools" | "fs" | "utils" | "ui")
                        && (start == 0 || bytes[start - 1] != b'.')
                        && let Some((method, after_call)) = parse_member_call(source, i)
                    {
                        self.call_label = code_mode_call_action(root, method);
                        self.preview = false;
                        changed = true;
                        i = after_call;
                        self.scan_from = i;
                    }
                }
                b'(' => {
                    i += 1;
                    self.scan_from = i;
                }
                _ => i += 1,
            }
        }
        changed
    }
}

fn parse_member_call(source: &str, mut i: usize) -> Option<(&str, usize)> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    i = skip_ws(bytes, i);
    let method = if i < len && bytes[i] == b'.' {
        i = skip_ws(bytes, i + 1);
        if i >= len || !is_ident_start(bytes[i]) {
            return None;
        }
        let start = i;
        i += 1;
        while i < len && is_ident_continue(bytes[i]) {
            i += 1;
        }
        &source[start..i]
    } else if i < len && bytes[i] == b'[' {
        i = skip_ws(bytes, i + 1);
        if i >= len || !matches!(bytes[i], b'\'' | b'"') {
            return None;
        }
        let quote = bytes[i];
        i += 1;
        let start = i;
        while i < len && bytes[i] != quote {
            if bytes[i] == b'\\' {
                return None;
            }
            i += 1;
        }
        if i >= len {
            return None;
        }
        let method = &source[start..i];
        i = skip_ws(bytes, i + 1);
        if i >= len || bytes[i] != b']' {
            return None;
        }
        i += 1;
        method
    } else {
        return None;
    };
    i = skip_ws(bytes, i);
    (i < len && bytes[i] == b'(').then_some((method, i + 1))
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ident_continue(b: u8) -> bool {
    is_ident_start(b) || b.is_ascii_digit()
}

fn code_mode_call_action(root: &str, method: &str) -> Option<&'static str> {
    let method = if root == "tools" {
        method.strip_prefix("collaboration__").unwrap_or(method)
    } else {
        method
    };
    match (root, method) {
        ("fs", "readFile") => Some("Reading files"),
        ("fs", "writeFile" | "rm" | "rename" | "copyFile" | "mkdir" | "chmod") => {
            Some("Preparing edits")
        }
        ("utils", "replaceFile" | "updateJson") => Some("Preparing edits"),
        ("ui", "help") => Some("Checking visualization capabilities"),
        ("tools", "wait_for") => Some("Preparing to wait"),
        ("tools", "exec_command") => Some("Preparing a command"),
        ("tools", "spawn_agent") => Some("Spawning an agent"),
        ("tools", "wait_agent") => Some("Waiting for agents"),
        ("tools", "send_message") => Some("Messaging an agent"),
        ("tools", "followup_task") => Some("Assigning follow-up"),
        ("tools", "interrupt_agent") => Some("Interrupting an agent"),
        ("tools", "close_agent") => Some("Closing an agent"),
        ("tools", "resume_agent") => Some("Resuming an agent"),
        ("tools", "list_agents") => Some("Listing agents"),
        ("tools", "inspect_agent") => Some("Inspecting an agent"),
        ("tools", "web__run" | "web_search") => Some("Searching the web"),
        ("tools", "view_image") => Some("Viewing an image"),
        ("tools", "image_gen__imagegen" | "imagegen") => Some("Generating an image"),
        ("tools", "request_user_input_async") => Some("Asking a question"),
        ("tools", "send_message_to_user_async") => Some("Messaging user"),
        ("tools", "new_context") => Some("Resetting context"),
        ("tools", "get_context_remaining") => Some("Checking context"),
        ("tools", name) if name.starts_with("mcp__") => Some("Calling an MCP tool"),
        _ => None,
    }
}

pub(crate) struct Action {
    label: String,
    /// The label explains the thread's state better than its latest thought.
    outranks_reasoning: bool,
}

impl Action {
    fn generic(label: &str) -> Self {
        Self {
            label: label.to_owned(),
            outranks_reasoning: false,
        }
    }
}

pub(crate) fn action(item: &ThreadItemPayload, thread: &Weak<CodexThread>) -> Option<Action> {
    use ThreadItemPayload as Item;
    Some(Action {
        label: action_label(item, thread)?,
        outranks_reasoning: matches!(
            item,
            Item::CollabAgentToolCall { .. }
                | Item::SubAgentActivity { .. }
                | Item::AgentMail { .. }
                | Item::AgentSideQuestion(_)
                | Item::ContextCompaction { .. }
                | Item::ContextResetOutcome { .. }
        ),
    })
}

// Only agent-to-agent activity takes a subject. Tool inputs and outputs and
// reply text stay in the transcript.
fn action_label(item: &ThreadItemPayload, thread: &Weak<CodexThread>) -> Option<String> {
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
        Item::TitleChange { .. } => "Changing title",
        Item::ProjectSwitch { .. } => "Switching project",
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
                Some(Some(CommandStepDetail::Reads { targets, .. }))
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

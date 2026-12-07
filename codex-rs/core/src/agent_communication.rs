//! Direct-message diagnostics and delivery ownership across queues and eviction.
//! Only history commitment consumes mail; dropping its last owner releases its attachments.

use codex_extension_api::ExtensionData;
use codex_extension_api::MessageLifecycleContributor;
use codex_extension_api::MessageLifecycleInput;
use codex_protocol::ThreadId;
use codex_protocol::protocol::AgentMailOutcome;
use codex_protocol::protocol::InterAgentCommunication;
use serde::Deserialize;
use serde::Serialize;
use std::borrow::Cow;
use std::fmt;
use std::ops::Deref;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

pub(crate) static PENDING_MAILBOX_MESSAGES: codex_diagnostics::Gauge =
    codex_diagnostics::Gauge::new("core.mailbox.pending");

const AGENT_COMMUNICATION_TARGET: &str = "codex_otel.agent_communication";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentCommunicationKind {
    Spawn,
    Message,
    Followup,
    Result,
    CompletionWatcher,
}

impl AgentCommunicationKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Spawn => "spawn",
            Self::Message => "message",
            Self::Followup => "followup",
            Self::Result | Self::CompletionWatcher => "result",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AgentCommunicationContext {
    pub(crate) kind: AgentCommunicationKind,
    pub(crate) sender_thread_id: ThreadId,
    pub(crate) final_capture: Option<Arc<FinalCaptureAttachment>>,
    pub(crate) result_operation: Option<String>,
    pub(crate) result_outcome: Option<AgentMailOutcome>,
    pub(crate) source_tool_call_id: Option<String>,
}

/// Retained selection identity follows native mail until the recipient consumes it.
/// Projection happens then, against that recipient's current context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FinalCaptureAttachment {
    pub(crate) session_id: codex_protocol::SessionId,
    pub(crate) changes: Vec<codex_protocol::agent_capture::CaptureInterval>,
}

impl AgentCommunicationContext {
    pub(crate) fn new(kind: AgentCommunicationKind, sender_thread_id: ThreadId) -> Self {
        Self {
            kind,
            sender_thread_id,
            final_capture: None,
            result_operation: None,
            result_outcome: None,
            source_tool_call_id: None,
        }
    }
}

pub(crate) fn send_log_content(
    communication: &InterAgentCommunication,
) -> Option<Cow<'static, str>> {
    tracing::enabled!(target: AGENT_COMMUNICATION_TARGET, tracing::Level::INFO).then(|| {
        match &communication.encrypted_content {
            Some(content) => Cow::Owned(content.clone()),
            None => Cow::Borrowed("[plaintext]"),
        }
    })
}

pub(crate) fn emit_agent_communication_send(
    communication_id: &str,
    context: &AgentCommunicationContext,
    log_content: Option<&str>,
    receiver_thread_id: ThreadId,
) {
    let Some(content) = log_content else {
        return;
    };
    tracing::info!(
        target: AGENT_COMMUNICATION_TARGET,
        {
            event.name = "codex.agent_communication",
            communication_id,
            kind = context.kind.as_str(),
            state = "send",
            sender_thread_id = %context.sender_thread_id,
            receiver_thread_id = %receiver_thread_id,
            content,
        },
        "agent communication"
    );
}

pub(crate) fn emit_agent_communication_receive(communication_id: &str) {
    tracing::info!(
        target: AGENT_COMMUNICATION_TARGET,
        {
            event.name = "codex.agent_communication",
            communication_id,
            state = "receive",
        },
        "agent communication"
    );
}

/// Pending mail with shared ownership of its captured publication state.
/// Serialization preserves the protocol shape; restored historical mail is not republished.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PendingAgentMessage {
    communication: InterAgentCommunication,
    #[serde(skip)]
    pub(crate) delivery: Option<MessageDelivery>,
}

impl From<InterAgentCommunication> for PendingAgentMessage {
    fn from(communication: InterAgentCommunication) -> Self {
        Self::new(communication, /*delivery*/ None)
    }
}

impl Deref for PendingAgentMessage {
    type Target = InterAgentCommunication;
    fn deref(&self) -> &Self::Target {
        &self.communication
    }
}

impl PartialEq for PendingAgentMessage {
    fn eq(&self, other: &Self) -> bool {
        self.communication == other.communication
    }
}

impl PendingAgentMessage {
    /// A terminal notification remains eligible only while native mail is unread.
    pub(crate) fn result_sender(&self) -> Option<ThreadId> {
        self.delivery
            .as_ref()
            .and_then(MessageDelivery::result_sender)
    }

    pub(crate) fn new(
        communication: InterAgentCommunication,
        delivery: Option<MessageDelivery>,
    ) -> Self {
        Self {
            communication,
            delivery,
        }
    }

    pub(crate) fn is_terminal_result(&self) -> bool {
        self.delivery
            .as_ref()
            .is_some_and(MessageDelivery::awaits_result_write)
    }

    pub(crate) fn consumed(&self, recipient: ThreadId) -> Option<ResultWrite> {
        self.delivery.as_ref()?.consumed(recipient)
    }
}

/// Only a confirmed append releases a terminal result. Dropping this receipt
/// leaves the write outstanding, so an ambiguous handoff fails.
pub(crate) struct ResultWrite(Arc<AtomicUsize>);

impl ResultWrite {
    pub(crate) fn confirm(self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// The publication state retained until this delivery is consumed or abandoned.
struct MessagePublication {
    input: MessageLifecycleInput,
    observers: Box<[Arc<dyn MessageLifecycleContributor>]>,
    result_sender: Option<ThreadId>,
    final_capture: Option<Arc<FinalCaptureAttachment>>,
    result_operation: Option<String>,
    result_outcome: Option<AgentMailOutcome>,
    result_write: Option<ResultWrite>,
}

/// Clones follow one logical delivery through queues and share its consumption state.
#[derive(Clone)]
pub(crate) struct MessageDelivery {
    pub(crate) source_tool_call_id: Option<String>,
    publication: Option<Arc<Mutex<Option<MessagePublication>>>>,
}

impl MessageDelivery {
    #[cfg(test)]
    pub(crate) fn publish(
        sender: ThreadId,
        source_tool_call_id: Option<String>,
        observers: &[Arc<dyn MessageLifecycleContributor>],
        unconfirmed_results: Option<&Arc<AtomicUsize>>,
    ) -> Option<Self> {
        Self::publish_inner(
            sender,
            source_tool_call_id,
            observers,
            unconfirmed_results,
            false,
        )
    }

    fn publish_inner(
        sender: ThreadId,
        source_tool_call_id: Option<String>,
        observers: &[Arc<dyn MessageLifecycleContributor>],
        unconfirmed_results: Option<&Arc<AtomicUsize>>,
        force: bool,
    ) -> Option<Self> {
        if observers.is_empty() && unconfirmed_results.is_none() && !force {
            return source_tool_call_id.map(|id| Self {
                source_tool_call_id: Some(id),
                publication: None,
            });
        }
        let input = MessageLifecycleInput {
            sender,
            data: ExtensionData::new(uuid::Uuid::now_v7().to_string()),
        };
        for observer in observers {
            observer.on_publish(&input);
        }
        let result_write = unconfirmed_results.map(|count| {
            count.fetch_add(1, Ordering::Relaxed);
            ResultWrite(Arc::clone(count))
        });
        let publication = MessagePublication {
            input,
            observers: observers.into(),
            result_sender: None,
            final_capture: None,
            result_operation: None,
            result_outcome: None,
            result_write,
        };
        Some(Self {
            source_tool_call_id,
            publication: Some(Arc::new(Mutex::new(Some(publication)))),
        })
    }

    #[cfg(test)]
    pub(crate) fn publish_with_context(
        context: &AgentCommunicationContext,
        observers: &[Arc<dyn MessageLifecycleContributor>],
    ) -> Self {
        Self::publish_result(context, observers, None).expect("result or observers")
    }

    pub(crate) fn publish_result(
        context: &AgentCommunicationContext,
        observers: &[Arc<dyn MessageLifecycleContributor>],
        unconfirmed_results: Option<&Arc<AtomicUsize>>,
    ) -> Option<Self> {
        let delivery = Self::publish_inner(
            context.sender_thread_id,
            context.source_tool_call_id.clone(),
            observers,
            unconfirmed_results,
            context.kind == AgentCommunicationKind::Result,
        )?;
        if context.kind == AgentCommunicationKind::Result
            && let Some(publication_lock) = delivery.publication.as_ref()
        {
            let mut publication = publication_lock
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(publication) = publication.as_mut() {
                publication.result_sender = Some(context.sender_thread_id);
                publication.result_operation = context.result_operation.clone();
                publication.result_outcome = context.result_outcome.clone();
                publication.final_capture = context.final_capture.clone();
            }
        }
        Some(delivery)
    }

    pub(crate) fn final_capture(&self) -> Option<Arc<FinalCaptureAttachment>> {
        self.publication
            .as_ref()?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|publication| publication.final_capture.clone())
    }

    pub(crate) fn result_outcome(&self) -> Option<AgentMailOutcome> {
        self.publication
            .as_ref()?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|publication| publication.result_outcome.clone())
    }

    pub(crate) fn result_operation(&self) -> Option<(ThreadId, String)> {
        let publication = self
            .publication
            .as_ref()?
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let publication = publication.as_ref()?;
        Some((
            publication.result_sender?,
            publication.result_operation.clone()?,
        ))
    }

    fn result_sender(&self) -> Option<ThreadId> {
        self.publication
            .as_ref()?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|publication| publication.result_sender)
    }

    pub(crate) fn awaits_result_write(&self) -> bool {
        self.publication.as_ref().is_some_and(|publication| {
            publication
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .is_some_and(|publication| publication.result_write.is_some())
        })
    }

    /// The first consumer owns both the publication hooks and the write receipt.
    pub(crate) fn consumed(&self, recipient: ThreadId) -> Option<ResultWrite> {
        let publication = self
            .publication
            .as_ref()?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()?;
        for observer in &publication.observers {
            observer.on_consumed(&publication.input, recipient);
        }
        publication.result_write
    }
}

impl fmt::Debug for MessageDelivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MessageDelivery").finish_non_exhaustive()
    }
}

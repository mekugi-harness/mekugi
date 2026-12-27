//! Carry admitted active-turn inputs through summary-free windows. Compact answer envelopes
//! contain IDs and choice indices, so unresolved questions follow the thread, not their turn.

use super::Session;
use super::TurnContext;
use crate::context::is_user_authorization_message;
use codex_history::ResponseItemEnvelope;
use codex_history::RolloutItem;
use codex_protocol::items::AsyncUserInputQuestion;
use codex_protocol::items::TurnItem;
use codex_protocol::models::ContentItem;
use codex_protocol::models::MessagePhase;
use codex_protocol::models::ResponseInputItem;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::EventMsg;
use codex_protocol::request_user_input::RequestUserInputAnswer;
use std::collections::BTreeMap;

pub(crate) type PendingAsyncQuestions = BTreeMap<String, (Option<u64>, AsyncUserInputQuestion)>;

impl Session {
    pub(crate) async fn has_pending_async_questions(&self) -> bool {
        !self.state.lock().await.pending_async_questions.is_empty()
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn remember_async_questions(&self, questions: &[AsyncUserInputQuestion]) {
        let mut state = self.state.lock().await;
        let window = state.auto_compact_window_number();
        state.pending_async_questions.extend(
            questions
                .iter()
                .map(|q| (q.id.clone(), (Some(window), q.clone()))),
        );
    }
}

impl crate::state::SessionState {
    pub(super) fn attach_answered_questions(
        &mut self,
        envelope: &mut ResponseItemEnvelope,
    ) -> Option<ResponseItem> {
        let answers = question_replies(&envelope.item)?;
        let window = self.auto_compact_window_number();
        let mut missing = Vec::new();
        for answer in answers {
            if let Some((asked_window, question)) =
                take_answered(&mut self.pending_async_questions, &answer)
            {
                if asked_window != Some(window) {
                    missing.push(question.clone());
                }
                envelope
                    .metadata
                    .get_or_insert_default()
                    .answered_async_questions
                    .push(question);
            }
        }
        rendered_questions(&missing)
    }
}

/// Merge by original position and preserve the complete envelope even if the ordinary
/// retained-item budget shortened it. Turn-local retention does not create a persistent pin.
pub(super) fn retain_active_turn_inputs(
    session: &Session,
    turn: &TurnContext,
    history: &[ResponseItemEnvelope],
    mut selected: BTreeMap<usize, ResponseItemEnvelope>,
) -> Vec<ResponseItemEnvelope> {
    for (index, item) in history.iter().enumerate() {
        if item.turn_id() == Some(turn.sub_id.as_str())
            && item
                .metadata
                .as_ref()
                .is_some_and(|metadata| metadata.user_input_order.is_some())
            && is_user_authorization_message(&item.item)
        {
            selected.insert(index, item.clone());
        }
    }
    selected
        .into_values()
        .flat_map(|item| {
            let questions = item
                .metadata
                .as_ref()
                .and_then(|m| rendered_questions(&m.answered_async_questions));
            questions
                .map(|mut question| {
                    if let Some(id) = item.turn_id() {
                        question.set_turn_id_if_missing(id);
                    }
                    session.assign_missing_response_item_id(&mut question);
                    ResponseItemEnvelope::new(question)
                })
                .into_iter()
                .chain(std::iter::once(item))
        })
        .collect()
}

pub(super) fn question_reply_body(item: &ResponseItem) -> Option<&str> {
    let ResponseItem::Message { role, content, .. } = item else {
        return None;
    };
    if role != "user" {
        return None;
    }
    let ContentItem::InputText { text } = content.first()? else {
        return None;
    };
    question_reply_text(text)
}

pub(crate) fn question_reply_text(text: &str) -> Option<&str> {
    let mut text = text.trim();
    if text.starts_with("# Context from my IDE setup:\n") {
        text = text
            .rsplit_once("\n## My request for Codex:\n")?
            .1
            .trim_start();
    }
    text.strip_prefix("<question_answers>")
}

fn question_replies(item: &ResponseItem) -> Option<Vec<RequestUserInputAnswer>> {
    let body = question_reply_body(item)?;
    // The user's note can contain the closing tag. Find it after decoding the JSON.
    let mut decoder =
        serde_json::Deserializer::from_str(body).into_iter::<Vec<RequestUserInputAnswer>>();
    let answers = decoder.next()?.ok()?;
    let rest = body[decoder.byte_offset()..]
        .trim_start()
        .strip_prefix("</question_answers>")?;
    if !rest.trim().is_empty() && !rest.starts_with("\n\n---\nUser selections:\n") {
        return None;
    }
    Some(answers)
}

fn rendered_questions(questions: &[AsyncUserInputQuestion]) -> Option<ResponseItem> {
    if questions.is_empty() {
        return None;
    }
    let text = match serde_json::to_string(questions) {
        Ok(text) => text,
        Err(err) => {
            tracing::warn!(%err, "failed to serialize async questions");
            return None;
        }
    };
    Some(
        ResponseInputItem::Message {
            role: "assistant".into(),
            content: vec![ContentItem::OutputText {
                text,
                annotations: None,
                logprobs: None,
            }],
            phase: Some(MessagePhase::Commentary),
        }
        .into(),
    )
}

fn take_answered(
    pending: &mut PendingAsyncQuestions,
    answer: &RequestUserInputAnswer,
) -> Option<(Option<u64>, AsyncUserInputQuestion)> {
    let (_, question) = pending.get(&answer.id)?;
    let valid = match (answer.choice, answer.other.as_deref(), answer.skipped) {
        (Some(choice), None, false) => choice
            .checked_sub(1)
            .and_then(|index| question.options.as_ref()?.get(index))
            .is_some(),
        (None, Some(other), false) => !other.trim().is_empty() && answer.note.is_none(),
        (None, None, true) => answer.note.is_none(),
        _ => false,
    };
    if !valid || answer.images.is_some() {
        return None;
    }
    pending.remove(&answer.id)
}

pub(super) fn asked_questions(event: &EventMsg) -> Option<&[AsyncUserInputQuestion]> {
    let questions = match event {
        EventMsg::AgentMessage(message) => &message.questions,
        EventMsg::ItemStarted(event) => match &event.item {
            TurnItem::AgentMessage(message) => &message.questions,
            _ => return None,
        },
        EventMsg::ItemCompleted(event) => match &event.item {
            TurnItem::AgentMessage(message) => &message.questions,
            _ => return None,
        },
        _ => return None,
    };
    questions.as_deref()
}

pub(super) fn replay_question_input(pending: &mut PendingAsyncQuestions, item: &RolloutItem) {
    match item {
        RolloutItem::EventMsg(event) => {
            if let Some(questions) = asked_questions(event) {
                pending.extend(questions.iter().map(|q| (q.id.clone(), (None, q.clone()))));
            }
        }
        RolloutItem::ResponseItem(envelope) => {
            if !pending.is_empty()
                && let Some(answers) = question_replies(&envelope.item)
            {
                for answer in answers {
                    take_answered(pending, &answer);
                }
            }
        }
        _ => {}
    }
}

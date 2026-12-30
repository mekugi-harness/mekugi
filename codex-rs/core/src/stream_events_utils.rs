use std::pin::Pin;
use std::sync::Arc;

use codex_extension_api::ExtensionData;
use codex_history::CodexHarnessMetadata;
use codex_history::ResponseItemEnvelope;
use codex_protocol::ResponseItemId;
use codex_protocol::items::TurnItem;
use codex_utils_stream_parser::strip_citations;
use tokio_util::sync::CancellationToken;

use crate::function_tool::FunctionCallError;
use crate::parse_turn_item;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::session::turn_context::TurnContext;
use crate::tools::call_trace;
use crate::tools::parallel::ToolCallRuntime;
use codex_protocol::error::CodexErr;
use codex_protocol::error::Result;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::models::FunctionCallOutputPayload;
use codex_protocol::models::McpOutputMode;
use codex_protocol::models::MessagePhase;
use codex_protocol::models::ResponseInputItem;
use codex_protocol::models::ResponseItem;
use codex_rollout::state_db;
use futures::Future;
use tracing::debug;
use tracing::instrument;
use tracing::warn;

fn strip_hidden_assistant_markup(text: &str) -> String {
    let (without_citations, _) = strip_citations(text);
    without_citations
}

fn strip_hidden_assistant_markup_and_parse_memory_citation(
    text: &str,
) -> (
    String,
    Option<codex_protocol::memory_citation::MemoryCitation>,
) {
    let (without_citations, _) = strip_citations(text);
    (without_citations, None)
}

pub(crate) fn raw_assistant_output_text_from_item(item: &ResponseItem) -> Option<String> {
    if let ResponseItem::Message { role, content, .. } = item
        && role == "assistant"
    {
        let combined = content
            .iter()
            .filter_map(|ci| match ci {
                codex_protocol::models::ContentItem::OutputText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>();
        return Some(combined);
    }
    None
}

/// Persist a completed model response item and record any cited memory usage.
pub(crate) async fn record_completed_response_item(
    sess: &Session,
    step_context: &StepContext,
    item: &ResponseItem,
) {
    record_completed_response_item_with_finalized_facts(
        sess,
        step_context,
        item,
        /*finalized_facts*/ None,
    )
    .await;
}

pub(crate) async fn record_completed_response_item_with_finalized_facts(
    sess: &Session,
    step_context: &StepContext,
    item: &ResponseItem,
    finalized_facts: Option<&FinalizedTurnItemFacts>,
) {
    let turn_context = &step_context.turn;
    sess.record_annotated_conversation_items(
        turn_context,
        &step_context.settings.model_info,
        vec![ResponseItemEnvelope {
            item: item.clone(),
            metadata: step_context
                .sampled_through_sequence
                .map(|sequence| CodexHarnessMetadata {
                    sampled_through_sequence: Some(sequence),
                    ..Default::default()
                }),
        }],
    )
    .await;
    let defers_mailbox_delivery = finalized_facts.map_or_else(
        || completed_item_defers_mailbox_delivery_to_next_turn(item),
        |facts| facts.defers_mailbox_delivery_to_next_turn,
    );
    if defers_mailbox_delivery {
        sess.input_queue
            .defer_mailbox_delivery_to_next_turn(&sess.active_turn, &turn_context.sub_id)
            .await;
    }
    let _ = finalized_facts;
    mark_thread_memory_mode_polluted_if_external_context(sess, turn_context, item).await;
}

fn response_item_may_include_external_context(item: &ResponseItem) -> bool {
    matches!(
        item,
        ResponseItem::ToolSearchCall { .. }
            | ResponseItem::ToolSearchOutput { .. }
            | ResponseItem::WebSearchCall { .. }
            | ResponseItem::FunctionCallOutput { call_id: None, .. }
    )
}

pub(crate) async fn mark_thread_memory_mode_polluted_if_external_context(
    sess: &Session,
    turn_context: &TurnContext,
    item: &ResponseItem,
) {
    if !turn_context.config.memories.disable_on_external_context
        || !response_item_may_include_external_context(item)
    {
        return;
    }
    state_db::mark_thread_memory_mode_polluted(
        sess.services.state_db.as_deref(),
        sess.thread_id,
        "record_completed_response_item",
    )
    .await;
}

pub(crate) type InFlightFuture<'f> =
    Pin<Box<dyn Future<Output = Result<ResponseItemEnvelope>> + Send + 'f>>;

/// Text the harness actually accepted, together with the phase of that message.
#[derive(Clone, Debug)]
pub(crate) struct AssistantText {
    pub(crate) text: String,
    pub(crate) is_final_answer: bool,
}

#[derive(Default)]
pub(crate) struct OutputItemResult {
    pub last_agent_message: Option<AssistantText>,
    pub needs_follow_up: bool,
    pub tool_future: Option<InFlightFuture<'static>>,
}

pub(crate) struct HandleOutputCtx {
    pub sess: Arc<Session>,
    pub step_context: Arc<StepContext>,
    pub turn_store: Arc<ExtensionData>,
    pub tool_runtime: ToolCallRuntime,
    pub cancellation_token: CancellationToken,
}

pub(crate) async fn apply_turn_item_contributors(
    sess: &Session,
    turn_store: &ExtensionData,
    item: &mut TurnItem,
) {
    let contributors = sess.services.extensions.turn_item_contributors().to_vec();
    for contributor in contributors {
        if let Err(err) = contributor
            .contribute(&sess.services.thread_extension_data, turn_store, item)
            .await
        {
            warn!("turn item contributor failed: {err}");
        }
    }
}

pub(crate) enum TurnItemContributorPolicy<'a> {
    Skip,
    Run(&'a ExtensionData),
}

pub(crate) struct FinalizedTurnItem {
    pub(crate) turn_item: TurnItem,
    pub(crate) facts: FinalizedTurnItemFacts,
    pub(crate) content_token_count: Option<u64>,
}

#[derive(Clone, Default)]
pub(crate) struct FinalizedTurnItemFacts {
    pub(crate) last_agent_message: Option<AssistantText>,
    pub(crate) defers_mailbox_delivery_to_next_turn: bool,
    pub(crate) ui_errors: Vec<String>,
}

pub(crate) async fn finalize_non_tool_response_item(
    sess: &Session,
    contributor_policy: TurnItemContributorPolicy<'_>,
    item: &ResponseItem,
) -> Option<FinalizedTurnItem> {
    let mut turn_item = handle_non_tool_response_item(sess, contributor_policy, item).await?;
    if let TurnItem::AgentMessage(message) = &mut turn_item {
        for codex_protocol::items::AgentMessageContent::Text { text } in &mut message.content {
            sess.services.code_mode_service.expand_run_links(text);
        }
    }
    let (last_agent_message, defers_mailbox_delivery_to_next_turn) = match &turn_item {
        TurnItem::AgentMessage(agent_message) => {
            let combined = agent_message
                .content
                .iter()
                .map(|entry| match entry {
                    codex_protocol::items::AgentMessageContent::Text { text } => text.as_str(),
                })
                .collect::<String>();
            let has_text = !combined.trim().is_empty();
            let is_final_answer =
                assistant_message_is_final(agent_message.phase.as_ref(), || has_text);
            (
                has_text.then_some(AssistantText {
                    text: combined,
                    is_final_answer,
                }),
                is_final_answer,
            )
        }
        _ => (None, false),
    };
    // Only the display item carries the frozen view. Keep the model's source
    // in the ResponseItem and in handoffs, not a second copy of the view.
    let mut ui_errors = Vec::new();
    if let TurnItem::AgentMessage(message) = &mut turn_item {
        let mut counts = std::collections::BTreeMap::new();
        for codex_protocol::items::AgentMessageContent::Text { text } in &mut message.content {
            let compiled = crate::answer_ui::compile_answer_with_errors(text);
            for (name, n) in compiled.invocations {
                *counts.entry(name).or_default() += n;
            }
            ui_errors.extend(compiled.errors);
        }
        sess.record_invocations("answer", &message.id, counts);
    }
    Some(FinalizedTurnItem {
        content_token_count: match item {
            ResponseItem::Message {
                role,
                internal_chat_message_metadata_passthrough,
                ..
            } if role == "assistant" => internal_chat_message_metadata_passthrough
                .as_ref()
                .and_then(|metadata| metadata.content_token_count),
            _ => None,
        },
        turn_item,
        facts: FinalizedTurnItemFacts {
            last_agent_message,
            defers_mailbox_delivery_to_next_turn,
            ui_errors,
        },
    })
}

pub(crate) fn apply_answer_moderation(
    item: &mut TurnItem,
    decision: Option<&codex_protocol::protocol::TargetedAnswerModeration>,
) {
    if let (TurnItem::AgentMessage(answer), Some(decision)) = (item, decision)
        && answer.phase == Some(codex_protocol::models::MessagePhase::FinalAnswer)
        && answer.id == decision.item_id
    {
        answer.moderation = Some(codex_protocol::items::AgentMessageModeration {
            moderated: decision.moderated,
            display: decision.display.clone(),
        });
    }
}

#[instrument(level = "trace", skip_all)]
pub(crate) async fn handle_output_item_done(
    ctx: &mut HandleOutputCtx,
    item: ResponseItem,
    previously_active_item: Option<TurnItem>,
    moderation: Option<&codex_protocol::protocol::TargetedAnswerModeration>,
) -> Result<OutputItemResult> {
    let mut output = OutputItemResult::default();

    match ctx.step_context.tool_router.build_tool_call(&item) {
        // The model emitted a tool call; log it, persist the item immediately, and queue the tool execution.
        Ok(Some(call)) => {
            call_trace::received(
                ctx.sess.thread_id,
                &call.tool_name,
                &call.call_id,
                call_trace::Receipt::ModelTurn(&ctx.step_context.turn.sub_id),
            );
            ctx.sess
                .input_queue
                .accept_mailbox_delivery_for_current_turn(
                    &ctx.sess.active_turn,
                    &ctx.step_context.turn.sub_id,
                )
                .await;

            tracing::info!(
                thread_id = %ctx.sess.thread_id,
                "ToolCall: {}",
                call.tool_name,
            );

            record_completed_response_item(ctx.sess.as_ref(), ctx.step_context.as_ref(), &item)
                .await;

            let cancellation_token = ctx.cancellation_token.child_token();
            let runtime = ctx.tool_runtime.clone();
            let dispatch = |allowed: bool| -> InFlightFuture<'static> {
                if allowed && !cancellation_token.is_cancelled() {
                    Box::pin(runtime.handle_tool_call(call, cancellation_token))
                } else {
                    let output = ToolCallRuntime::aborted_before_dispatch(&call);
                    Box::pin(std::future::ready(Ok(
                        output.into_response(/*file_backed_tool_audio*/ false)
                    )))
                }
            };
            // Steer acceptance appends input under this lock. A buffered request
            // loses admission if the user steered while its response was settling.
            output.tool_future = Some(
                if ctx.step_context.turn.config.response_process_mode
                    == codex_config::config_toml::ResponseProcessMode::AfterCompleteResponse
                    && let Some(preempt) = &ctx.step_context.preempt
                {
                    if let Some(state) = ctx
                        .sess
                        .input_queue
                        .turn_state_for_sub_id(&ctx.sess.active_turn, &ctx.step_context.turn.sub_id)
                        .await
                    {
                        let state = state.lock().await;
                        dispatch(!state.pending_input.has_user_input() && !preempt.is_cancelled())
                    } else {
                        dispatch(false)
                    }
                } else {
                    dispatch(true)
                },
            );

            output.needs_follow_up = true;
        }
        // No tool call: convert messages/reasoning into turn items and mark them as complete.
        Ok(None) => {
            ctx.sess
                .services
                .executed_tool_calls
                .observe_non_dispatched_call(&item);
            let finalized_turn_item = finalize_non_tool_response_item(
                ctx.sess.as_ref(),
                TurnItemContributorPolicy::Run(ctx.turn_store.as_ref()),
                &item,
            )
            .await;
            let finalized_facts = finalized_turn_item
                .as_ref()
                .map(|finalized| finalized.facts.clone());
            if let Some(mut finalized_turn_item) = finalized_turn_item {
                if previously_active_item.is_none() {
                    ctx.sess
                        .emit_turn_item_started(
                            &ctx.step_context.turn,
                            &finalized_turn_item.turn_item,
                        )
                        .await;
                }

                apply_answer_moderation(&mut finalized_turn_item.turn_item, moderation);
                ctx.sess
                    .emit_turn_item_completed_with_metadata(
                        &ctx.step_context.turn,
                        finalized_turn_item.turn_item,
                        finalized_turn_item.content_token_count,
                        /*user_input_extension_data*/ None,
                    )
                    .await;
            }
            record_completed_response_item_with_finalized_facts(
                ctx.sess.as_ref(),
                ctx.step_context.as_ref(),
                &item,
                finalized_facts.as_ref(),
            )
            .await;

            if let Some(facts) = finalized_facts.as_ref()
                && !facts.ui_errors.is_empty()
            {
                let feedback = format!(
                    "mekugi-ui render error in your previous message: {}. The UI showed an error card instead of rendering the block; fix the mekugi-ui syntax/schema if you resend or update it.",
                    facts.ui_errors.join("; ")
                );
                let notice = ResponseItem::Message {
                    id: None,
                    role: "developer".to_owned(),
                    content: vec![codex_protocol::models::ContentItem::InputText {
                        text: feedback,
                    }],
                    status: None,
                    encrypted_content: None,
                    phase: None,
                    internal_chat_message_metadata_passthrough: None,
                };
                ctx.sess
                    .record_conversation_items(
                        &ctx.step_context.turn,
                        &ctx.step_context.settings.model_info,
                        std::slice::from_ref(&notice),
                    )
                    .await;
            }

            output.last_agent_message = finalized_facts.and_then(|facts| facts.last_agent_message);
        }
        // The tool request should be answered directly (or was denied); push that response into the transcript.
        Err(FunctionCallError::RespondToModel(message)) => {
            ctx.sess
                .services
                .executed_tool_calls
                .observe_non_dispatched_call(&item);
            let response = ResponseInputItem::FunctionCallOutput {
                call_id: String::new(),
                output: FunctionCallOutputPayload {
                    body: FunctionCallOutputBody::Text(message),
                    ..Default::default()
                },
            };
            record_completed_response_item(ctx.sess.as_ref(), ctx.step_context.as_ref(), &item)
                .await;
            if let Some(response_item) = response_input_to_response_item(&response) {
                ctx.sess
                    .record_conversation_items(
                        &ctx.step_context.turn,
                        &ctx.step_context.settings.model_info,
                        std::slice::from_ref(&response_item),
                    )
                    .await;
            }

            output.needs_follow_up = true;
        }
        // A fatal error occurred; surface it back into history.
        Err(FunctionCallError::Fatal(message)) => {
            return Err(CodexErr::Fatal(message));
        }
    }

    Ok(output)
}

pub(crate) async fn handle_non_tool_response_item(
    sess: &Session,
    contributor_policy: TurnItemContributorPolicy<'_>,
    item: &ResponseItem,
) -> Option<TurnItem> {
    debug!(
        item_type = item.item_type(),
        item_id = item.id().map(ResponseItemId::as_str),
        "Output item"
    );

    match item {
        ResponseItem::Message { .. }
        | ResponseItem::Reasoning { .. }
        | ResponseItem::WebSearchCall { .. } => {
            let mut turn_item = parse_turn_item(item)?;
            finalize_turn_item(sess, contributor_policy, &mut turn_item).await;
            Some(turn_item)
        }
        ResponseItem::FunctionCallOutput { .. }
        | ResponseItem::CustomToolCallOutput { .. }
        | ResponseItem::ToolSearchOutput { .. } => {
            debug!("unexpected tool output from stream");
            None
        }
        _ => None,
    }
}

pub(crate) async fn finalize_turn_item(
    sess: &Session,
    contributor_policy: TurnItemContributorPolicy<'_>,
    turn_item: &mut TurnItem,
) {
    if let TurnItemContributorPolicy::Run(turn_store) = contributor_policy {
        apply_turn_item_contributors(sess, turn_store, turn_item).await;
    }
    if let TurnItem::AgentMessage(agent_message) = &mut *turn_item {
        let combined = agent_message
            .content
            .iter()
            .map(|entry| match entry {
                codex_protocol::items::AgentMessageContent::Text { text } => text.as_str(),
            })
            .collect::<String>();
        let (stripped, memory_citation) =
            strip_hidden_assistant_markup_and_parse_memory_citation(&combined);
        agent_message.content =
            vec![codex_protocol::items::AgentMessageContent::Text { text: stripped }];
        if agent_message.memory_citation.is_none() {
            agent_message.memory_citation = memory_citation;
        }
    }
}

pub(crate) fn last_assistant_message_from_item(item: &ResponseItem) -> Option<String> {
    if let Some(combined) = raw_assistant_output_text_from_item(item) {
        if combined.is_empty() {
            return None;
        }
        let stripped = strip_hidden_assistant_markup(&combined);
        if stripped.trim().is_empty() {
            return None;
        }
        return Some(stripped);
    }
    None
}

fn completed_item_defers_mailbox_delivery_to_next_turn(item: &ResponseItem) -> bool {
    match item {
        ResponseItem::Message { role, phase, .. } if role == "assistant" => {
            assistant_message_is_final(phase.as_ref(), || {
                last_assistant_message_from_item(item).is_some()
            })
        }
        _ => false,
    }
}

fn assistant_message_is_final(
    phase: Option<&MessagePhase>,
    has_visible_text: impl FnOnce() -> bool,
) -> bool {
    match phase {
        Some(MessagePhase::FinalAnswer) => true,
        Some(MessagePhase::Commentary | MessagePhase::PartialAnswer) => false,
        // Without an explicit phase, keep treating visible assistant text as a final answer.
        None => has_visible_text(),
    }
}

pub(crate) fn response_input_to_response_item(input: &ResponseInputItem) -> Option<ResponseItem> {
    match input {
        ResponseInputItem::FunctionCallOutput { call_id, output } => {
            Some(ResponseItem::FunctionCallOutput {
                id: None,
                call_id: Some(call_id.clone()),
                name: None,
                namespace: None,
                output: output.clone(),
                internal_chat_message_metadata_passthrough: None,
            })
        }
        ResponseInputItem::CustomToolCallOutput {
            call_id,
            name,
            output,
        } => Some(ResponseItem::CustomToolCallOutput {
            id: None,
            call_id: call_id.clone(),
            name: name.clone(),
            output: output.clone(),
            internal_chat_message_metadata_passthrough: None,
        }),
        ResponseInputItem::McpToolCallOutput { call_id, output } => {
            let output = output.as_function_call_output_payload(McpOutputMode::PreferStructured);
            Some(ResponseItem::FunctionCallOutput {
                id: None,
                call_id: Some(call_id.clone()),
                name: None,
                namespace: None,
                output,
                internal_chat_message_metadata_passthrough: None,
            })
        }
        ResponseInputItem::ToolSearchOutput {
            call_id,
            status,
            execution,
            tools,
        } => Some(ResponseItem::ToolSearchOutput {
            id: None,
            call_id: Some(call_id.clone()),
            status: status.clone(),
            execution: execution.clone(),
            tools: tools.clone(),
            internal_chat_message_metadata_passthrough: None,
        }),
        _ => None,
    }
}

#[cfg(test)]
#[path = "stream_events_utils_tests.rs"]
mod tests;

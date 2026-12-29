use std::collections::BTreeMap;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::context::ContextualUserFragment;
use crate::context::ImageResizeNotice;
use crate::context::world_state::WorldState;
use crate::context_manager::estimate_item_token_count_with_audio;
use crate::hook_runtime::PostCompactHookOutcome;
use crate::hook_runtime::PreCompactHookOutcome;
use crate::hook_runtime::run_post_compact_hooks;
use crate::hook_runtime::run_pre_compact_hooks;
use crate::responses_metadata::CompactionTrigger;
use crate::session::FileAudioDurations;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::tools::is_matching_tool_output;
use codex_context_fragments::AnnotatedContent;
use codex_context_fragments::set_annotated_content;
use codex_context_fragments::to_annotated_content;
use codex_features::Feature;
use codex_features::Features;
use codex_history::ResponseItemEnvelope;
use codex_protocol::error::CodexErr;
use codex_protocol::error::Result as CodexResult;
use codex_protocol::items::ContextCompactionItem;
use codex_protocol::items::TurnItem;
use codex_protocol::models::AgentMessageInputContent;
use codex_protocol::models::AudioReference;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ResponseItem;
use codex_protocol::models::is_closing_media_label;
use codex_protocol::models::is_opening_media_label;
use codex_protocol::protocol::TruncationPolicy;
use codex_utils_output_truncation::approx_token_count;
use codex_utils_output_truncation::truncate_text;

/// Thread extension marker disabling automatic context resets and `new_context`.
#[derive(Debug, Default, Clone, Copy)]
pub struct AutoCompactionDisabled;

pub(crate) const RETAINED_MESSAGE_TOKEN_BUDGET: usize = 64_000;

pub fn content_items_to_text(content: &[ContentItem]) -> Option<String> {
    let mut pieces = Vec::new();
    for item in content {
        match item {
            ContentItem::InputText { text } | ContentItem::OutputText { text, .. } => {
                if !text.is_empty() {
                    pieces.push(text.as_str());
                }
            }
            ContentItem::InputImage { .. }
            | ContentItem::InputAudio { .. }
            | ContentItem::InputVideoReference { .. } => {}
        }
    }
    if pieces.is_empty() {
        None
    } else {
        Some(pieces.join("\n"))
    }
}

pub(crate) fn is_summary_message(message: &str) -> bool {
    message
        .strip_prefix(codex_prompts::SUMMARY_PREFIX)
        .is_some_and(|rest| rest.starts_with('\n'))
}

pub(crate) fn is_real_user_or_agent_message(item: &ResponseItem) -> bool {
    if let ResponseItem::AgentMessage { content, .. } = item {
        return !matches!(
            content.first(),
            Some(AgentMessageInputContent::InputText { text })
                if text.starts_with("Message Type: FINAL_ANSWER\n")
        );
    }
    matches!(item, ResponseItem::Message { role, .. } if role == "user")
        && matches!(
            crate::event_mapping::parse_turn_item(item),
            Some(TurnItem::UserMessage(user)) if !is_summary_message(&user.message())
        )
}

pub(crate) fn is_retained_tool_output(envelope: &ResponseItemEnvelope) -> bool {
    envelope
        .metadata
        .as_ref()
        .is_some_and(|m| m.retain_across_windows.unwrap_or(m.client_authored))
        && matches!(
            envelope.item,
            ResponseItem::FunctionCallOutput {
                call_id: None,
                name: Some(_),
                ..
            }
        )
}

pub(crate) fn is_client_authored_developer_message(item: &ResponseItemEnvelope) -> bool {
    item.metadata
        .as_ref()
        .is_some_and(|metadata| metadata.client_authored)
        && matches!(&item.item, ResponseItem::Message { role, .. } if role == "developer")
}

pub(crate) fn should_retain_client_item(item: &ResponseItemEnvelope, features: &Features) -> bool {
    if let Some(retain) = item.metadata.as_ref().and_then(|m| m.retain_across_windows) {
        return retain;
    }
    (features.enabled(Feature::RetainClientDeveloperMessages)
        && is_client_authored_developer_message(item))
        || (features.enabled(Feature::RetainClientToolOutputs) && is_retained_tool_output(item))
}

/// Inserts canonical initial context into replacement history at the
/// model-expected boundary.
pub(crate) fn insert_initial_context_before_last_real_user_or_summary(
    mut compacted_history: Vec<ResponseItemEnvelope>,
    initial_context: Vec<ResponseItemEnvelope>,
) -> Vec<ResponseItemEnvelope> {
    let mut last_user_or_summary_index = None;
    let mut last_real_user_index = None;
    for (i, item) in compacted_history.iter().enumerate().rev() {
        if is_retained_tool_output(item) || is_real_user_or_agent_message(&item.item) {
            last_real_user_index = Some(i);
            break;
        }
        if matches!(
            crate::event_mapping::parse_turn_item(&item.item),
            Some(TurnItem::UserMessage(_))
        ) {
            last_user_or_summary_index.get_or_insert(i);
        }
    }
    let last_compaction_index = compacted_history
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, item)| {
            matches!(
                &item.item,
                ResponseItem::Compaction { .. } | ResponseItem::ContextCompaction { .. }
            )
            .then_some(i)
        });
    let insertion_index = last_real_user_index
        .or(last_user_or_summary_index)
        .or(last_compaction_index);

    if let Some(insertion_index) = insertion_index {
        compacted_history.splice(insertion_index..insertion_index, initial_context);
    } else {
        compacted_history.extend(initial_context);
    }

    compacted_history
}

/// Select pins for the destination, plus configured client items on a window reset.
pub(crate) fn retained_client_items(
    items: &[ResponseItemEnvelope],
    audio_durations: &FileAudioDurations,
    is_pinned: fn(&ResponseItemEnvelope) -> bool,
    window_features: Option<&Features>,
) -> BTreeMap<usize, ResponseItemEnvelope> {
    select_retained_items(
        items,
        |item| {
            is_pinned(item)
                || window_features.is_some_and(|features| should_retain_client_item(item, features))
        },
        is_pinned,
        RETAINED_MESSAGE_TOKEN_BUDGET,
        audio_durations,
    )
}

struct HistoryItemGroup<'a> {
    source_position: usize,
    source: &'a ResponseItemEnvelope,
    attached_notice: Option<&'a ResponseItemEnvelope>,
    tool_call: Option<&'a ResponseItemEnvelope>,
}

impl HistoryItemGroup<'_> {
    fn keep(
        &self,
        selected: &mut BTreeMap<usize, ResponseItemEnvelope>,
        source: ResponseItemEnvelope,
    ) {
        if let Some(call) = self.tool_call {
            selected.insert(self.source_position - 1, call.clone());
        }
        selected.insert(self.source_position, source);
        if let Some(notice) = self.attached_notice {
            selected.insert(self.source_position + 1, notice.clone());
        }
    }

    fn estimated_token_count(&self, audio_durations: &FileAudioDurations) -> i128 {
        self.tool_call
            .into_iter()
            .chain(std::iter::once(self.source))
            .chain(self.attached_notice)
            .map(|item| i128::from(estimate_item_token_count_with_audio(item, audio_durations)))
            .fold(0, i128::saturating_add)
    }
}

fn newest_history_item_groups(
    mut items: &[ResponseItemEnvelope],
    is_pinned: fn(&ResponseItemEnvelope) -> bool,
) -> impl Iterator<Item = HistoryItemGroup<'_>> {
    std::iter::from_fn(move || {
        let (last, preceding) = items.split_last()?;
        let (source, attached_notice, rest) = match preceding.split_last() {
            Some((source, rest)) if is_attached_notice(source, last) => (source, Some(last), rest),
            _ => (last, None, preceding),
        };
        let source_position = rest.len();
        let (tool_call, rest) = match rest.split_last() {
            Some((call, rest))
                if is_pinned(source)
                    && is_pinned(call)
                    && is_matching_tool_output(&call.item, &source.item) =>
            {
                (Some(call), rest)
            }
            _ => (None, rest),
        };
        items = rest;
        Some(HistoryItemGroup {
            source_position,
            source,
            attached_notice,
            tool_call,
        })
    })
}

fn is_attached_notice(source: &ResponseItemEnvelope, notice: &ResponseItemEnvelope) -> bool {
    let can_have_resize_notice = match &source.item {
        ResponseItem::Message { role, .. } => role == "user",
        ResponseItem::FunctionCallOutput { .. } | ResponseItem::CustomToolCallOutput { .. } => true,
        _ => false,
    };
    if !can_have_resize_notice
        || notice.metadata.as_ref().is_some_and(|metadata| {
            metadata.client_authored || metadata.retain_across_windows.is_some()
        })
    {
        return false;
    }
    matches!(
        &notice.item,
        ResponseItem::Message { role, content, .. }
            if role == "developer"
                && matches!(
                    content.as_slice(),
                    [ContentItem::InputText { text }]
                        if ImageResizeNotice::matches_text(text)
                )
    )
}

fn select_retained_items(
    items: &[ResponseItemEnvelope],
    should_retain: impl Fn(&ResponseItemEnvelope) -> bool,
    is_pinned: fn(&ResponseItemEnvelope) -> bool,
    max_tokens: usize,
    audio_durations: &FileAudioDurations,
) -> BTreeMap<usize, ResponseItemEnvelope> {
    let mut remaining = max_tokens;
    let mut selected = BTreeMap::new();
    for group in newest_history_item_groups(items, is_pinned) {
        if is_pinned(group.source)
            && group.source.has_explicit_retention_pin()
            && should_retain(group.source)
        {
            group.keep(&mut selected, group.source.clone());
        }
    }
    for group in newest_history_item_groups(items, is_pinned) {
        if remaining == 0 {
            break;
        }
        if selected.contains_key(&group.source_position) || !should_retain(group.source) {
            continue;
        }

        let charge_full_item =
            is_pinned(group.source) || is_client_authored_developer_message(group.source);
        let has_file_audio = matches!(&group.source.item, ResponseItem::Message { content, .. }
        if content.iter().any(|part| matches!(part, ContentItem::InputAudio {
            audio: AudioReference::File { .. }
        })));
        let notice_tokens = group.attached_notice.map_or(0, |notice| {
            retained_message_token_count(&notice.item, audio_durations).max(1)
        });
        let content_tokens = retained_message_token_count(&group.source.item, audio_durations);
        let source_tokens = if charge_full_item {
            usize::try_from(estimate_item_token_count_with_audio(
                &group.source.item,
                audio_durations,
            ))
            .unwrap_or(usize::MAX)
        } else {
            content_tokens.max(1)
        };
        let token_count = if group.tool_call.is_some() {
            usize::try_from(group.estimated_token_count(audio_durations)).unwrap_or(usize::MAX)
        } else {
            source_tokens.saturating_add(notice_tokens)
        };
        let source = if token_count <= remaining {
            remaining = remaining.saturating_sub(token_count);
            group.source.clone()
        } else if is_retained_tool_output(group.source)
            || (is_pinned(group.source)
                && !matches!(group.source.item, ResponseItem::Message { .. }))
        {
            break;
        } else if remaining > notice_tokens {
            let available_tokens = remaining - notice_tokens;
            let content_budget = if charge_full_item {
                available_tokens.saturating_sub(source_tokens.saturating_sub(content_tokens))
            } else {
                available_tokens
            };
            if has_file_audio {
                remaining = 0;
            }
            let truncated_item = if has_file_audio {
                truncate_message_to_token_budget(
                    group.source.clone(),
                    content_budget,
                    audio_durations,
                )
            } else {
                truncate_message_text_to_token_budget(group.source.clone(), content_budget)
            };
            let Some(mut truncated_item) = truncated_item else {
                continue;
            };
            if charge_full_item {
                let item_tokens = usize::try_from(estimate_item_token_count_with_audio(
                    &truncated_item.item,
                    audio_durations,
                ))
                .unwrap_or(usize::MAX);
                if item_tokens > available_tokens {
                    let adjusted_budget = content_budget
                        .saturating_sub(item_tokens - available_tokens)
                        .saturating_sub(1);
                    let adjusted = if has_file_audio {
                        truncate_message_to_token_budget(
                            truncated_item,
                            adjusted_budget,
                            audio_durations,
                        )
                    } else {
                        truncate_message_text_to_token_budget(truncated_item, adjusted_budget)
                    };
                    let Some(adjusted) = adjusted else {
                        continue;
                    };
                    if usize::try_from(estimate_item_token_count_with_audio(
                        &adjusted.item,
                        audio_durations,
                    ))
                    .unwrap_or(usize::MAX)
                        > available_tokens
                    {
                        continue;
                    }
                    truncated_item = adjusted;
                }
            }
            remaining = 0;
            truncated_item
        } else if has_file_audio {
            break;
        } else {
            continue;
        };
        group.keep(&mut selected, source);
    }
    selected
}

fn content_item_token_count(item: &ContentItem, audio_durations: &FileAudioDurations) -> usize {
    match item {
        ContentItem::InputText { text } | ContentItem::OutputText { text, .. } => {
            approx_token_count(text)
        }
        ContentItem::InputVideoReference { file_id, .. } => approx_token_count(file_id),
        ContentItem::InputImage { .. } => 0,
        ContentItem::InputAudio {
            audio: AudioReference::File { file_id },
        } => audio_durations.tokens(file_id),
        ContentItem::InputAudio {
            audio: AudioReference::Inline { .. },
        } => 0,
    }
}

fn retained_message_token_count(
    item: &ResponseItem,
    audio_durations: &FileAudioDurations,
) -> usize {
    let ResponseItem::Message { content, .. } = item else {
        return usize::try_from(estimate_item_token_count_with_audio(item, audio_durations))
            .unwrap_or(usize::MAX);
    };

    content
        .iter()
        .map(|part| content_item_token_count(part, audio_durations))
        .fold(0, usize::saturating_add)
}

fn trailing_media_start(content: &[AnnotatedContent]) -> Option<usize> {
    let last = content.len().checked_sub(1)?;
    let media = match content[last].content() {
        ContentItem::InputImage { .. }
        | ContentItem::InputAudio { .. }
        | ContentItem::InputVideoReference { .. } => last,
        ContentItem::InputText { text }
            if last > 0 && is_closing_media_label(text, content[last - 1].content()) =>
        {
            last - 1
        }
        _ => return None,
    };
    let has_open_tag = media > 0
        && matches!(
            content[media - 1].content(),
            ContentItem::InputText { text } if is_opening_media_label(text, content[media].content())
        );
    Some(media - usize::from(has_open_tag))
}

fn truncate_message_to_token_budget(
    mut envelope: ResponseItemEnvelope,
    max_tokens: usize,
    audio_durations: &FileAudioDurations,
) -> Option<ResponseItemEnvelope> {
    let mut content = to_annotated_content(&mut envelope.item)?;
    let mut remaining = max_tokens;
    let mut retained = Vec::with_capacity(content.len());
    while remaining > 0 && !content.is_empty() {
        if let Some(start) = trailing_media_start(&content) {
            let tokens = content[start..]
                .iter()
                .map(|part| content_item_token_count(part.content(), audio_durations))
                .fold(0, usize::saturating_add);
            if tokens > remaining {
                break;
            }
            remaining -= tokens;
            retained.extend(content.drain(start..).rev());
            continue;
        }
        let mut item = content.pop()?;
        let (ContentItem::InputText { text } | ContentItem::OutputText { text, .. }) =
            item.content_mut()
        else {
            unreachable!("media parts are handled above");
        };
        let tokens = approx_token_count(text);
        if tokens > remaining {
            *text = truncate_text(text, TruncationPolicy::Tokens(remaining));
        }
        remaining = remaining.saturating_sub(tokens);
        if !text.is_empty() {
            retained.push(item);
        }
    }
    if retained.is_empty() {
        return None;
    }
    retained.reverse();
    set_annotated_content(&mut envelope.item, retained)?;
    if let Some(metadata) = &mut envelope.metadata {
        metadata.mark_retained_sources_incomplete();
    }
    Some(envelope)
}

fn truncate_message_text_to_token_budget(
    mut envelope: ResponseItemEnvelope,
    max_tokens: usize,
) -> Option<ResponseItemEnvelope> {
    let content = to_annotated_content(&mut envelope.item)?;

    let mut remaining = max_tokens;
    let mut truncated_content = Vec::with_capacity(content.len());
    for mut content_item in content {
        match content_item.content_mut() {
            ContentItem::InputText { text } | ContentItem::OutputText { text, .. } => {
                if remaining == 0 {
                    continue;
                }

                let token_count = approx_token_count(text);
                if token_count <= remaining {
                    remaining = remaining.saturating_sub(token_count);
                } else {
                    *text = truncate_text(text, TruncationPolicy::Tokens(remaining));
                    remaining = 0;
                }
                if !text.is_empty() {
                    truncated_content.push(content_item);
                }
            }
            ContentItem::InputImage { .. }
            | ContentItem::InputAudio { .. }
            | ContentItem::InputVideoReference { .. } => {
                truncated_content.push(content_item);
            }
        }
    }

    if truncated_content.is_empty() {
        return None;
    }

    set_annotated_content(&mut envelope.item, truncated_content)?;
    if let Some(metadata) = &mut envelope.metadata {
        metadata.mark_retained_sources_incomplete();
    }
    Some(envelope)
}

/// Runs token-budget manual compaction as a normal compaction lifecycle.
///
/// Token-budget compaction skips model/server summarization and installs a fresh context window
/// instead. It is still modeled as compaction so compact hooks and `ContextCompaction` turn items
/// observe the same lifecycle as local or remote compaction.
pub(crate) async fn run_manual_compact_task(
    sess: Arc<Session>,
    step_context: Arc<StepContext>,
    world_state: Arc<WorldState>,
    cancellation_token: &CancellationToken,
) -> CodexResult<()> {
    run_compact_task_inner(
        &sess,
        &step_context,
        world_state,
        CompactionTrigger::Manual,
        cancellation_token,
    )
    .await
}

/// Runs token-budget inline auto-compaction as a normal compaction lifecycle.
///
/// Token-budget compaction skips model/server summarization and installs a fresh context window
/// instead. It is still modeled as compaction so compact hooks and `ContextCompaction` turn items
/// observe the same lifecycle as local or remote compaction.
pub(crate) async fn run_inline_auto_compact_task(
    sess: Arc<Session>,
    step_context: Arc<StepContext>,
    world_state: Arc<WorldState>,
    cancellation_token: &CancellationToken,
) -> CodexResult<()> {
    run_compact_task_inner(
        &sess,
        &step_context,
        world_state,
        CompactionTrigger::Auto,
        cancellation_token,
    )
    .await
}

async fn run_compact_task_inner(
    sess: &Arc<Session>,
    step_context: &Arc<StepContext>,
    world_state: Arc<WorldState>,
    trigger: CompactionTrigger,
    cancellation_token: &CancellationToken,
) -> CodexResult<()> {
    let turn_context = &step_context.turn;
    let pre_compact_outcome = run_pre_compact_hooks(sess, turn_context, trigger).await;
    match pre_compact_outcome {
        PreCompactHookOutcome::Continue => {}
        PreCompactHookOutcome::Stopped => return Err(CodexErr::TurnAborted),
    }

    let mut compaction = ContextCompactionItem::new();
    compaction.summary_free = true;
    sess.emit_turn_item_started(
        turn_context,
        &TurnItem::ContextCompaction(compaction.clone()),
    )
    .await;
    let selection = sess.reload_selection().await;
    let reload = match &selection {
        Some(selection) => {
            let mut sources = Vec::new();
            crate::context_sources::acquire_selection(
                sess,
                step_context,
                selection,
                cancellation_token,
                Some(&mut sources),
            )
            .await?
            .map(|text| {
                (
                    text,
                    codex_protocol::protocol::SourceAcquisition {
                        id: compaction.id.clone(),
                        purpose: "reload".to_string(),
                        sources,
                    },
                )
            })
        }
        None => None,
    };
    if cancellation_token.is_cancelled() {
        return Err(CodexErr::TurnAborted);
    }
    compaction.source_acquisition = reload.as_ref().map(|(_, receipt)| receipt.clone());
    if let Some(receipt) = &compaction.source_acquisition {
        let failed = receipt
            .sources
            .iter()
            .filter(|source| !source.success)
            .count() as u64;
        if failed > 0 {
            if let Some(selection) = &selection {
                let selected: std::collections::HashSet<_> = selection.sources.iter().collect();
                let nested = receipt
                    .sources
                    .iter()
                    .filter(|source| !source.success && !selected.contains(&source.reference))
                    .count();
                sess.feature_history.count(
                    &turn_context.sub_id,
                    "nestedReloadFailures",
                    nested as u64,
                );
            }
            sess.services.local_agent_runtime.record_feature_use(
                sess.thread_id,
                compaction.id.clone(),
                codex_protocol::feature_use::FeatureUseEvent::ReloadSourcesFailed { count: failed },
            );
        }
    }
    // This reset installs history without making a remote compaction request.
    let trace = sess.services.rollout_thread_trace.compaction_trace_context(
        &turn_context.sub_id,
        &compaction.id,
        &turn_context.model_info().slug,
        &turn_context.provider.info().name,
    );
    // The reset recomputes usage for the replacement, possibly on a different model.
    if let Some(usage) = sess.token_usage_info().await {
        compaction.context_tokens = usage.last_token_usage.total_tokens.try_into().ok();
        compaction.context_window = usage.model_context_window.and_then(|n| n.try_into().ok());
    }
    if turn_context.config.model_provider_id == codex_model_provider_info::GEMINI_WEB_PROVIDER_ID {
        crate::gemini::rollover(sess).await?;
    }
    sess.start_new_context_window(step_context, world_state, reload, &trace)
        .await;
    sess.emit_turn_item_completed(turn_context, TurnItem::ContextCompaction(compaction))
        .await;

    let post_compact_outcome = run_post_compact_hooks(sess, turn_context, trigger).await;
    if let PostCompactHookOutcome::Stopped = post_compact_outcome {
        return Err(CodexErr::TurnAborted);
    }

    Ok(())
}

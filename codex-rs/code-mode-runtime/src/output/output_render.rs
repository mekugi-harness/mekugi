//! Applies the outer Code Mode response budget at an observation boundary.

use std::path::Path;

use codex_code_mode_protocol::DEFAULT_MAX_OUTPUT_TOKENS_PER_EXEC_CALL;
use codex_code_mode_protocol::FunctionCallOutputContentItem as OutputItem;
use codex_protocol::models::AudioReference;
use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::ImageReference;
use codex_utils_audio::estimate_tool_audio_tokens_without_cache;
use codex_utils_output_truncation::FigureReceiptStats;
use codex_utils_output_truncation::OutputBoundary;
use codex_utils_output_truncation::formatted_output_at_token_boundaries_with_spill;
use codex_utils_output_truncation::mixed_output_at_token_boundaries_with_spill;
use std::sync::Arc;

use crate::output::CollectedOutput;
use crate::output::OutputGap;
use crate::output::OutputOmission;

// Even with four full-width u64 counts per notice, this adds less than 1 KiB.
const MAX_POSITIONED_NOTICES: usize = 4;

/// Renders the output since the preceding observation, using that request's
/// own budget. The terminal error participates in the same budget as text
/// emitted by the script; the response still carries its error status separately.
///
/// Image fidelity is preserved here. Model-specific image detail selection
/// still belongs to the caller and does not affect the truncation budget.
///
/// This is the same output Core would render as long as the session collector
/// has retained the whole observation. Collector omissions stay outside this
/// budget: Core's warning describes the retained text alone. The shared
/// formatter moves collector boundaries along with their source content.
/// If losses are too scattered for individual notices, report their totals once.
#[cfg(test)]
pub(crate) fn render_output(
    output: CollectedOutput,
    max_output_tokens: Option<usize>,
) -> Vec<OutputItem> {
    render_output_with_spill(output, max_output_tokens, /*spill_dir*/ None)
}

#[cfg(test)]
pub(crate) fn render_output_with_spill(
    output: CollectedOutput,
    max_output_tokens: Option<usize>,
    spill_dir: Option<&Path>,
) -> Vec<OutputItem> {
    render_output_with_spill_and_stats(output, max_output_tokens, spill_dir).0
}

pub(crate) fn render_output_with_spill_and_stats(
    output: CollectedOutput,
    max_output_tokens: Option<usize>,
    spill_dir: Option<&Path>,
) -> (Vec<OutputItem>, FigureReceiptStats) {
    let CollectedOutput { items, mut gaps } = output;
    let mut receipts = codex_utils_output_truncation::FigureReceipts::default();
    gaps.retain_mut(|gap| {
        receipts.discard(std::mem::take(&mut gap.omitted.figure_items));
        gap.omitted != OutputOmission::default()
    });
    let mut boundaries: Vec<_> = gaps.iter().map(|gap| gap.boundary).collect();
    let mut labels = codex_utils_output_truncation::TextLabels::default();
    let mut content = Vec::with_capacity(items.len());
    // The formatter preserves every image in order without inspecting its URL or
    // detail. Pass markers so the transport strings never need to be copied into
    // shared model-history strings and back.
    let mut images = Vec::new();
    let mut figures = Vec::new();
    for item in items {
        match item {
            OutputItem::InputText { text } => {
                content.push(FunctionCallOutputContentItem::InputText { text });
            }
            OutputItem::InputCommand { header, text } => {
                labels.record(content.len(), text.len(), header);
                content.push(FunctionCallOutputContentItem::InputText { text });
            }
            OutputItem::InputImage { .. } => {
                images.push(item);
                content.push(FunctionCallOutputContentItem::InputImage {
                    image: ImageReference::Inline {
                        image_url: Arc::default(),
                    },
                    detail: None,
                });
            }
            OutputItem::InputAudio { audio_url } => {
                content.push(FunctionCallOutputContentItem::inline_audio(audio_url));
            }
            OutputItem::InputFigure { json } => {
                receipts.record(content.len());
                content.push(FunctionCallOutputContentItem::InputText {
                    text: codex_code_mode_protocol::format_figure_receipt(&json),
                });
                figures.push(OutputItem::InputFigure { json });
            }
        }
    }
    let max_tokens = max_output_tokens.unwrap_or(DEFAULT_MAX_OUTPUT_TOKENS_PER_EXEC_CALL);
    // Core budgets mixed output in order. Keep that policy even if the
    // collector removed every image or audio item in the observation.
    let (formatted, figure_stats) = labels.truncate(max_tokens, &mut boundaries, |boundaries| {
        if !receipts.is_empty() {
            receipts.render_with_stats(
                content,
                max_tokens,
                estimate_tool_audio_tokens_without_cache,
                boundaries,
                spill_dir,
            )
        } else if gaps
            .iter()
            .any(|gap| gap.omitted.image_items > 0 || gap.omitted.audio_items > 0)
        {
            (
                mixed_output_at_token_boundaries_with_spill(
                    content,
                    max_tokens,
                    estimate_tool_audio_tokens_without_cache,
                    boundaries,
                    spill_dir,
                ),
                FigureReceiptStats::default(),
            )
        } else {
            (
                formatted_output_at_token_boundaries_with_spill(
                    content,
                    max_tokens,
                    estimate_tool_audio_tokens_without_cache,
                    boundaries,
                    spill_dir,
                ),
                FigureReceiptStats::default(),
            )
        }
    });
    let mut labels = labels.into_labels().peekable();
    let mut images = images.into_iter();
    let formatted = formatted
        .into_iter()
        .enumerate()
        .map(|(index, item)| match item {
            FunctionCallOutputContentItem::InputText { text } => {
                match labels.next_if(|(i, _)| *i == index) {
                    Some((_, header)) => OutputItem::InputCommand { text, header },
                    None => OutputItem::InputText { text },
                }
            }
            FunctionCallOutputContentItem::InputImage { .. } => images
                .next()
                .unwrap_or_else(|| unreachable!("output truncation never adds images")),
            FunctionCallOutputContentItem::InputAudio {
                audio: AudioReference::Inline { audio_url },
            } => OutputItem::InputAudio { audio_url },
            FunctionCallOutputContentItem::EncryptedContent { .. }
            | FunctionCallOutputContentItem::InputAudio {
                audio: AudioReference::File { .. },
            } => unreachable!("output truncation must not introduce new content types"),
        })
        .collect();
    debug_assert_eq!(images.len(), 0);
    let mut rendered = insert_loss_notices(formatted, boundaries, gaps);
    rendered.extend(figures);
    (rendered, figure_stats)
}

fn insert_loss_notices(
    mut formatted: Vec<OutputItem>,
    boundaries: Vec<OutputBoundary>,
    gaps: Vec<OutputGap>,
) -> Vec<OutputItem> {
    if gaps.is_empty() {
        return formatted;
    }
    // One extra slot detects when an observation-wide summary is needed.
    let mut notices = [((0, 0), OutputOmission::default()); MAX_POSITIONED_NOTICES + 1];
    let mut notice_count = 0;
    let mut total = OutputOmission::default();
    let mut summary_position = (formatted.len(), 0);
    for (gap, boundary) in gaps.into_iter().zip(boundaries) {
        total.combine(gap.omitted);
        let OutputBoundary {
            item_index,
            text_offset,
        } = boundary;
        // The end of a text item and the start of its successor are one position.
        let position = if text_offset != 0
            && let Some(OutputItem::InputText { text } | OutputItem::InputCommand { text, .. }) =
                formatted.get(item_index)
            && text_offset == text.len()
        {
            (item_index + 1, 0)
        } else {
            (item_index, text_offset)
        };
        // The collector can split one original text item. Even an observation-wide
        // summary must keep its two fragments from reading as contiguous text.
        if gap.boundary.text_offset != 0 {
            summary_position = position;
        }
        if notice_count == notices.len() {
            continue;
        }
        if let Some((last, omitted)) = notices[..notice_count].last_mut()
            && *last == position
        {
            omitted.combine(gap.omitted);
        } else {
            notices[notice_count] = (position, gap.omitted);
            notice_count += 1;
        }
    }
    let scope = if notice_count == notices.len() {
        notices[0] = (summary_position, total);
        notice_count = 1;
        "across this observation, "
    } else {
        ""
    };
    // Drain from the end so earlier positions stay valid as text is split.
    let mut reversed = Vec::with_capacity(formatted.len() + 2 * notice_count);
    for &((index, offset), omission) in notices[..notice_count].iter().rev() {
        let after = index + usize::from(offset != 0);
        reversed.extend(formatted.drain(after..).rev());
        if offset != 0 {
            let suffix = match &mut formatted[index] {
                OutputItem::InputText { text } => OutputItem::InputText {
                    text: text.split_off(offset),
                },
                OutputItem::InputCommand { text, header } => OutputItem::InputCommand {
                    text: text.split_off(offset),
                    header: header.clone(),
                },
                _ => unreachable!("only text has an inner byte position"),
            };
            reversed.push(suffix);
        }
        reversed.push(OutputItem::InputText {
            text: format!(
                "[Code Mode session output limit reached: {scope}omitted {} text bytes; discarded {} text segments, {} images, {} audio items]",
                omission.text_bytes,
                omission.text_items,
                omission.image_items,
                omission.audio_items
            ),
        });
    }
    reversed.extend(formatted.into_iter().rev());
    reversed.reverse();
    reversed
}

#[cfg(test)]
#[path = "output_render_tests.rs"]
mod tests;

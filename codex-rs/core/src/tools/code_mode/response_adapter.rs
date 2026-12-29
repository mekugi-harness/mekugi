use codex_protocol::models::DEFAULT_IMAGE_DETAIL;
use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::ImageReference;
use std::sync::Arc;

use codex_code_mode::FunctionCallOutputContentItem as Item;
use codex_code_mode::host::FigureAdmission;
use codex_utils_output_truncation::FigureReceipts;

pub(super) fn into_function_call_output_content_items(
    items: Vec<Item>,
    mut client: Option<&mut FigureReceipts>,
    labels: &mut codex_utils_output_truncation::TextLabels,
) -> Vec<FunctionCallOutputContentItem> {
    let mut admission = FigureAdmission::default();
    let mut content = Vec::with_capacity(items.len());
    for item in items {
        content.push(match item {
            Item::InputText { text } => FunctionCallOutputContentItem::InputText { text },
            Item::InputCommand { text, header } => {
                labels.record(content.len(), text.len(), header);
                FunctionCallOutputContentItem::InputText { text }
            }
            Item::InputImage { image_url, detail } => FunctionCallOutputContentItem::InputImage {
                image: ImageReference::Inline {
                    image_url: Arc::from(image_url),
                },
                detail: detail.or(Some(DEFAULT_IMAGE_DETAIL)),
            },
            Item::InputAudio { audio_url } => {
                FunctionCallOutputContentItem::inline_audio(audio_url)
            }
            Item::InputFigure { json } => {
                let Some(receipts) = client.as_deref_mut() else {
                    continue;
                };
                if !admission.admit(&json) {
                    receipts.discard(1);
                    continue;
                }
                receipts.record(content.len());
                FunctionCallOutputContentItem::InputText {
                    text: codex_code_mode::format_figure_receipt(&json),
                }
            }
        });
    }
    content
}

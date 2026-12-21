//! Bounded retention and per-observation rendering for Code Mode output.
//!
//! Keeps omission accounting inside this module until rendered. No actor or
//! transport state belongs here.

use codex_code_mode_protocol::CodeModeFigureUsage;
use codex_code_mode_protocol::CodeModeOutputTruncation;
use codex_code_mode_protocol::FunctionCallOutputContentItem as OutputItem;
use codex_utils_output_truncation::OutputBoundary;
use codex_utils_string::truncate_middle_with_marker;

mod output_collection;
mod output_render;

pub(crate) use output_collection::BoundedOutput;
#[cfg(test)]
pub(crate) use output_collection::MAX_OUTPUT_ITEMS;
#[cfg(test)]
pub(crate) use output_render::render_output;
pub(crate) use output_render::render_output_with_spill_and_stats;

/// Bound the buffered server diagnostic independently of model-visible output.
pub(crate) const MAX_SERVER_DIAGNOSTIC_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
enum OutputStorage {
    Client(Vec<OutputItem>),
    /// Allocate storage only when the observation receives output.
    Server(Option<Box<BoundedOutput>>),
}

/// The actor transfers the whole collector at each observation, so a failed
/// synchronous send can restore the original state, including any omissions.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub(crate) struct OutputCollector {
    storage: OutputStorage,
    figure_usage: CodeModeFigureUsage,
}

impl OutputCollector {
    pub(crate) fn new(mode: CodeModeOutputTruncation) -> Self {
        let storage = match mode {
            CodeModeOutputTruncation::Client => OutputStorage::Client(Vec::new()),
            CodeModeOutputTruncation::Server => OutputStorage::Server(None),
        };
        Self {
            storage,
            figure_usage: CodeModeFigureUsage::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn client(items: Vec<OutputItem>) -> Self {
        Self {
            storage: OutputStorage::Client(items),
            figure_usage: CodeModeFigureUsage::default(),
        }
    }

    pub(crate) fn push(&mut self, item: OutputItem) {
        match &mut self.storage {
            OutputStorage::Client(items) => items.push(item),
            OutputStorage::Server(output) => output.get_or_insert_with(Box::default).push(item),
        }
    }

    pub(crate) fn record_figure_usage(&mut self, usage: CodeModeFigureUsage) {
        self.figure_usage.merge(usage);
    }

    /// Server errors share the observation's output budget; their diagnostic
    /// has an independent bound. Client errors retain their original formatting.
    pub(crate) fn collect_error(&mut self, error_text: String) -> String {
        match &mut self.storage {
            OutputStorage::Client(_) => error_text,
            OutputStorage::Server(output) => {
                output
                    .get_or_insert_with(Box::default)
                    .push_error(&error_text);
                // Reuse small errors without retaining oversized backing storage.
                if error_text.capacity() <= MAX_SERVER_DIAGNOSTIC_BYTES {
                    error_text
                } else {
                    truncate_middle_with_marker(&error_text, MAX_SERVER_DIAGNOSTIC_BYTES, "…")
                }
            }
        }
    }

    pub(crate) fn take(&mut self) -> Self {
        let storage = match &mut self.storage {
            OutputStorage::Client(items) => OutputStorage::Client(std::mem::take(items)),
            OutputStorage::Server(output) => OutputStorage::Server(output.take()),
        };
        Self {
            storage,
            figure_usage: std::mem::take(&mut self.figure_usage),
        }
    }

    pub(crate) fn try_deliver(&mut self, send: impl FnOnce(Self) -> Result<(), Self>) -> bool {
        if let Err(undelivered) = send(self.take()) {
            *self = undelivered;
            return false;
        }
        true
    }

    /// Flatten the retained state only after the observer owns it.
    #[cfg(test)]
    pub(crate) fn into_collected_output(self) -> CollectedOutput {
        self.into_collected_output_and_usage().0
    }

    pub(crate) fn into_collected_output_and_usage(self) -> (CollectedOutput, CodeModeFigureUsage) {
        let output = match self.storage {
            OutputStorage::Client(items) => items.into(),
            OutputStorage::Server(Some(output)) => output.into_collected_output(),
            OutputStorage::Server(None) => CollectedOutput::default(),
        };
        (output, self.figure_usage)
    }
}

/// Retained content and where the collector had to drop data. Loss is private
/// to the runtime until it is rendered as text after the observation's budget.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CollectedOutput {
    items: Vec<OutputItem>,
    gaps: Vec<OutputGap>,
}

impl From<Vec<OutputItem>> for CollectedOutput {
    fn from(items: Vec<OutputItem>) -> Self {
        Self {
            items,
            gaps: Vec::new(),
        }
    }
}

impl CollectedOutput {
    fn push_gap(&mut self, boundary: OutputBoundary, omitted: OutputOmission) {
        if let Some(gap) = self.gaps.last_mut()
            && gap.boundary == boundary
        {
            gap.omitted.combine(omitted);
        } else {
            self.gaps.push(OutputGap { boundary, omitted });
        }
    }

    /// Takes the unformatted items. Only for client-side observations, where
    /// the caller already owns truncation and the input was not bounded.
    pub(crate) fn into_untruncated_items(self) -> Vec<OutputItem> {
        self.items
    }
}

/// Missing output at a boundary in the retained logical items. A nonzero
/// UTF-8 byte offset marks loss inside a single text item.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OutputGap {
    boundary: OutputBoundary,
    omitted: OutputOmission,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct OutputOmission {
    text_bytes: u64,
    text_items: u64,
    image_items: u64,
    audio_items: u64,
    figure_items: u64,
}

impl OutputOmission {
    fn combine(&mut self, other: Self) {
        self.text_bytes = self.text_bytes.saturating_add(other.text_bytes);
        self.text_items = self.text_items.saturating_add(other.text_items);
        self.image_items = self.image_items.saturating_add(other.image_items);
        self.audio_items = self.audio_items.saturating_add(other.audio_items);
        self.figure_items = self.figure_items.saturating_add(other.figure_items);
    }
}

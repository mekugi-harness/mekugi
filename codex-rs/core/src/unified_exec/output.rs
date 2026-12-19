//! Text retained for one unified exec output stream and the bytes omitted by its collection cap.

use std::path::Path;

use codex_utils_head_tail_buffer::HeadTailBuffer;
use codex_utils_head_tail_buffer::format_output_omission_marker;
use codex_utils_output_truncation::TruncationPolicy;
use codex_utils_output_truncation::approx_token_count;
use codex_utils_output_truncation::approx_tokens_from_byte_count;
use codex_utils_output_truncation::formatted_truncate_text_with_spill;
use codex_utils_output_truncation::truncate_text_with_spill;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum CaptureLimit {
    #[default]
    Complete,
    // The buffer retained a prefix and a suffix separated by a marker.
    Omitted {
        bytes: usize,
        tail_bytes: usize,
    },
    Tail,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CapturedStream {
    pub(crate) text: String,
    pub(crate) original_token_count: usize,
    pub(crate) limit: CaptureLimit,
}

impl From<&str> for CapturedStream {
    fn from(text: &str) -> Self {
        Self {
            text: text.to_string(),
            original_token_count: approx_token_count(text),
            ..Self::default()
        }
    }
}

impl<const N: usize> From<&HeadTailBuffer<N>> for CapturedStream {
    fn from(buffer: &HeadTailBuffer<N>) -> Self {
        let bytes = buffer.to_bytes_with_omission_marker();
        let limit = if buffer.omitted_bytes() == 0 {
            CaptureLimit::Complete
        } else {
            // The retained half can start inside a codepoint. With no log to
            // read back, exclude that fragment before sizing the suffix.
            let suffix = &bytes[bytes.len() - N.div_ceil(2)..];
            let partial = suffix
                .iter()
                .take(3)
                .take_while(|&&b| b & 0xc0 == 0x80)
                .count();
            CaptureLimit::Omitted {
                bytes: buffer.omitted_bytes(),
                tail_bytes: suffix.len() - partial,
            }
        };
        Self {
            text: String::from_utf8_lossy(&bytes).into_owned(),
            original_token_count: usize::try_from(approx_tokens_from_byte_count(
                buffer.total_bytes(),
            ))
            .unwrap_or(usize::MAX),
            limit,
        }
    }
}

pub(crate) fn output_budget(max_tokens: Option<usize>) -> usize {
    TruncationPolicy::Tokens(super::resolve_max_tokens(max_tokens))
        .byte_budget()
        .min(super::UNIFIED_EXEC_OUTPUT_MAX_BYTES / 2)
}

pub(super) fn tail(text: &str, budget: usize) -> &str {
    &text[text.ceil_char_boundary(text.len().saturating_sub(budget))..]
}

impl CapturedStream {
    pub(crate) fn truncated(&self, budget: usize) -> bool {
        self.limit != CaptureLimit::Complete || self.text.len() > budget
    }

    pub(crate) fn tail(&self, budget: usize) -> &str {
        let budget = match self.limit {
            CaptureLimit::Omitted { tail_bytes, .. } => budget.min(tail_bytes),
            CaptureLimit::Complete | CaptureLimit::Tail => budget,
        };
        tail(&self.text, budget)
    }

    pub(crate) fn render(&self, policy: Option<TruncationPolicy>) -> String {
        self.render_with_spill(policy, /*spill_dir*/ None)
    }

    pub(crate) fn render_with_spill(
        &self,
        policy: Option<TruncationPolicy>,
        spill_dir: Option<&Path>,
    ) -> String {
        let CaptureLimit::Omitted { bytes, .. } = self.limit else {
            return match policy {
                Some(policy) => formatted_truncate_text_with_spill(&self.text, policy, spill_dir),
                None => self.text.clone(),
            };
        };
        let truncated = match policy {
            Some(policy) => truncate_text_with_spill(&self.text, policy, spill_dir),
            None => self.text.clone(),
        };
        let marker = format_output_omission_marker(bytes);
        let notice = if truncated.contains(&marker) {
            String::new()
        } else {
            format!("{marker}\n")
        };
        if policy.is_none_or(|policy| self.text.len() <= policy.byte_budget()) {
            if notice.is_empty() {
                return truncated;
            }
            return format!("{notice}{truncated}");
        }
        let tokens = self.original_token_count;
        format!("Warning: truncated output (original token count: {tokens})\n{notice}\n{truncated}")
    }
}

//! Code-mode response headers use the host measurement and completed handler timing.
//! Content is already truncated; only the bounded header changes at completion.

use std::collections::HashSet;
use std::time::Duration;

use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::ResponseInputItem;
use codex_utils_output_truncation::approx_token_count;

use crate::tools::context::FunctionToolOutput;
use crate::tools::context::ToolOutput;
use crate::tools::context::ToolPayload;

pub(super) struct CodeModeToolOutput {
    output: FunctionToolOutput,
    status: String,
    host_duration: Option<Duration>,
    runs: Vec<(u64, Option<String>)>,
    history_limit: Option<usize>,
}

impl CodeModeToolOutput {
    pub(super) fn new(
        mut output: FunctionToolOutput,
        status: String,
        wall_time: Duration,
        host_duration: Option<Duration>,
    ) -> Self {
        // Use the host-only header when overhead is hidden or host timing is unavailable.
        let wall_time_seconds = (wall_time.as_secs_f32() * 10.0).round() / 10.0;
        output.body.insert(
            /*index*/ 0,
            FunctionCallOutputContentItem::InputText {
                text: format!("{status}\nWall time {wall_time_seconds:.1} seconds\nOutput:\n"),
            },
        );
        Self {
            output,
            status,
            host_duration,
            runs: Vec::new(),
            history_limit: None,
        }
    }

    /// Label only actual command blocks that survived budgeting. Silent,
    /// omitted and transformed results still need their native receipt.
    pub(super) fn with_runs(
        mut self,
        runs: super::command_runs::Receipts,
        labels: codex_utils_output_truncation::TextLabels,
        model_info: &codex_protocol::openai_models::ModelInfo,
        body_budget: usize,
    ) -> Self {
        let mut visible = HashSet::new();
        let mut overhead = 0;
        let mut repeats = Vec::new();
        for (index, header) in labels.into_labels() {
            // Item zero is the cell status, not part of the script observation.
            if let Some(FunctionCallOutputContentItem::InputText { text }) =
                self.output.body.get_mut(index + 1)
            {
                let prefix = format!("{header}\n");
                text.insert_str(0, &prefix);
                let base = header
                    .split_once(" L")
                    .map_or(header.as_str(), |(base, _)| base);
                if visible.insert(base.to_owned()) {
                    overhead += approx_token_count(&prefix);
                } else {
                    repeats.push(index + 1);
                }
            }
        }
        let mut missing = Vec::new();
        for (number, receipt) in runs {
            self.runs.push((number, receipt.destination));
            if !visible.contains(&receipt.header) {
                missing.push(receipt.header);
            }
        }
        let mut suffix = String::new();
        if !missing.is_empty() {
            suffix.push_str(&format!("\nRuns: {}", missing.join(" ")));
        }
        // One receipt per command is mandatory. Charge further selections,
        // including their headers, to the body budget. Drop whole reprints,
        // not arbitrary bytes that might include the next command's ID.
        if !repeats.is_empty() {
            let total: usize = self.output.body[1..].iter().map(text_cost).sum();
            let mut excess = total.saturating_sub(body_budget.saturating_add(overhead));
            let mut keep = repeats.len();
            while excess > 0 && keep > 0 {
                keep -= 1;
                excess = excess.saturating_sub(text_cost(&self.output.body[repeats[keep]]));
            }
            if keep < repeats.len() {
                let omitted = repeats.len() - keep;
                suffix.push_str(&format!("\n[omitted {omitted} repeated command excerpts]"));
                let mut drop_indices = repeats[keep..].iter().copied().peekable();
                let mut index = 0;
                self.output.body.retain(|_| {
                    let keep = drop_indices.next_if_eq(&index).is_none();
                    index += 1;
                    keep
                });
            }
        }
        if !suffix.is_empty() {
            overhead += approx_token_count(&suffix);
            if let FunctionCallOutputContentItem::InputText { text } = &mut self.output.body[0] {
                text.insert_str(self.status.len(), &suffix);
            }
            self.status.push_str(&suffix);
        }
        // History must not truncate a producer-budgeted result a second
        // time because of the control labels, including repeated selections.
        if overhead != 0 {
            let budget = codex_utils_output_truncation::with_serialization_allowance(
                model_info.truncation_policy.into(),
            );
            self.history_limit = Some(budget.token_budget().saturating_add(overhead));
        }
        self
    }
}

fn text_cost(item: &FunctionCallOutputContentItem) -> usize {
    match item {
        FunctionCallOutputContentItem::InputText { text } => approx_token_count(text),
        FunctionCallOutputContentItem::InputImage { .. }
        | FunctionCallOutputContentItem::InputAudio { .. }
        | FunctionCallOutputContentItem::EncryptedContent { .. } => 0,
    }
}

impl ToolOutput for CodeModeToolOutput {
    fn command_runs(&self) -> &[(u64, Option<String>)] {
        &self.runs
    }

    fn fallback_token_limit_override(&self) -> Option<usize> {
        self.history_limit.map(|limit| {
            // The text-only producer budgets one joined string. History
            // rounds each item up separately, after the timing header is
            // final. Preserve the already bounded observation in both cases.
            let rendered = self.output.body.iter().map(text_cost).sum();
            limit.max(rendered)
        })
    }

    fn output_budget_applied(&self) -> bool {
        true
    }

    fn log_output(&self) -> String {
        self.output.log_output()
    }

    fn success_for_logging(&self) -> bool {
        self.output.success_for_logging()
    }

    fn set_handler_duration_ms(&mut self, handler_duration_ms: u64) {
        let Some(host_duration) = self.host_duration else {
            return;
        };
        let total_seconds = handler_duration_ms as f64 / 1_000.0;
        let host_seconds = host_duration.as_secs_f64();
        // Match the logged measurements before rounding. Millisecond quantization of the
        // outer measurement can legitimately produce a small negative difference.
        let overhead_seconds = total_seconds - host_seconds;
        let status = &self.status;
        // The constructor owns this slot; script text and media stay untouched.
        self.output.body[0] = FunctionCallOutputContentItem::InputText {
            text: format!(
                "{status}\nWall time {total_seconds:.3} seconds (code-mode {host_seconds:.3} seconds; overhead {overhead_seconds:.3} seconds)\nOutput:\n"
            ),
        };
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        self.output.to_response_item(call_id, payload)
    }
}

#[cfg(test)]
#[path = "output_tests.rs"]
mod tests;

use crate::original_image_detail::sanitize_original_image_detail;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::session::turn_context::TurnContext;
use crate::session::turn_context::TurnEnvironment;
use crate::tools::executed_tool_calls::PendingResultBody;
use crate::turn_diff_tracker::TurnDiffTracker;
use crate::unified_exec::output::CapturedStream;
use crate::unified_exec::resolve_max_tokens;
use codex_extension_api::ToolCallOutcome;
use codex_protocol::ResponseItemId;
use codex_protocol::mcp::CallToolResult;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::FunctionCallOutputPayload;
use codex_protocol::models::ResponseInputItem;
use codex_protocol::models::ResponseItem;
use codex_protocol::models::ToolResultMetadata;
use codex_protocol::models::function_call_output_content_items_to_text;
use codex_tools::LoadableToolSpec;
pub use codex_tools::ToolChangeNotice;
use codex_tools::ToolName;
use codex_utils_audio::estimate_tool_audio_tokens;
use codex_utils_output_truncation::TruncationPolicy;
use codex_utils_output_truncation::truncate_function_output_payload_with_spill;
use codex_utils_output_truncation::with_serialization_allowance;
use codex_utils_path_uri::PathUri;
use serde::Serialize;
use serde_json::Value as JsonValue;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

pub use codex_tools::ToolOutput;
pub use codex_tools::ToolPayload;

pub(crate) fn boxed_tool_output<T>(output: T) -> Box<dyn ToolOutput>
where
    T: ToolOutput + 'static,
{
    Box::new(output)
}

pub type SharedTurnDiffTracker = Arc<Mutex<TurnDiffTracker>>;

/// Host-observed state for one call, owned outside its abortable dispatch task.
/// Delivery does not finish the call: post-tool hooks can still be cancelled.
#[derive(Default)]
pub(crate) struct ToolCallState {
    pub(crate) terminal_outcome: OnceLock<ToolCallOutcome>,
    pub(crate) handler_started_at: OnceLock<Instant>,
    pub(crate) delivered_assistant_message: OnceLock<String>,
    pub(crate) invocation: crate::agent::host::InvocationReservation,
}

/// A prepared result is not delivery. Only its complete text in native output
/// may carry this receipt into history, where ordinary sampling confirms it.
#[derive(Clone)]
pub(crate) struct CaptureDeliveryCandidate {
    pub(crate) rendered_text: String,
    pub(crate) receipt: codex_history::CaptureDeliveryReceipt,
}

impl CaptureDeliveryCandidate {
    pub(crate) fn retained_bytes(&self) -> usize {
        self.rendered_text.len()
            + self.receipt.context_id.len()
            + self.receipt.operation_id.len()
            + self.receipt.intervals.len()
                * std::mem::size_of::<codex_protocol::agent_capture::CaptureInterval>()
            + self
                .receipt
                .intervals
                .iter()
                .map(|interval| {
                    interval.key.len()
                        + interval.change_id.len()
                        + interval.legacy_record_key.as_ref().map_or(0, String::len)
                })
                .sum::<usize>()
    }

    pub(crate) fn matches_output(&self, item: &ResponseItem) -> bool {
        let output = match item {
            ResponseItem::FunctionCallOutput { output, .. }
            | ResponseItem::CustomToolCallOutput { output, .. } => output,
            _ => return false,
        };
        if self.rendered_text.is_empty() {
            return false;
        }
        // text(result) serializes objects, whereas text(result.output) emits raw text.
        // Neither a partial rendering nor an arbitrary transform proves delivery.
        let escaped = serde_json::to_string(&self.rendered_text).expect("serialize capture text");
        let contains = |text: &str| text.contains(&self.rendered_text) || text.contains(&escaped);
        match &output.body {
            FunctionCallOutputBody::Text(text) => contains(text),
            FunctionCallOutputBody::ContentItems(items) => items.iter().any(|item| {
                matches!(item, FunctionCallOutputContentItem::InputText { text } if contains(text))
            }),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ToolCallSource {
    Direct,
    DirectPlaintextMessage,
    CodeMode {
        /// Runtime cell that issued the nested tool request.
        cell_id: String,
        /// Code-mode's per-cell tool invocation id. This is useful for
        /// debugging the JS/runtime bridge, but it is not the Codex tool call id
        /// because the runtime id only needs to be unique within one cell.
        runtime_tool_call_id: String,
    },
}

/// Targets captured from the original call. Environments follow the order declared by the tool.
#[derive(Clone, Default)]
pub(crate) enum ToolEnvironments {
    #[default]
    All,
    Terminal(crate::unified_exec::TerminalSession),
    Arguments(Vec<(&'static str, Arc<TurnEnvironment>)>),
    Mcp {
        server: Option<String>,
        owner: Option<String>,
    },
}

impl ToolEnvironments {
    pub(crate) fn single_executor(env: &TurnEnvironment) -> Self {
        Self::Arguments(vec![("environment_id", Arc::new(env.clone()))])
    }

    pub(crate) fn single_id(&self) -> Option<&str> {
        match self {
            Self::Arguments(args) => match args.as_slice() {
                [(_, env)] => Some(&env.selection.environment_id),
                _ => None,
            },
            Self::Terminal(terminal) => Some(&terminal.environment_id),
            Self::Mcp { owner, .. } => owner.as_deref(),
            Self::All => None,
        }
    }

    pub(crate) fn hook_ids(&self) -> Vec<&str> {
        match self {
            Self::Arguments(args) => args
                .iter()
                .map(|(_, env)| env.selection.environment_id.as_str())
                .collect(),
            _ => self.single_id().into_iter().collect(),
        }
    }
}

#[derive(Clone)]
pub struct ToolInvocation {
    pub session: Arc<Session>,
    // TODO(sayan): Remove this compatibility field once handlers use `step_context.turn`.
    pub turn: Arc<TurnContext>,
    pub(crate) step_context: Arc<StepContext>,
    pub cancellation_token: CancellationToken,
    pub tracker: SharedTurnDiffTracker,
    pub call_id: String,
    pub tool_name: ToolName,
    pub source: ToolCallSource,
    pub payload: ToolPayload,
    /// Original function-call evidence owned by this invocation, independent of live history.
    pub native_call: Option<Arc<ResponseItem>>,
    /// Captured before PreToolUse and retained across input rewrites.
    pub(crate) environments: ToolEnvironments,
}

/// Identity of the model call that started a tool invocation, retained across code-mode waits.
#[derive(Clone)]
pub(crate) struct ToolCallOrigin {
    /// Best-effort lookup: invocations without a matching history item still
    /// retain their known window ID.
    pub(crate) item_id: Option<ResponseItemId>,
    pub(crate) window_id: String,
}

impl ToolInvocation {
    /// Returns the item and window that requested this call or started its code-mode cell.
    pub(crate) async fn originating_call(&self) -> Option<ToolCallOrigin> {
        if let ToolCallSource::CodeMode { cell_id, .. } = &self.source {
            return self
                .session
                .services
                .code_mode_service
                .cell_originating_call(&codex_code_mode::CellId::new(cell_id.clone()));
        }

        let item_id = self
            .session
            .clone_history()
            .await
            .raw_items()
            .rev()
            .find_map(|item| match item {
                ResponseItem::FunctionCall { id, call_id, .. }
                | ResponseItem::CustomToolCall { id, call_id, .. }
                    if call_id == &self.call_id =>
                {
                    id.clone()
                }
                _ => None,
            });
        Some(ToolCallOrigin {
            item_id,
            window_id: self.session.current_window_id().await,
        })
    }
}

#[derive(Clone, Debug)]
pub struct McpToolOutput {
    pub result: CallToolResult,
    pub tool_input: JsonValue,
    // Keep the original metadata for hooks; this flag only controls analytics capture.
    pub(crate) result_metadata_capture_allowed: bool,
    pub(crate) result_capture: Option<Arc<PendingResultBody>>,
    pub wall_time: Duration,
    pub original_image_detail_supported: bool,
    pub truncation_policy: TruncationPolicy,
    pub truncated_output_dir: Option<PathBuf>,
}

impl ToolOutput for McpToolOutput {
    fn output_budget_applied(&self) -> bool {
        true
    }

    fn log_output(&self) -> String {
        // Logging has its own budget; do not first apply the model-context budget.
        let output = self.result.log_output();
        let wall_time_seconds = self.wall_time.as_secs_f64();
        let header = format!("Wall time: {wall_time_seconds:.4} seconds\nOutput:");
        if output.is_empty() {
            header
        } else {
            format!("{header}\n{output}")
        }
    }

    fn success_for_logging(&self) -> bool {
        self.result.success()
    }

    fn fallback_token_limit_override(&self) -> Option<usize> {
        Some(with_serialization_allowance(self.truncation_policy).token_budget())
    }

    fn to_response_item(&self, call_id: &str, _payload: &ToolPayload) -> ResponseInputItem {
        ResponseInputItem::FunctionCallOutput {
            call_id: call_id.to_string(),
            output: self.response_payload(),
        }
    }

    fn code_mode_result(&self, payload: &ToolPayload) -> JsonValue {
        self.result.code_mode_result(payload)
    }

    fn tool_result_metadata(&self) -> ToolResultMetadata {
        if !self.result_metadata_capture_allowed {
            return ToolResultMetadata::default();
        }
        let result_id = self
            .result_capture
            .as_ref()
            .filter(|_| self.result.success())
            .and_then(|capture| capture.accept());
        self.result
            .meta
            .as_ref()
            .map(ToolResultMetadata::new)
            .unwrap_or_default()
            .with_result_id(result_id)
    }

    fn post_tool_use_input(&self, _payload: &ToolPayload) -> Option<JsonValue> {
        Some(self.tool_input.clone())
    }

    fn post_tool_use_response(&self, _call_id: &str, _payload: &ToolPayload) -> Option<JsonValue> {
        serde_json::to_value(&self.result).ok()
    }
}

impl McpToolOutput {
    fn response_payload(&self) -> FunctionCallOutputPayload {
        let mut payload = self.result.as_function_call_output_payload();
        if let Some(items) = payload.content_items_mut() {
            sanitize_original_image_detail(self.original_image_detail_supported, items);
        }

        let wall_time_seconds = self.wall_time.as_secs_f64();
        let header = format!("Wall time: {wall_time_seconds:.4} seconds\nOutput:");

        match &mut payload.body {
            FunctionCallOutputBody::Text(text) => {
                if text.is_empty() {
                    *text = header;
                } else {
                    *text = format!("{header}\n{text}");
                }
            }
            FunctionCallOutputBody::ContentItems(items) => {
                items.insert(0, FunctionCallOutputContentItem::InputText { text: header });
            }
        }

        // History receives this budget in tokens. Code Mode keeps the raw result.
        truncate_function_output_payload_with_spill(
            &mut payload,
            with_serialization_allowance(self.truncation_policy),
            estimate_tool_audio_tokens,
            self.truncated_output_dir.as_deref(),
        );
        payload
    }
}

#[derive(Clone)]
pub struct ToolSearchOutput {
    pub tools: Vec<LoadableToolSpec>,
}

impl ToolOutput for ToolSearchOutput {
    fn log_output(&self) -> String {
        let tools = self
            .tools
            .iter()
            .map(|tool| {
                serde_json::to_value(tool).unwrap_or_else(|err| {
                    JsonValue::String(format!("failed to serialize tool_search output: {err}"))
                })
            })
            .collect();
        JsonValue::Array(tools).to_string()
    }

    fn success_for_logging(&self) -> bool {
        true
    }

    fn to_response_item(&self, call_id: &str, _payload: &ToolPayload) -> ResponseInputItem {
        ResponseInputItem::ToolSearchOutput {
            call_id: call_id.to_string(),
            status: "completed".to_string(),
            execution: "client".to_string(),
            tools: self
                .tools
                .iter()
                .map(|tool| {
                    serde_json::to_value(tool).unwrap_or_else(|err| {
                        JsonValue::String(format!("failed to serialize tool_search output: {err}"))
                    })
                })
                .collect(),
        }
    }
}

pub struct FunctionToolOutput {
    pub body: Vec<FunctionCallOutputContentItem>,
    pub success: Option<bool>,
    pub post_tool_use_response: Option<JsonValue>,
}

impl FunctionToolOutput {
    pub fn from_text(text: String, success: Option<bool>) -> Self {
        Self {
            body: vec![FunctionCallOutputContentItem::InputText { text }],
            success,
            post_tool_use_response: None,
        }
    }

    pub fn from_content(
        content: Vec<FunctionCallOutputContentItem>,
        success: Option<bool>,
    ) -> Self {
        Self {
            body: content,
            success,
            post_tool_use_response: None,
        }
    }

    #[allow(dead_code)]
    pub fn into_text(self) -> String {
        function_call_output_content_items_to_text(&self.body).unwrap_or_default()
    }
}

impl ToolOutput for FunctionToolOutput {
    fn log_output(&self) -> String {
        function_call_output_content_items_to_text(&self.body).unwrap_or_default()
    }

    fn success_for_logging(&self) -> bool {
        self.success.unwrap_or(true)
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        function_tool_response(call_id, payload, self.body.clone(), self.success)
    }

    fn post_tool_use_response(&self, _call_id: &str, _payload: &ToolPayload) -> Option<JsonValue> {
        self.post_tool_use_response.clone()
    }
}

pub(crate) fn tool_change_notice_from_record(
    record: &codex_change_history::ChangeRecord,
) -> Option<ToolChangeNotice> {
    enum GroupedFiles<'a> {
        One(&'a str),
        Two(&'a str, &'a str),
        Many {
            first: &'a str,
            second: &'a str,
            count: usize,
        },
    }

    if !record.metadata.source_kind.is_authored() || record.is_retained_vcs_diagnostic() {
        return None;
    }
    let files: Vec<_> = record
        .files
        .iter()
        .filter(|file| !file.is_binary())
        .collect();
    if files.is_empty() {
        return None;
    }
    let mut grouped_indices: HashMap<&str, usize> = HashMap::new();
    let mut grouped_reasons: Vec<(&str, GroupedFiles<'_>)> = Vec::new();
    for file in files {
        let reason = match &file.coverage {
            codex_change_history::CoverageStatus::Complete => continue,
            codex_change_history::CoverageStatus::Partial { reason }
            | codex_change_history::CoverageStatus::MissingBaseline { reason } => reason.as_str(),
        };
        if let Some(&idx) = grouped_indices.get(reason) {
            let entry = &mut grouped_reasons[idx].1;
            *entry = match *entry {
                GroupedFiles::One(first) => GroupedFiles::Two(first, file.rel_path.as_str()),
                GroupedFiles::Two(first, second) => GroupedFiles::Many {
                    first,
                    second,
                    count: 3,
                },
                GroupedFiles::Many {
                    first,
                    second,
                    count,
                } => GroupedFiles::Many {
                    first,
                    second,
                    count: count + 1,
                },
            };
        } else {
            let idx = grouped_reasons.len();
            grouped_indices.insert(reason, idx);
            grouped_reasons.push((reason, GroupedFiles::One(file.rel_path.as_str())));
        }
    }
    let incomplete_notes = grouped_reasons
        .into_iter()
        .map(|(reason, group)| match group {
            GroupedFiles::One(only_path) => format!("{only_path:?}: {reason}"),
            GroupedFiles::Two(first, second) => {
                format!("{reason} (2 files: {first:?}, {second:?})")
            }
            GroupedFiles::Many {
                first,
                second,
                count,
            } => format!("{reason} ({count} files, e.g. {first:?}, {second:?})"),
        })
        .collect();
    Some(ToolChangeNotice {
        change_id: record.id.to_string(),
        incomplete_notes,
    })
}

fn text_response_with_notice(
    call_id: &str,
    payload: &ToolPayload,
    text: String,
    change_notice: Option<&ToolChangeNotice>,
) -> ResponseInputItem {
    let mut items = vec![FunctionCallOutputContentItem::InputText { text }];
    if let Some(text) = change_notice
        .map(ToolChangeNotice::format_notice)
        .filter(|s| !s.is_empty())
    {
        items.push(FunctionCallOutputContentItem::InputText { text });
    }
    function_tool_response(call_id, payload, items, Some(true))
}

pub struct ApplyPatchToolOutput {
    pub text: String,
    pub change_notice: Option<ToolChangeNotice>,
}

impl ApplyPatchToolOutput {
    pub fn from_text(text: String) -> Self {
        Self {
            text,
            change_notice: None,
        }
    }

    pub fn with_change_notice(mut self, change_notice: Option<ToolChangeNotice>) -> Self {
        self.change_notice = change_notice;
        self
    }
}

impl ToolOutput for ApplyPatchToolOutput {
    fn log_output(&self) -> String {
        self.text.clone()
    }

    fn success_for_logging(&self) -> bool {
        true
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        text_response_with_notice(
            call_id,
            payload,
            self.text.clone(),
            self.change_notice.as_ref(),
        )
    }

    fn post_tool_use_response(&self, _call_id: &str, _payload: &ToolPayload) -> Option<JsonValue> {
        Some(JsonValue::String(self.text.clone()))
    }

    fn code_mode_result(&self, _payload: &ToolPayload) -> JsonValue {
        #[derive(Serialize)]
        struct ApplyPatchCodeModeResult<'a> {
            output: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            change_id: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            capture_incomplete: Option<&'a [String]>,
        }

        let result = ApplyPatchCodeModeResult {
            output: &self.text,
            change_id: self
                .change_notice
                .as_ref()
                .map(|notice| notice.change_id.as_str()),
            capture_incomplete: self
                .change_notice
                .as_ref()
                .filter(|notice| !notice.incomplete_notes.is_empty())
                .map(|notice| notice.incomplete_notes.as_slice()),
        };
        serde_json::to_value(result).unwrap_or_else(|err| {
            JsonValue::String(format!("failed to serialize apply_patch result: {err}"))
        })
    }

    fn change_notice(&self) -> Option<ToolChangeNotice> {
        self.change_notice.clone()
    }
}

pub struct AbortedToolOutput {
    pub message: String,
}

impl ToolOutput for AbortedToolOutput {
    fn was_aborted(&self) -> bool {
        true
    }

    fn log_output(&self) -> String {
        self.message.clone()
    }

    fn success_for_logging(&self) -> bool {
        false
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        match payload {
            ToolPayload::ToolSearch { .. } => ResponseInputItem::ToolSearchOutput {
                call_id: call_id.to_string(),
                status: "completed".to_string(),
                execution: "client".to_string(),
                tools: Vec::new(),
            },
            _ => function_tool_response(
                call_id,
                payload,
                vec![FunctionCallOutputContentItem::InputText {
                    text: self.message.clone(),
                }],
                /*success*/ None,
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExecCommandToolOutput {
    pub event_call_id: String,
    pub chunk_id: String,
    pub wall_time: Duration,
    /// Output retained by collection, before model-facing truncation.
    pub(crate) raw_output: CapturedStream,
    pub truncation_policy: TruncationPolicy,
    pub max_output_tokens: Option<usize>,
    pub process_id: Option<i32>,
    pub exit_code: Option<i32>,
    pub original_token_count: Option<usize>,
    pub hook_command: Option<String>,
    /// Local execution cwd retained for PostToolUse, independent of the collecting
    /// turn. Remote commands leave this unset to retain the host hook cwd.
    pub tool_cwd: Option<PathUri>,
    /// Optional `$SESSION_TMP/truncated_output` directory for spilling truncated output.
    pub truncated_output_dir: Option<PathBuf>,
    /// Durable change-history receipt allocated when the command finished.
    pub change_notice: Option<ToolChangeNotice>,
}

impl ToolOutput for ExecCommandToolOutput {
    fn log_output(&self) -> String {
        // The telemetry budget must not inherit the model's output-token limit.
        let output = self
            .raw_output
            .render(/*policy*/ None, self.original_token_count);
        format!("{}\n{output}", self.response_header())
    }

    fn success_for_logging(&self) -> bool {
        true
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        text_response_with_notice(
            call_id,
            payload,
            self.response_text(),
            self.change_notice.as_ref(),
        )
    }

    fn post_tool_use_id(&self, call_id: &str) -> String {
        if self.event_call_id.is_empty() {
            call_id.to_string()
        } else {
            self.event_call_id.clone()
        }
    }

    fn post_tool_use_input(&self, _payload: &ToolPayload) -> Option<JsonValue> {
        self.hook_command
            .as_ref()
            .map(|command| serde_json::json!({ "command": command }))
    }

    fn post_tool_use_cwd(&self) -> Option<PathUri> {
        self.tool_cwd.clone()
    }

    fn post_tool_use_response(&self, _call_id: &str, _payload: &ToolPayload) -> Option<JsonValue> {
        if self.process_id.is_some() || self.hook_command.is_none() {
            return None;
        }

        Some(JsonValue::String(
            self.truncated_output_with_policy(self.model_output_policy()),
        ))
    }

    fn code_mode_result(&self, _payload: &ToolPayload) -> JsonValue {
        #[derive(Serialize)]
        struct UnifiedExecCodeModeResult {
            #[serde(skip_serializing_if = "Option::is_none")]
            event_call_id: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            chunk_id: Option<String>,
            wall_time_seconds: f64,
            #[serde(skip_serializing_if = "Option::is_none")]
            exit_code: Option<i32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            session_id: Option<i32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            original_token_count: Option<usize>,
            output: String,
            #[serde(skip_serializing_if = "Option::is_none")]
            change_id: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            capture_incomplete: Option<Vec<String>>,
        }

        let result = UnifiedExecCodeModeResult {
            event_call_id: (!self.event_call_id.is_empty()).then(|| self.event_call_id.clone()),
            chunk_id: (!self.chunk_id.is_empty()).then(|| self.chunk_id.clone()),
            wall_time_seconds: self.wall_time.as_secs_f64(),
            exit_code: self.exit_code,
            session_id: self.process_id,
            original_token_count: self.original_token_count,
            output: match self.max_output_tokens {
                Some(max_tokens) => self.raw_output.render_with_spill(
                    Some(TruncationPolicy::Tokens(max_tokens)),
                    self.original_token_count,
                    self.truncated_output_dir.as_deref(),
                ),
                None => self.raw_output.text.clone(),
            },
            change_id: self
                .change_notice
                .as_ref()
                .map(|notice| notice.change_id.clone()),
            capture_incomplete: self
                .change_notice
                .as_ref()
                .filter(|notice| !notice.incomplete_notes.is_empty())
                .map(|notice| notice.incomplete_notes.clone()),
        };

        serde_json::to_value(result).unwrap_or_else(|err| {
            JsonValue::String(format!("failed to serialize exec result: {err}"))
        })
    }

    fn change_notice(&self) -> Option<ToolChangeNotice> {
        self.change_notice.clone()
    }
}

impl ExecCommandToolOutput {
    fn model_output_policy(&self) -> TruncationPolicy {
        let requested_policy = TruncationPolicy::Tokens(resolve_max_tokens(self.max_output_tokens));
        if requested_policy.byte_budget() < self.truncation_policy.byte_budget() {
            requested_policy
        } else {
            self.truncation_policy
        }
    }

    #[cfg(test)]
    pub(crate) fn truncated_output(&self, max_tokens: usize) -> String {
        self.truncated_output_with_policy(TruncationPolicy::Tokens(max_tokens))
    }

    fn truncated_output_with_policy(&self, policy: TruncationPolicy) -> String {
        self.raw_output
            .render(Some(policy), self.original_token_count)
    }

    fn response_header(&self) -> String {
        let mut sections = Vec::new();

        if !self.chunk_id.is_empty() {
            sections.push(format!("Chunk ID: {}", self.chunk_id));
        }

        let wall_time_seconds = self.wall_time.as_secs_f64();
        sections.push(format!("Wall time: {wall_time_seconds:.4} seconds"));

        if let Some(exit_code) = self.exit_code {
            sections.push(format!("Process exited with code {exit_code}"));
        }

        if let Some(process_id) = &self.process_id {
            sections.push(format!("Process running with session ID {process_id}"));
        }

        if let Some(original_token_count) = self.original_token_count {
            sections.push(format!("Original token count: {original_token_count}"));
        }

        sections.push("Output:".to_string());
        sections.join("\n")
    }

    fn response_text(&self) -> String {
        let header = self.response_header();
        let spill_suffix_reserve = if self.truncated_output_dir.is_some() {
            " (id: 00000000)".len()
        } else {
            0
        };
        let output_budget = with_serialization_allowance(self.truncation_policy)
            .byte_budget()
            .saturating_sub(
                header
                    .len()
                    .saturating_add(/*rhs*/ 1)
                    .saturating_add(spill_suffix_reserve),
            );
        let mut policy = self.model_output_policy();
        let mut output = self.truncated_output_with_policy(policy);

        // History applies this same serialization budget to the complete response.
        // Reserve room for metadata, warning headers, and the truncation marker so
        // it does not truncate an already-truncated output a second time.
        while output.len() > output_budget && policy.byte_budget() > 0 {
            let excess_bytes = output.len() - output_budget;
            policy = match policy {
                TruncationPolicy::Bytes(bytes) => {
                    TruncationPolicy::Bytes(bytes.saturating_sub(excess_bytes))
                }
                TruncationPolicy::Tokens(tokens) => TruncationPolicy::Tokens(
                    tokens.saturating_sub(TruncationPolicy::Bytes(excess_bytes).token_budget()),
                ),
            };
            output = self.truncated_output_with_policy(policy);
        }

        if self.truncated_output_dir.is_some() {
            output = self.raw_output.render_with_spill(
                Some(policy),
                self.original_token_count,
                self.truncated_output_dir.as_deref(),
            );
        }

        format!("{header}\n{output}")
    }
}

fn function_tool_response(
    call_id: &str,
    payload: &ToolPayload,
    body: Vec<FunctionCallOutputContentItem>,
    success: Option<bool>,
) -> ResponseInputItem {
    let body = match body.as_slice() {
        [FunctionCallOutputContentItem::InputText { text }] => {
            FunctionCallOutputBody::Text(text.clone())
        }
        _ => FunctionCallOutputBody::ContentItems(body),
    };

    if matches!(payload, ToolPayload::Custom { .. }) {
        return ResponseInputItem::CustomToolCallOutput {
            call_id: call_id.to_string(),
            name: None,
            output: FunctionCallOutputPayload { body, success },
        };
    }

    ResponseInputItem::FunctionCallOutput {
        call_id: call_id.to_string(),
        output: FunctionCallOutputPayload { body, success },
    }
}

#[cfg(test)]
#[path = "context_tests.rs"]
mod tests;

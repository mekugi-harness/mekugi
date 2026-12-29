//! Semantic native operation facts for launch-local counters, independent of analytics export.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub struct FeatureUseFact {
    pub thread_id: String,
    pub operation: String,
    pub event: FeatureUseEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
#[ts(export_to = "v2/")]
pub enum FeatureUseEvent {
    OutputDeduplicated {
        bytes: u64,
        tokens: u64,
    },
    Invocations {
        counts: std::collections::BTreeMap<String, u64>,
    },
    ResetCompleted,
    SelfResetRequested {
        #[serde(default)]
        preload: bool,
    },
    SelfResetCompleted,
    SelfResetFailed,
    ChildAdmitted {
        #[serde(default)]
        preload: bool,
        #[serde(default)]
        sources: bool,
    },
    PreloadRejected,
    FinalDelivered {
        #[serde(default)]
        changes: bool,
    },
    MessageAccepted {
        #[serde(default)]
        sources: bool,
        #[serde(default)]
        btw: bool,
    },
    SideQuestionRejected,
    SideQuestionFailed,
    WaitStarted {
        #[serde(default)]
        all: bool,
        #[serde(default)]
        progress: bool,
    },
    ProgressDelivered,
    AssignmentDelivered {
        #[serde(default)]
        sources: bool,
    },
    ReloadSourcesFailed {
        count: u64,
    },
    FigureHelpUsed {
        #[serde(default)]
        index: u64,
        #[serde(default)]
        by_type: u64,
        #[serde(default)]
        unknown: u64,
    },
    FigureObserved {
        #[serde(default)]
        valid: u64,
        #[serde(default)]
        rejected: u64,
        #[serde(default)]
        retained: u64,
        #[serde(default)]
        omitted: u64,
        #[serde(default)]
        receipts_omitted: u64,
        #[serde(default)]
        reports: u64,
    },
    AsyncQuestionsObserved {
        #[serde(default)]
        questions: u64,
        #[serde(default)]
        preview_text_options: u64,
        #[serde(default)]
        preview_figure_options: u64,
    },
    AsyncPreviewFigureRejected,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export_to = "v2/")]
pub struct FeatureUseCounts {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub invocations: std::collections::BTreeMap<String, u64>,
    pub output_deduplication_bytes: u64,
    pub output_deduplication_tokens: u64,
    pub compactions: u64,
    pub self_compactions: u64,
    pub compaction_preloads: u64,
    pub spawns: u64,
    pub spawn_preloads: u64,
    pub preload_rejections: u64,
    pub finals: u64,
    pub completion_changes: u64,
    pub messages: u64,
    pub side_questions: u64,
    pub side_question_rejections: u64,
    pub side_question_failures: u64,
    pub waits: u64,
    pub all_waits: u64,
    pub progress_waits: u64,
    pub progress_yields: u64,
    pub assignment_sources: u64,
    pub message_sources: u64,
    pub self_compactions_completed: u64,
    pub self_compaction_failures: u64,
    pub reload_source_failures: u64,
    pub followups: u64,
    pub spawn_sources: u64,
    pub followup_sources: u64,
    pub figure_help_calls: u64,
    pub figure_help_index: u64,
    pub figure_help_by_type: u64,
    pub figure_help_unknown: u64,
    pub figure_calls: u64,
    pub figure_valid: u64,
    pub figure_rejected: u64,
    pub figure_retained: u64,
    pub figure_omitted: u64,
    pub figure_receipts_omitted: u64,
    pub figure_reports: u64,
    pub async_question_requests: u64,
    pub async_questions: u64,
    pub async_preview_text_options: u64,
    pub async_preview_figure_requests: u64,
    pub async_preview_figure_options: u64,
    pub async_preview_figure_rejected_requests: u64,
}

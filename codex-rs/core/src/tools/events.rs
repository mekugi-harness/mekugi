use crate::session::session::Session;
use crate::session::turn_context::TurnContext;
use codex_analytics::ArtifactOperation;
use codex_analytics::ArtifactOperationLifecycle;
use codex_analytics::build_track_events_context;
use codex_core_plugins::PluginCommandAttribution;
use codex_core_plugins::recognize_artifact_operation;
use codex_otel::ARTIFACT_OPERATION_EXPECTED_OUTPUT_COUNT_METRIC;
use codex_otel::ARTIFACT_OPERATION_STARTED_METRIC;
use codex_protocol::exec_output::ExecToolCallOutput;
use codex_protocol::items::CommandExecutionItem;
use codex_protocol::items::CommandExecutionStatus;
use codex_protocol::items::ModelInvocationContext;
use codex_protocol::items::TurnItem;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::parse_command::ParsedCommand;
use codex_protocol::protocol::ExecCommandSource;
use codex_protocol::protocol::ExecCommandStatus;
use codex_shell_command::parse_command::parse_command;
use codex_utils_path_uri::PathUri;
use codex_utils_string::truncate_middle_with_token_budget;
use std::time::Duration;

const REJECTION_MESSAGE_MAX_TOKENS: usize = 900;

pub(super) fn truncate_rejection_message(message: &str) -> String {
    truncate_middle_with_token_budget(message, REJECTION_MESSAGE_MAX_TOKENS).0
}

#[derive(Clone, Copy)]
pub(crate) struct ToolEventCtx<'a> {
    pub sandbox_type: Option<codex_protocol::sandbox::SandboxType>,
    pub model_context: Option<&'a ModelInvocationContext>,
    pub session: &'a Session,
    pub turn: &'a TurnContext,
    /// Model captured by the step that issued this call, including delayed completion events.
    pub model_info: &'a ModelInfo,
    pub call_id: &'a str,
}

impl<'a> ToolEventCtx<'a> {
    pub fn new(
        session: &'a Session,
        turn: &'a TurnContext,
        model_info: &'a ModelInfo,
        call_id: &'a str,
    ) -> Self {
        Self {
            model_context: None,
            sandbox_type: None,
            session,
            turn,
            model_info,
            call_id,
        }
    }
}

pub(crate) enum ToolEventStage {
    Begin,
    Success(ExecToolCallOutput),
    Failure(ToolEventFailure),
}

pub(crate) enum ToolEventFailure {
    Output(ExecToolCallOutput),
    Message(String),
    Rejected(String),
}

async fn emit_exec_command_begin(ctx: ToolEventCtx<'_>, exec_input: &ExecCommandInput<'_>) {
    if exec_input.source == ExecCommandSource::UnifiedExecStartup
        && let Some(attribution) = exec_input.plugin_attribution
        && let Some(operation) = recognize_artifact_operation(Some(attribution), exec_input.command)
    {
        let metric_tags = [
            ("skill", operation.plugin_name),
            ("artifact_type", operation.artifact_type),
            ("operation_kind", operation.operation_kind),
            ("output_format", operation.output_format),
            ("execution_backend", "unified_exec"),
        ];
        let session_telemetry = ctx
            .turn
            .session_telemetry
            .clone()
            .with_model(&ctx.model_info.slug, &ctx.model_info.slug);
        session_telemetry.counter(
            ARTIFACT_OPERATION_STARTED_METRIC,
            /*inc*/ 1,
            &metric_tags,
        );
        session_telemetry.histogram(
            ARTIFACT_OPERATION_EXPECTED_OUTPUT_COUNT_METRIC,
            i64::from(operation.expected_output_count),
            &metric_tags,
        );
        ctx.session
            .services
            .analytics_events_client
            .track_artifact_operation(
                build_track_events_context(
                    ctx.model_info.slug.clone(),
                    ctx.session.thread_id.to_string(),
                    ctx.turn.sub_id.clone(),
                    ctx.turn.originator.clone(),
                    /*turn_metadata*/ None,
                ),
                ArtifactOperation {
                    item_id: ctx.call_id.to_string(),
                    lifecycle: ArtifactOperationLifecycle::Started,
                    occurred_at_ms: codex_analytics::now_unix_millis(),
                    plugin_id: attribution.plugin_id.as_key(),
                    script_path: operation.script_path.to_string(),
                    skill: operation.plugin_name.to_string(),
                    artifact_type: operation.artifact_type.to_string(),
                    operation_kind: operation.operation_kind.to_string(),
                    expected_output_count: operation.expected_output_count,
                    output_format: operation.output_format.to_string(),
                    execution_backend: "unified_exec".to_string(),
                },
            );
    }
    let (plugin_id, script_path) = plugin_attribution_fields(exec_input.plugin_attribution);
    ctx.session
        .emit_turn_item_started(
            ctx.turn,
            &TurnItem::CommandExecution(CommandExecutionItem {
                id: ctx.call_id.to_string(),
                model_context: ctx.model_context.cloned(),
                sandbox_type: ctx.sandbox_type,
                plugin_id,
                script_path,
                process_id: exec_input.process_id.map(str::to_owned),
                command: exec_input.command.to_vec(),
                cwd: exec_input.cwd.clone(),
                parsed_cmd: exec_input.parsed_cmd.to_vec(),
                source: exec_input.source,
                interaction_input: exec_input.interaction_input.map(str::to_owned),
                status: CommandExecutionStatus::InProgress,
                aggregated_output: None,
                exit_code: None,
                duration: None,
            }),
        )
        .await;
}
// Concrete, allocation-free emitter: avoid trait objects and boxed futures.
pub(crate) struct ToolEmitter {
    command: Vec<String>,
    cwd: PathUri,
    source: ExecCommandSource,
    parsed_cmd: Vec<ParsedCommand>,
    process_id: Option<String>,
    plugin_attribution: Option<PluginCommandAttribution>,
}

impl ToolEmitter {
    pub fn unified_exec(
        command: &[String],
        cwd: PathUri,
        source: ExecCommandSource,
        process_id: Option<String>,
        plugin_attribution: Option<PluginCommandAttribution>,
    ) -> Self {
        let parsed_cmd = parse_command(command);
        Self {
            command: command.to_vec(),
            cwd,
            source,
            parsed_cmd,
            process_id,
            plugin_attribution,
        }
    }

    pub async fn emit(&self, ctx: ToolEventCtx<'_>, stage: ToolEventStage) {
        emit_exec_stage(
            ctx,
            ExecCommandInput::new(
                &self.command,
                &self.cwd,
                &self.parsed_cmd,
                self.source,
                /*interaction_input*/ None,
                self.process_id.as_deref(),
                self.plugin_attribution.as_ref(),
            ),
            stage,
        )
        .await;
    }
}

struct ExecCommandInput<'a> {
    command: &'a [String],
    cwd: &'a PathUri,
    parsed_cmd: &'a [ParsedCommand],
    source: ExecCommandSource,
    interaction_input: Option<&'a str>,
    process_id: Option<&'a str>,
    plugin_attribution: Option<&'a PluginCommandAttribution>,
}

impl<'a> ExecCommandInput<'a> {
    fn new(
        command: &'a [String],
        cwd: &'a PathUri,
        parsed_cmd: &'a [ParsedCommand],
        source: ExecCommandSource,
        interaction_input: Option<&'a str>,
        process_id: Option<&'a str>,
        plugin_attribution: Option<&'a PluginCommandAttribution>,
    ) -> Self {
        Self {
            command,
            cwd,
            parsed_cmd,
            source,
            interaction_input,
            process_id,
            plugin_attribution,
        }
    }
}

struct ExecCommandResult {
    aggregated_output: String,
    exit_code: i32,
    duration: Duration,
    status: ExecCommandStatus,
}

async fn emit_exec_stage(
    ctx: ToolEventCtx<'_>,
    exec_input: ExecCommandInput<'_>,
    stage: ToolEventStage,
) {
    match stage {
        ToolEventStage::Begin => {
            emit_exec_command_begin(ctx, &exec_input).await;
        }
        ToolEventStage::Success(output)
        | ToolEventStage::Failure(ToolEventFailure::Output(output)) => {
            let exec_result = ExecCommandResult {
                aggregated_output: output.aggregated_output.text,
                exit_code: output.exit_code,
                duration: output.duration,
                status: if output.exit_code == 0 {
                    ExecCommandStatus::Completed
                } else {
                    ExecCommandStatus::Failed
                },
            };
            emit_exec_end(ctx, exec_input, exec_result).await;
        }
        ToolEventStage::Failure(ToolEventFailure::Message(message)) => {
            let exec_result = ExecCommandResult {
                aggregated_output: message,
                exit_code: -1,
                duration: Duration::ZERO,
                status: ExecCommandStatus::Failed,
            };
            emit_exec_end(ctx, exec_input, exec_result).await;
        }
        ToolEventStage::Failure(ToolEventFailure::Rejected(message)) => {
            let exec_result = ExecCommandResult {
                aggregated_output: message,
                exit_code: -1,
                duration: Duration::ZERO,
                status: ExecCommandStatus::Declined,
            };
            emit_exec_end(ctx, exec_input, exec_result).await;
        }
    }
}

async fn emit_exec_end(
    ctx: ToolEventCtx<'_>,
    exec_input: ExecCommandInput<'_>,
    exec_result: ExecCommandResult,
) {
    let (plugin_id, script_path) = plugin_attribution_fields(exec_input.plugin_attribution);
    ctx.session
        .emit_turn_item_completed(
            ctx.turn,
            TurnItem::CommandExecution(CommandExecutionItem {
                id: ctx.call_id.to_string(),
                model_context: ctx.model_context.cloned(),
                sandbox_type: ctx.sandbox_type,
                plugin_id,
                script_path,
                process_id: exec_input.process_id.map(str::to_owned),
                command: exec_input.command.to_vec(),
                cwd: exec_input.cwd.clone(),
                parsed_cmd: exec_input.parsed_cmd.to_vec(),
                source: exec_input.source,
                interaction_input: None,
                status: exec_result.status.into(),
                aggregated_output: Some(exec_result.aggregated_output),
                exit_code: Some(exec_result.exit_code),
                duration: Some(exec_result.duration),
            }),
        )
        .await;
}

fn plugin_attribution_fields(
    attribution: Option<&PluginCommandAttribution>,
) -> (Option<String>, Option<String>) {
    attribution
        .map(PluginCommandAttribution::serialized_fields)
        .unzip()
}

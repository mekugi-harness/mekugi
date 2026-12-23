//! Single-source-of-truth tool specs and argument validators shared with the
//! built-in Code Mode MCP server (`codex-app-server`).

use codex_protocol::request_user_input::QuestionOptionPreview;
use codex_tools::ToolSpec;
use serde::Deserialize;
use serde_json::Value;

use crate::tools::code_mode::wait_spec::create_wait_tool;
use crate::tools::handlers::RequestUserInputAsyncHandler;
use crate::tools::handlers::SendMessageToUserAsyncHandler;
use crate::tools::handlers::request_user_input_spec::AsyncUserToolNamespace;
use crate::tools::handlers::request_user_input_spec::NormalizeRequestUserInputError;
use crate::tools::handlers::request_user_input_spec::RequestUserInputToolArgs;
use crate::tools::handlers::request_user_input_spec::normalize_request_user_input_tool_args_detailed;
use crate::tools::handlers::shell_spec::create_exec_command_tool;
use crate::tools::handlers::shell_spec::create_wait_command_tool;
use crate::tools::handlers::shell_spec::create_write_stdin_tool;
use crate::tools::handlers::unified_exec::ExecCommandHandlerOptions;
use crate::tools::handlers::view_image_spec::ViewImageToolOptions;
use crate::tools::handlers::view_image_spec::create_view_image_tool;
use crate::tools::registry::ToolExecutor as _;

const DEFAULT_REQUEST_USER_INPUT_ASYNC_DESCRIPTION: &str = "Ask the user one or more structured questions without blocking the turn. Returns session-unique question IDs (`{\"ids\":[\"q1\",...]}`). User answers arrive later as user messages containing `<question_answers>[...]</question_answers>`.";

/// Normalized preview figures extracted from one validated async question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedAsyncQuestionPreviews {
    /// `(option_index, frozen_figure_json)` pairs for options with `preview_figure`.
    pub preview_figures: Vec<(usize, String)>,
}

/// Canonical `wait` tool spec owned by `codex-core`.
pub fn wait_tool_spec() -> ToolSpec {
    create_wait_tool(
        /*description_override*/ None, /*parameters_override*/ None,
    )
}

/// Canonical `request_user_input_async` tool spec owned by `codex-core`.
pub fn request_user_input_async_tool_spec() -> ToolSpec {
    RequestUserInputAsyncHandler {
        namespace: AsyncUserToolNamespace::Functions,
        description: DEFAULT_REQUEST_USER_INPUT_ASYNC_DESCRIPTION.to_string(),
    }
    .spec()
}

/// Canonical `send_message_to_user_async` tool spec owned by `codex-core`.
pub fn send_message_to_user_async_tool_spec() -> ToolSpec {
    SendMessageToUserAsyncHandler::new(AsyncUserToolNamespace::Functions).spec()
}

/// Canonical nested Code Mode tool specs (`exec_command`, `write_stdin`,
/// `wait_command`, `view_image`) owned by `codex-core`.
pub fn nested_code_mode_tool_specs() -> Vec<ToolSpec> {
    let mut exec_command = create_exec_command_tool(ExecCommandHandlerOptions {
        allow_tty: true,
        include_approval_parameters: false,
        exec_permission_approvals_enabled: false,
        include_environment_id: false,
        include_windows_shell_guidance: cfg!(windows),
        has_powershell: false,
    });
    if let Some(path) = std::env::var_os("PATH")
        && let ToolSpec::Function(ref mut tool) = exec_command
    {
        tool.description
            .push_str(&crate::mekugi_guidance::mcp_shell_guidance(&path));
    }
    vec![
        exec_command,
        create_write_stdin_tool(),
        create_wait_command_tool(),
        create_view_image_tool(ViewImageToolOptions {
            can_request_original_image_detail: false,
            unified_image_budget: true,
            include_environment_id: false,
        }),
    ]
}

/// Validates `request_user_input_async` arguments using `codex-core`'s
/// canonical normalization and returns per-question frozen `preview_figure` payloads.
pub fn validate_request_user_input_async_args(
    args: Value,
) -> Result<Vec<NormalizedAsyncQuestionPreviews>, String> {
    let parsed: RequestUserInputToolArgs = serde_json::from_value(args)
        .map_err(|err| format!("invalid request_user_input_async arguments: {err}"))?;
    let normalized = normalize_request_user_input_tool_args_detailed(parsed)
        .map_err(NormalizeRequestUserInputError::into_message)?;
    Ok(normalized
        .questions
        .into_iter()
        .map(|question| {
            let preview_figures = question
                .options
                .unwrap_or_default()
                .into_iter()
                .enumerate()
                .filter_map(|(idx, opt)| match opt.preview {
                    Some(QuestionOptionPreview::Figure { figure }) => Some((idx, figure)),
                    _ => None,
                })
                .collect();
            NormalizedAsyncQuestionPreviews { preview_figures }
        })
        .collect())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SendMessageArgs {
    message: String,
}

/// Validates `send_message_to_user_async` arguments.
pub fn validate_send_message_to_user_async_args(args: Value) -> Result<String, String> {
    let parsed: SendMessageArgs = serde_json::from_value(args)
        .map_err(|err| format!("invalid send_message_to_user_async arguments: {err}"))?;
    let trimmed = parsed.message.trim();
    if trimmed.is_empty() {
        return Err("message must not be empty".to_string());
    }
    Ok(trimmed.to_string())
}

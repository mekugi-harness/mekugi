use super::unified_exec::ExecCommandHandlerOptions;
use codex_tools::ToolSpec;
pub(crate) use codex_tools::code_mode_mcp_contract::EXEC_DESCRIPTION;
use codex_tools::code_mode_mcp_contract::ExecCommandSpecOptions;
pub(crate) use codex_tools::code_mode_mcp_contract::create_request_permissions_tool;
pub(crate) use codex_tools::code_mode_mcp_contract::create_wait_command_tool;
pub(crate) use codex_tools::code_mode_mcp_contract::create_write_stdin_tool;
pub(crate) use codex_tools::code_mode_mcp_contract::request_permissions_tool_description;

#[cfg(test)]
use codex_tools::JsonSchema;
#[cfg(test)]
use codex_tools::ResponsesApiTool;
#[cfg(test)]
use codex_tools::code_mode_mcp_contract::create_approval_parameters;
#[cfg(test)]
use codex_tools::code_mode_mcp_contract::permission_profile_schema;
#[cfg(test)]
use codex_tools::code_mode_mcp_contract::windows_shell_guidance;
#[cfg(test)]
use serde_json::json;

pub(crate) fn create_exec_command_tool(options: ExecCommandHandlerOptions) -> ToolSpec {
    codex_tools::code_mode_mcp_contract::create_exec_command_tool(ExecCommandSpecOptions {
        allow_tty: options.allow_tty,
        include_approval_parameters: options.include_approval_parameters,
        exec_permission_approvals_enabled: options.exec_permission_approvals_enabled,
        include_environment_id: options.include_environment_id,
        include_windows_shell_guidance: options.include_windows_shell_guidance,
        has_powershell: options.has_powershell,
    })
}

#[cfg(test)]
#[path = "shell_spec_tests.rs"]
mod tests;

//! Single-source-of-truth tool specs and argument validators shared with the
//! built-in Code Mode MCP server (`codex-app-server`).

use codex_tools::ToolSpec;

use crate::tools::handlers::ExecCommandHandler;
use crate::tools::handlers::WaitCommandHandler;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;

use crate::tools::handlers::view_image_spec::ViewImageToolOptions;
use crate::tools::handlers::view_image_spec::create_view_image_tool;

pub use crate::unified_exec::McpShell;
pub use codex_tools::code_mode_mcp_contract::resolve_cd;
pub use codex_tools::code_mode_mcp_contract::schedule_wakeup_tool_spec;
pub use codex_tools::code_mode_mcp_contract::title_tool_spec;
pub use codex_tools::code_mode_mcp_contract::validate_schedule_wakeup_args;
pub use codex_tools::code_mode_mcp_contract::validate_title_args;
pub use codex_tools::code_mode_mcp_contract::wait_tool_spec;

/// The static bridge advertises native defaults. Each active turn applies
/// its own policy to the same handlers and publishes its effective catalog.
pub fn native_shell_tool_specs() -> [ToolSpec; 2] {
    shell_specs(ExecCommandHandler::default(), /*steering*/ true).map(|(spec, _)| spec)
}

pub fn mcp_shell_tool_specs(helper_guidance: &str) -> [(ToolSpec, bool); 2] {
    shell_specs(
        ExecCommandHandler::standalone(helper_guidance),
        /*steering*/ false,
    )
}

fn shell_specs(exec: ExecCommandHandler, steering: bool) -> [(ToolSpec, bool); 2] {
    [
        (exec.spec(), exec.pauses_cell_deadline()),
        (
            WaitCommandHandler.spec_with_steering(steering),
            WaitCommandHandler.pauses_cell_deadline(),
        ),
    ]
}

pub fn view_image_tool_spec() -> ToolSpec {
    create_view_image_tool(ViewImageToolOptions {
        can_request_original_image_detail: false,
        unified_image_budget: true,
        include_environment_id: false,
    })
}

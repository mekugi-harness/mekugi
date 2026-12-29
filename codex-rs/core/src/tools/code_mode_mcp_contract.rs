//! Single-source-of-truth tool specs and argument validators shared with the
//! built-in Code Mode MCP server (`codex-app-server`).

use codex_tools::ToolSpec;

use crate::tools::handlers::view_image_spec::ViewImageToolOptions;
use crate::tools::handlers::view_image_spec::create_view_image_tool;

pub use codex_tools::code_mode_mcp_contract::resolve_cd;
pub use codex_tools::code_mode_mcp_contract::schedule_wakeup_tool_spec;
pub use codex_tools::code_mode_mcp_contract::title_tool_spec;
pub use codex_tools::code_mode_mcp_contract::validate_schedule_wakeup_args;
pub use codex_tools::code_mode_mcp_contract::validate_title_args;
pub use codex_tools::code_mode_mcp_contract::wait_tool_spec;

/// Tools available inside the built-in MCP server's JavaScript cells.
pub fn nested_code_mode_tool_specs() -> Vec<ToolSpec> {
    let mut specs = codex_tools::code_mode_mcp_contract::nested_code_mode_core_tool_specs(
        std::env::var_os("PATH").as_deref(),
    );
    specs.push(create_view_image_tool(ViewImageToolOptions {
        can_request_original_image_detail: false,
        unified_image_budget: true,
        include_environment_id: false,
    }));
    specs
}

//! First-request guidance and thin MCP tool metadata for Gemini Web.
//!
//! External providers commonly defer MCP tool declarations behind on-demand
//! expansion, so Code Mode instructions, nested tool signatures, shell helper
//! descriptions, and Mekugi base instructions are delivered in the first
//! request rather than inside the MCP `exec`/`wait` descriptions.

use crate::code_mode_mcp_contract::native_shell_tool_specs_with_guidance;
use codex_code_mode::ToolCatalogFormat;
use codex_models_manager::model_info::STRIPPED_BASE_INSTRUCTIONS;
use codex_tools::code_mode_mcp_contract as contract;
use codex_tools::collect_code_mode_tool_definitions;

// Leave room for dispatch, model sampling, serialization and the tailnet.
pub const DEVBOX_MAX_YIELD_MS: u64 = 20_000;

/// Thin MCP description for the Mekugi Devbox `exec` tool.
pub const DEVBOX_EXEC_MCP_DESCRIPTION: &str = "Run shell commands, edit files, inspect git repos, build, test and deploy in the active Mekugi turn. Execute an async JS module in Mekugi Code Mode with the current turn's receipt pragma on line one (wait default 20000 ms, max 20000 ms; output default 10000 tokens).";

/// Thin MCP description for the Mekugi Devbox `wait` tool.
pub const DEVBOX_WAIT_MCP_DESCRIPTION: &str =
    "Resume a shell, build, test or other running JavaScript cell yielded by exec.";

pub const GEMINI_EXEC_GUIDANCE: &str = r#"Gemini returns text. Never dump raw base64 via text(). [figure: ui] is already displayed.
Use $SESSION_TMP for temporary files and directories instead of mktemp -d.
Read and follow applicable instructions and the guides they reference before acting.
Before finishing, ask yourself: if the user said "keep going", what in-scope work or verification remains? Do it now. Wait for checks, inspect results, fix failures within scope and recheck. Report anything you couldn't verify.
If authorized work remains unfinished when stopping (including hitting a per-turn tool-call limit or 0 remaining tool calls, not waiting on the user), do not report blocked or write a final-reply summary; emit only [mekugi:continue] on its own line (optionally preceded by a brief progress line) to continue automatically."#;

pub const GEMINI_CHAT_MODE_GUIDANCE: &str = r#"Chat mode has a tight per-turn tool-call budget.
Batch independent reads, searches, shell commands, and edits into 1-2 `exec` calls using `Promise.all(...)` and chained commands instead of many small sequential calls.
Avoid polling loops with `wait`: each `wait` call spends a tool call from this turn's budget, so prefer `tools.wait_for(...)` inside `exec` or longer `yield_time_ms` (up to 20000) for builds and tests."#;

/// Renders the first-request guidance for a workspace-enabled Gemini Web turn.
pub fn render_first_request_guidance(helper_guidance: &str) -> String {
    render_first_request_guidance_for_mode(helper_guidance, "work")
}

/// Renders the first-request guidance tailored to the Gemini Web conversation mode.
pub fn render_first_request_guidance_for_mode(helper_guidance: &str, mode: &str) -> String {
    let [exec_command, wait_for] = native_shell_tool_specs_with_guidance(helper_guidance);
    let nested = [
        exec_command,
        wait_for,
        contract::default_request_user_input_async_tool_spec(),
        contract::send_message_to_user_async_tool_spec(),
        contract::title_tool_spec(),
    ];
    let definitions =
        collect_code_mode_tool_definitions(&nested, None, ToolCatalogFormat::Structured);
    let exec_docs = contract::build_mcp_exec_tool_description(&definitions, DEVBOX_MAX_YIELD_MS);
    let base = STRIPPED_BASE_INSTRUCTIONS.trim();
    let wait_description = codex_code_mode::build_wait_tool_description();

    let mut rendered = format!(
        "{base}\n\n# Mekugi Devbox\n\nUse the attached Mekugi Devbox `exec` and `wait` tools for workspace operations, shell commands, file edits, inline views, and mid-turn communication.\n\n## `exec`\n\n{DEVBOX_EXEC_MCP_DESCRIPTION}\n\n```ts\nexec(args: {{ code: string; max_output_tokens?: number; yield_time_ms?: number }})\n```\n\n## `wait`\n\n{wait_description}\n\n```ts\nwait(args: {{ cell_id: string; ticket: string; max_output_tokens?: number; terminate?: boolean; yield_time_ms?: number }})\n```\n\n## Inside `exec`\n\n{exec_docs}\n\n{GEMINI_EXEC_GUIDANCE}"
    );
    if mode == "chat" {
        rendered.push_str("\n\n");
        rendered.push_str(GEMINI_CHAT_MODE_GUIDANCE);
    }
    rendered
}

#[cfg(test)]
mod tests {
    use super::GEMINI_CHAT_MODE_GUIDANCE;
    use super::render_first_request_guidance_for_mode;

    #[test]
    fn chat_mode_guidance_appends_batching_rules() {
        let work = render_first_request_guidance_for_mode("", "work");
        let chat = render_first_request_guidance_for_mode("", "chat");
        assert!(!work.contains(GEMINI_CHAT_MODE_GUIDANCE));
        assert!(chat.contains(GEMINI_CHAT_MODE_GUIDANCE));
    }
}

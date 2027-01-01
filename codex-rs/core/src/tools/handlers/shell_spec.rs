//! Project the actual serde contracts onto the permissions of this turn.

use std::sync::LazyLock;

use codex_protocol::models::LegacyReadWriteRoots;
use codex_protocol::models::SandboxPermissions;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolOutputSchema;
use codex_tools::ToolSpec;
use codex_tools::code_mode_mcp_contract::schema;
use codex_tools::code_mode_mcp_contract::typed_parameters;
use codex_tools::code_mode_mcp_contract::typed_tool;
use codex_tools::code_mode_mcp_contract::windows_shell_guidance;
use serde_json::json;

use super::unified_exec::ExecCommandArgs;
use super::unified_exec::ExecCommandHandlerOptions;
use super::unified_exec::WaitForArgs;
use super::unified_exec::WaitForHandler;
use super::unified_exec::preparation::ExecCommandLifetime;
use crate::tools::context::CommandOutput;
use crate::tools::context::CompletedCommand;
use crate::unified_exec::WaitCommandsOutput;

pub(crate) fn create_exec_command_tool(
    options: ExecCommandHandlerOptions,
    lifetime: ExecCommandLifetime,
) -> ToolSpec {
    static BASE: LazyLock<ResponsesApiTool> = LazyLock::new(|| {
        let mut tool = typed_tool::<ExecCommandArgs, CommandOutput>(
            "exec_command",
            "Runs to exit or hands off once. Background completion includes output or a tail and log_path. Use the session ID to wait or reread.",
        );
        // Advertise the supported read/write roots, not internal policy entries.
        if let Some(fields) = tool
            .parameters
            .properties
            .as_mut()
            .and_then(|fields| fields.get_mut("additional_permissions"))
            .and_then(|profile| profile.properties.as_mut())
        {
            fields.insert(
                "file_system".into(),
                typed_parameters::<LegacyReadWriteRoots>(),
            );
        }
        tool
    });
    let mut tool = BASE.clone();
    let one_shot = matches!(lifetime, ExecCommandLifetime::OneShot);
    if one_shot {
        tool.description = "Runs a command to completion and returns its output. The process is terminated on timeout or cancellation and cannot be resumed.".into();
        tool.output_schema = Some(schema::<CompletedCommand>().into());
    }
    let approvals = options.include_approval_parameters;
    tool.parameters.properties.get_or_insert_default().retain(|name, field| {
        match name.as_str() {
            "environment_id" => return options.include_environment_id,
            "tty" => return options.allow_tty && !one_shot,
            "background" => return !one_shot,
            "timeout_ms" if one_shot => {
                field.description = Some("Maximum command runtime. Defaults to 10000 ms.".into());
            }
            "login" if options.has_powershell => {
                field.description = Some("Login-shell startup. In PowerShell, false skips profiles. Keep them enabled for profile-defined commands, even unattended. Omit to inherit.".into());
            }
            "justification" | "prefix_rule" => return approvals,
            "additional_permissions" => return approvals && options.exec_permission_approvals_enabled,
            "sandbox_permissions" if !approvals => return false,
            "sandbox_permissions" if !options.exec_permission_approvals_enabled => {
                let excluded = json!(SandboxPermissions::WithAdditionalPermissions);
                if let Some(variants) = field.one_of.take() {
                    let mut variants = variants.into_vec();
                    variants.retain(|variant| variant.enum_values.as_deref() != Some(std::slice::from_ref(&excluded)));
                    field.one_of = Some(variants.into_boxed_slice());
                }
            }
            _ => {}
        }
        true
    });
    if options.include_windows_shell_guidance {
        tool.description.push_str("\n\n");
        tool.description.push_str(windows_shell_guidance());
    }
    ToolSpec::Function(tool)
}

// Command-only catalogs have no alarm receipts.
static COMMAND_WAIT_RESULT: LazyLock<ToolOutputSchema> = LazyLock::new(|| {
    let mut result = schema::<WaitCommandsOutput>();
    result["properties"]
        .as_object_mut()
        .expect("wait result fields")
        .retain(|name, _| !matches!(name.as_str(), "id" | "at"));
    result.into()
});

pub(crate) fn create_wait_for_tool(handler: WaitForHandler) -> ToolSpec {
    static BASE: LazyLock<ResponsesApiTool> = LazyLock::new(|| {
        typed_tool::<WaitForArgs, WaitCommandsOutput>(
            "wait_for",
            "Wait for all or reread. May wake on nonzero exit, idle, PTY output, steer or 5 min. Rewait on pending IDs. With IDs and a time, wait for all, steer or deadline only.",
        )
    });
    let mut tool = BASE.clone();
    match handler {
        WaitForHandler::Commands => {
            tool.description.push_str(" Times require session_ids.");
            tool.output_schema = Some(COMMAND_WAIT_RESULT.clone());
        }
        WaitForHandler::Both => tool
            .description
            .push_str(" A time without IDs sets an independent one-shot reminder."),
        WaitForHandler::Reminders => {
            tool.description =
                "Wait for a one-shot reminder. Steering interrupts the wait, not the reminder."
                    .into();
            tool.parameters
                .properties
                .get_or_insert_default()
                .retain(|name, _| matches!(name.as_str(), "after" | "at" | "reason"));
        }
    }
    ToolSpec::Function(tool)
}

#[cfg(test)]
#[path = "shell_spec_tests.rs"]
mod tests;

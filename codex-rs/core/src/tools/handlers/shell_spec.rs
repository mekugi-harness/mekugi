use super::unified_exec::ExecCommandHandlerOptions;
use codex_tools::JsonSchema;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolSpec;
use serde_json::Value;
use serde_json::json;
use std::collections::BTreeMap;

pub(crate) const EXEC_DESCRIPTION: &str = "Runs to exit or hands off once. Background completion includes output or a tail and log_path. Use wait_command to synchronize or reread.";

pub(crate) fn create_exec_command_tool(options: ExecCommandHandlerOptions) -> ToolSpec {
    let mut properties = BTreeMap::from([
        (
            "cmd".to_string(),
            JsonSchema::string(Some("Shell command to execute.".to_string())),
        ),
        (
            "workdir".to_string(),
            JsonSchema::string(Some(
                "Working directory for the command. Defaults to the turn cwd."
                    .to_string(),
            )),
        ),
        (
            "tty".to_string(),
            JsonSchema::boolean(Some(
                "True opens an interactive PTY. Send input with write_stdin. Output arrives in batches."
                    .to_string(),
            )),
        ),
        (
            "background".to_string(),
            JsonSchema::boolean(Some("Return a session_id immediately after launch.".to_string())),
        ),
        (
            "timeout_ms".to_string(),
            JsonSchema::number(Some("Hard runtime limit in milliseconds. Expiry terminates the process group.".to_string())),
        ),
        (
            "max_output_tokens".to_string(),
            JsonSchema::number(Some(
                "Output token budget. Defaults to 10000 tokens; larger requests may be capped by policy.".to_string(),
            )),
        ),
    ]);
    properties.insert(
        "shell".to_string(),
        JsonSchema::string(Some(
            "Shell binary to launch. Defaults to the user's default shell.".to_string(),
        )),
    );
    properties.insert(
        "login".to_string(),
        JsonSchema::boolean(Some(
            if options.has_powershell {
                "Login-shell startup. In PowerShell, false skips profiles. Keep them enabled for profile-defined commands, even unattended. Omit to inherit."
            } else {
                "Request login-shell startup. Omit to inherit."
            }
            .to_string(),
        )),
    );
    if options.include_environment_id {
        properties.insert(
            "environment_id".to_string(),
            JsonSchema::string(Some(
                "Environment id from <environment_context>. Omit to use the primary environment."
                    .to_string(),
            )),
        );
    }
    if options.include_approval_parameters {
        properties.extend(create_approval_parameters(
            options.exec_permission_approvals_enabled,
        ));
    }

    ToolSpec::Function(ResponsesApiTool {
        name: "exec_command".to_string(),
        description: if options.include_windows_shell_guidance {
            format!("{EXEC_DESCRIPTION}\n\n{}", windows_shell_guidance())
        } else {
            EXEC_DESCRIPTION.to_string()
        },
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::object(
            properties,
            Some(vec!["cmd".to_string()]),
            Some(false.into()),
        ),
        output_schema: Some(
            unified_exec_output_schema(&["completed", "backgrounded", "interactive"]).into(),
        ),
    })
}

pub fn create_write_stdin_tool() -> ToolSpec {
    let properties = BTreeMap::from([
        (
            "session_id".to_string(),
            JsonSchema::number(Some(
                "Identifier of the running unified exec session.".to_string(),
            )),
        ),
        (
            "chars".to_string(),
            JsonSchema::string(Some(
                "Nonempty input for the terminal.".to_string(),
            )),
        ),
        (
            "max_output_tokens".to_string(),
            JsonSchema::number(Some(
                "Output token budget. Defaults to 10000 tokens; larger requests may be capped by policy.".to_string(),
            )),
        ),
    ]);

    ToolSpec::Function(ResponsesApiTool {
        name: "write_stdin".to_string(),
        description:
            "Writes characters to an existing unified exec session and returns recent output."
                .to_string(),
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::object(
            properties,
            Some(vec!["session_id".to_string(), "chars".to_string()]),
            Some(false.into()),
        ),
        output_schema: Some(unified_exec_output_schema(&["completed", "interactive"]).into()),
    })
}

pub fn create_request_permissions_tool(description: String) -> ToolSpec {
    let properties = BTreeMap::from([
        (
            "reason".to_string(),
            JsonSchema::string(Some(
                "Optional short explanation for why additional permissions are needed.".to_string(),
            )),
        ),
        (
            "environment_id".to_string(),
            JsonSchema::string(Some(
                "Environment id from <environment_context>. Omit to use the primary environment."
                    .to_string(),
            )),
        ),
        ("permissions".to_string(), permission_profile_schema()),
    ]);

    ToolSpec::Function(ResponsesApiTool {
        name: "request_permissions".to_string(),
        description,
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::object(
            properties,
            Some(vec!["permissions".to_string()]),
            Some(false.into()),
        ),
        output_schema: None,
    })
}

pub fn request_permissions_tool_description() -> String {
    "Request additional filesystem or network permissions from the user and wait for the client to grant a subset of the requested permission profile. Use environment_id to target a specific attached environment; omit it to use the primary environment. Relative filesystem paths resolve against the selected environment cwd. Granted permissions apply automatically to later shell-like commands in the current turn, or for the rest of the session if the client approves them at session scope."
        .to_string()
}

pub(crate) fn create_wait_command_tool() -> ToolSpec {
    let mut completed = unified_exec_output_schema(&["completed"]);
    if let Some(required) = completed["required"].as_array_mut() {
        required.push(json!("session_id"));
    }
    ToolSpec::Function(ResponsesApiTool {
        name: "wait_command".into(),
        description: "Wait for any/all or reread results. May wake early on idle, PTY output or steer, or after 5 min. Commands keep running. Rewait only on pending IDs.".into(),
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::object(
            BTreeMap::from([
                ("session_ids".into(), JsonSchema::array(JsonSchema::number(None), Some("Distinct shell session IDs.".into()))),
                ("wait_mode".into(), JsonSchema::string_enum(vec![json!("any"), json!("all")], Some("Default any.".into()))),
                ("max_output_tokens".into(), JsonSchema::number(Some("Combined completed output budget.".into()))),
            ]),
            Some(vec!["session_ids".into()]),
            Some(false.into()),
        ),
        output_schema: Some(json!({
            "type": "object",
            "properties": {
                "wake_reason": {"type": "string", "enum": ["completed", "wait_elapsed", "output_idle", "interactive_output", "steered"]},
                "waited_ms": {"type": "number"},
                "results": {"type":"array", "items": {"oneOf": [completed, {
                    "type": "object",
                    "properties": {
                        "session_id": {"type":"number"},
                        "event_call_id": {"type":"string"},
                        "status": {"type":"string", "enum":["completed"]},
                        "result_blocked": {"type":"boolean", "enum":[true]}
                    },
                    "required": ["session_id", "event_call_id", "status", "result_blocked"],
                    "additionalProperties": false
                }]}},
                "pending": {"type":"array", "items": {
                    "type":"object",
                    "properties": {
                        "session_id": {"type": "number"},
                        "status": {"type": "string", "enum": ["running", "interactive", "finalizing"]},
                        "elapsed_ms": {"type": "number"},
                        "idle_ms": {"type": "number"},
                        "output_tail": {"type": "string"},
                        "log_path": {"type": "string"}
                    },
                    "required": ["session_id", "status", "elapsed_ms", "idle_ms"],
                    "additionalProperties": false
                }}
            },
            "required": ["wake_reason", "waited_ms", "results", "pending"]
        }).into()),
    })
}

fn unified_exec_output_schema(statuses: &[&str]) -> Value {
    let mut schema = json!({
        "type": "object",
        "properties": {
            "status": {"type": "string", "enum": statuses},
            "total_lines": {"type": "number"},
            "log_error": {"type": "string"},
            "log_path": {"type": "string", "description": "Full log for rg/mcat."},
            "termination_reason": {"type": "string", "enum": ["timeout", "cancelled", "failed"]},
            "chunk_id": {"type": "string"},
            "event_call_id": {"type": "string", "description": "Run ID for mekugi:run/<id>."},
            "wall_time_seconds": {"type": "number"},
            "exit_code": {"type": "number"},
            "session_id": {"type": "number", "description": "Session ID for wait_command/write_stdin."},
            "original_token_count": {"type": "number"},
            "output": {"type": "string"},
            "returned_token_count": {"type": "number"},
            "truncated": {"type": "boolean"}
        },
        "required": [
            "status", "wall_time_seconds", "output", "truncated",
            "original_token_count", "returned_token_count"
        ],
        "additionalProperties": false
    });
    if statuses.contains(&"backgrounded") {
        schema["properties"]["handoff_reason"] = json!({
            "type": "string", "enum": ["requested", "foreground_wait_elapsed"]
        });
    }
    schema
}

fn create_approval_parameters(
    exec_permission_approvals_enabled: bool,
) -> BTreeMap<String, JsonSchema> {
    let mut sandbox_permission_values = vec![json!("use_default")];
    if exec_permission_approvals_enabled {
        sandbox_permission_values.push(json!("with_additional_permissions"));
    }
    sandbox_permission_values.push(json!("require_escalated"));
    let sandbox_permissions_description = if exec_permission_approvals_enabled {
        "Approval override. Defaults to `use_default`; use `with_additional_permissions` with `additional_permissions`, or `require_escalated` to request approval."
    } else {
        "Approval override. Defaults to `use_default`; use `require_escalated` only to explicitly request approval."
    };

    let mut properties = BTreeMap::from([
        (
            "sandbox_permissions".to_string(),
            JsonSchema::string_enum(
                sandbox_permission_values,
                Some(sandbox_permissions_description.to_string()),
            ),
        ),
        (
            "justification".to_string(),
            JsonSchema::string(Some(
                "User-facing approval question for `require_escalated`; omit otherwise.".to_string(),
            )),
        ),
        (
            "prefix_rule".to_string(),
            JsonSchema::array(JsonSchema::string(/*description*/ None), Some(
                    r#"Reusable approval prefix for `cmd`, only with `sandbox_permissions: "require_escalated"`; for example ["git", "pull"]."#.to_string(),
                )),
        ),
    ]);

    if exec_permission_approvals_enabled {
        let mut additional_permissions = permission_profile_schema();
        additional_permissions.description = Some(
            "Sandboxed filesystem or network access for this command; only with `sandbox_permissions: \"with_additional_permissions\"`."
                .into(),
        );
        properties.insert("additional_permissions".to_string(), additional_permissions);
    }

    properties
}

fn permission_profile_schema() -> JsonSchema {
    let mut schema = JsonSchema::object(
        BTreeMap::from([
            ("network".to_string(), network_permissions_schema()),
            ("file_system".to_string(), file_system_permissions_schema()),
        ]),
        /*required*/ None,
        Some(false.into()),
    );
    schema.description = Some("Filesystem or network access request.".into());
    schema
}

fn network_permissions_schema() -> JsonSchema {
    let mut schema = JsonSchema::object(
        BTreeMap::from([(
            "enabled".to_string(),
            JsonSchema::boolean(Some(
                "True requests network access; false or omitted requests none.".to_string(),
            )),
        )]),
        /*required*/ None,
        Some(false.into()),
    );
    schema.description = Some("Network access request.".into());
    schema
}

fn file_system_permissions_schema() -> JsonSchema {
    let mut schema = JsonSchema::object(
        BTreeMap::from([
            (
                "read".to_string(),
                JsonSchema::array(
                    JsonSchema::string(/*description*/ None),
                    Some(
                        "Absolute paths to grant read access; omit when none are needed."
                            .to_string(),
                    ),
                ),
            ),
            (
                "write".to_string(),
                JsonSchema::array(
                    JsonSchema::string(/*description*/ None),
                    Some(
                        "Absolute paths to grant write access; omit when none are needed."
                            .to_string(),
                    ),
                ),
            ),
        ]),
        /*required*/ None,
        Some(false.into()),
    );
    schema.description = Some("Filesystem access request.".into());
    schema
}

fn windows_shell_guidance() -> &'static str {
    r#"Windows safety rules:
- Do not compose destructive filesystem commands across shells. Do not enumerate paths in PowerShell and then pass them to `cmd /c`, batch builtins, or another shell for deletion or moving. Use one shell end-to-end, prefer native PowerShell cmdlets such as `Remove-Item` / `Move-Item` with `-LiteralPath`, and avoid string-built shell commands for file operations.
- Before any recursive delete or move on Windows, verify the resolved absolute target paths stay within the intended workspace or explicitly named target directory. Never issue a recursive delete or move against a computed path if the final target has not been checked.
- When using `Start-Process` to launch a background helper or service, pass `-WindowStyle Hidden` unless the user explicitly asked for a visible interactive window. Use visible windows only for interactive tools the user needs to see or control."#
}

#[cfg(test)]
#[path = "shell_spec_tests.rs"]
mod tests;

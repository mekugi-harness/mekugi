//! Single-source-of-truth Code Mode and MCP tool specs, shell guidance, and
//! argument validators shared by `codex-core`, `codex-app-server`, and
//! external Mekugi MCP servers.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::Path;
use std::path::PathBuf;

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;
use codex_code_mode::DeferredToolDiscovery;
use codex_code_mode::ImageDetailVisibility;
use codex_code_mode::PUBLIC_TOOL_NAME;
use codex_code_mode::REQUEST_USER_INPUT_ASYNC_TOOL_NAME;
use codex_code_mode::SEND_MESSAGE_TO_USER_ASYNC_TOOL_NAME;
use codex_code_mode::ToolCatalogFormat;
use codex_code_mode::ToolDefinition as CodeModeToolDefinition;
use codex_code_mode::WAIT_TOOL_NAME;
use codex_code_mode::build_exec_tool_description_and_definitions;
use codex_code_mode::build_wait_tool_description;
use codex_prompts::ResolvedModelMessages;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;

use crate::JsonSchema;
use crate::ResponsesApiTool;
use crate::ToolSpec;
use crate::parse_catalog_tool_parameters;

pub const EXEC_DESCRIPTION: &str = "Runs to exit or hands off once. Background completion includes output or a tail and log_path. Use wait_command to synchronize or reread.";

pub const SHELL_HELPERS: &[(&str, &str)] = &[
    (
        "mfinspect",
        "`mfinspect [--json] PATH ...`: outline source as `START-END KIND NAME` before reading ranges (per-file output/errors).",
    ),
    (
        "mcat",
        "`mcat [--number] [-n N] [--tail] PATH [START:END ...] ...`: read UTF-8 files or inclusive line ranges (e.g. `mcat src/main.rs 100:150`; batch up to 16; `-n N` caps rows; `--tail` reads last N, default 10).",
    ),
    (
        "msymbol",
        "`msymbol [--workspace ROOT] (def|refs) PATH [LINE] SYMBOL [N] ...`: resolve defs/refs (`LINE` for locals/ambiguous, `N` for occurrence; batchable; Rust analysis is offline and may be incomplete).",
    ),
    (
        "mrun",
        "`mrun (-n N|--max-tokens N) [--head|--tail] [--] CMD [ARG...]`: keep a bounded foreground window (default tail; discarded output is unrecoverable; use native waits for background/interactive).",
    ),
    (
        "mchanges",
        "`mchanges` (retained edits, not Git; tracked shell edits get IDs on exit): `--list`, `ID[..ID] ... [PATH ...]` (composed diff; `--summary` statuses, `--history` attempts; handoffs need explicit IDs/same-agent ranges), `revert|apply ID ...` (preserves unrelated edits, reports conflicts).",
    ),
];

#[derive(Clone, Copy, Debug)]
pub struct ExecCommandSpecOptions {
    pub allow_tty: bool,
    pub include_approval_parameters: bool,
    pub exec_permission_approvals_enabled: bool,
    pub include_environment_id: bool,
    pub include_windows_shell_guidance: bool,
    pub has_powershell: bool,
}

impl Default for ExecCommandSpecOptions {
    fn default() -> Self {
        Self {
            allow_tty: false,
            include_approval_parameters: true,
            exec_permission_approvals_enabled: false,
            include_environment_id: false,
            include_windows_shell_guidance: false,
            has_powershell: false,
        }
    }
}

pub fn create_exec_command_tool(options: ExecCommandSpecOptions) -> ToolSpec {
    let mut properties = BTreeMap::from([
        (
            "cmd".to_string(),
            JsonSchema::string(Some("Shell command to execute.".to_string())),
        ),
        (
            "workdir".to_string(),
            JsonSchema::string(Some(
                "Working directory for the command. Defaults to the turn cwd.".to_string(),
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
            JsonSchema::boolean(Some(
                "Return a session_id immediately after launch.".to_string(),
            )),
        ),
        (
            "timeout_ms".to_string(),
            JsonSchema::number(Some(
                "Hard runtime limit in milliseconds. Expiry terminates the process group."
                    .to_string(),
            )),
        ),
        (
            "max_output_tokens".to_string(),
            JsonSchema::number(Some(
                "Output token budget. Defaults to 10000 tokens; larger requests may be capped by policy."
                    .to_string(),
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
            JsonSchema::string(Some("Nonempty input for the terminal.".to_string())),
        ),
        (
            "max_output_tokens".to_string(),
            JsonSchema::number(Some(
                "Output token budget. Defaults to 10000 tokens; larger requests may be capped by policy."
                    .to_string(),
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

pub fn create_wait_command_tool() -> ToolSpec {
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

pub fn create_wait_tool(
    description_override: Option<&str>,
    parameters_override: Option<&str>,
) -> ToolSpec {
    let properties = BTreeMap::from([
        (
            "cell_id".to_string(),
            JsonSchema::string(Some("Identifier of the running exec cell.".to_string())),
        ),
        (
            "yield_time_ms".to_string(),
            JsonSchema::number(Some(
                "Wait before yielding more output. Defaults to 10000 ms.".to_string(),
            )),
        ),
        (
            "max_tokens".to_string(),
            JsonSchema::number(Some(
                "Output token budget for this wait call. Defaults to 10000 tokens.".to_string(),
            )),
        ),
        (
            "terminate".to_string(),
            JsonSchema::boolean(Some(
                "True stops the running exec cell; false or omitted waits for output.".to_string(),
            )),
        ),
    ]);

    ToolSpec::Function(ResponsesApiTool {
        name: WAIT_TOOL_NAME.to_string(),
        description: description_override.map(str::to_owned).unwrap_or_else(|| {
            format!(
                "Waits on a yielded `{PUBLIC_TOOL_NAME}` cell and returns new output or completion.\n{}",
                build_wait_tool_description().trim()
            )
        }),
        strict: false,
        parameters: parameters_override
            .and_then(|parameters| match parse_catalog_tool_parameters(parameters) {
                Ok(parameters) => Some(parameters),
                Err(reason) => {
                    tracing::warn!(
                        tool = WAIT_TOOL_NAME,
                        reason,
                        "Invalid catalog tool parameters; using bundled parameters"
                    );
                    None
                }
            })
            .unwrap_or_else(|| {
                JsonSchema::object(
                    properties,
                    Some(vec!["cell_id".to_string()]),
                    Some(false.into()),
                )
            }),
        output_schema: None,
        defer_loading: None,
    })
}

pub fn wait_tool_spec() -> ToolSpec {
    create_wait_tool(None, None)
}

pub fn schedule_wakeup_tool_spec() -> ToolSpec {
    ToolSpec::Function(ResponsesApiTool {
        name: "schedule_wakeup".to_string(),
        description: r#"For a user-requested future check, schedule one wake-up instead of sleeping or polling. Use after: "5m" or at: an RFC 3339 timestamp with offset. Resumes this thread when idle, even after restart."#.to_string(),
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::object(
            BTreeMap::from([
                ("after".into(), JsonSchema::string(Some("Delay: e.g. 30s, 5m, 24h, 2d.".into()))),
                ("at".into(), JsonSchema::string(Some("RFC 3339 timestamp with offset.".into()))),
                ("reason".into(), JsonSchema::string(Some("Reminder label, 1–512 bytes.".into()))),
            ]),
            None,
            Some(false.into()),
        ),
        output_schema: Some(
            json!({
                "type":"object", "properties":{"id":{"type":"string"}, "at":{"type":"string"}},
                "required":["id","at"],"additionalProperties":false
            })
            .into(),
        ),
    })
}

pub fn switch_project_tool_spec() -> ToolSpec {
    ToolSpec::Function(ResponsesApiTool {
        name: "switch_project".into(),
        description: "Move this thread to another project from the next step, including resume. Call alone before any recorded workspace edit, after shells and cells finish. For one command use workdir.".into(),
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::object(
            BTreeMap::from([("cwd".into(), JsonSchema::string(Some("Absolute directory.".into())))]),
            Some(vec!["cwd".into()]),
            Some(false.into()),
        ),
        output_schema: None,
    })
}

pub fn question_parameters() -> JsonSchema {
    let mut preview_figure = JsonSchema::object(BTreeMap::new(), None, Some(true.into()));
    preview_figure.description = Some(
        "Leaf figure instead of preview. Call text(figure.help()) first. Use the same example per option."
            .into(),
    );

    let option = JsonSchema::object(
        BTreeMap::from([
            (
                "label".into(),
                JsonSchema::string(Some("Short user-facing label.".into())),
            ),
            (
                "description".into(),
                JsonSchema::string(Some("Impact or tradeoff of this choice.".into())),
            ),
            (
                "preview".into(),
                JsonSchema::string(Some(
                    "Picker text or Markdown. Show the same example per option.".into(),
                )),
            ),
            ("preview_figure".into(), preview_figure),
            (
                "recommended".into(),
                JsonSchema::boolean(Some(
                    "At most one per question. Preselects in place for user confirmation.".into(),
                )),
            ),
        ]),
        Some(vec!["label".into()]),
        Some(false.into()),
    );
    let mut options = JsonSchema::array(
        option,
        Some("Omit for free text. The picker adds Other.".into()),
    );
    options.min_items = Some(1);
    let question = JsonSchema::object(
        BTreeMap::from([
            (
                "question".into(),
                JsonSchema::string(Some("Complete question shown to the user.".into())),
            ),
            (
                "header".into(),
                JsonSchema::string(Some("Optional short UI heading.".into())),
            ),
            ("options".into(), options),
        ]),
        Some(vec!["question".into()]),
        Some(false.into()),
    );
    let mut questions = JsonSchema::array(
        question,
        Some("Returns one session-unique ID per question.".into()),
    );
    questions.min_items = Some(1);
    JsonSchema::object(
        BTreeMap::from([("questions".into(), questions)]),
        Some(vec!["questions".into()]),
        Some(false.into()),
    )
}

pub fn request_user_input_async_tool_spec(description: String) -> ToolSpec {
    ToolSpec::Function(ResponsesApiTool {
        name: REQUEST_USER_INPUT_ASYNC_TOOL_NAME.into(),
        description,
        strict: false,
        defer_loading: None,
        parameters: question_parameters(),
        output_schema: Some(
            json!({
                "type":"object","properties":{"ids":{"type":"array","items":{"type":"string"}}},
                "required":["ids"],"additionalProperties":false
            })
            .into(),
        ),
    })
}

pub fn default_request_user_input_async_tool_spec() -> ToolSpec {
    request_user_input_async_tool_spec(
        ResolvedModelMessages::bundled()
            .request_user_input_async_description()
            .into_owned(),
    )
}

pub fn send_message_to_user_async_tool_spec() -> ToolSpec {
    let properties = BTreeMap::from([("message".to_string(), JsonSchema::string(None))]);
    ToolSpec::Function(ResponsesApiTool {
        name: SEND_MESSAGE_TO_USER_ASYNC_TOOL_NAME.to_string(),
        description: "Message the user mid-turn.".to_string(),
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::object(
            properties,
            Some(vec!["message".to_string()]),
            Some(false.into()),
        ),
        output_schema: Some(
            json!({
                "type":"object","properties":{"accepted":{"type":"boolean"}},
                "required":["accepted"],"additionalProperties":false
            })
            .into(),
        ),
    })
}

pub fn mcp_shell_guidance(path: &OsStr) -> String {
    let directories: Vec<_> = std::env::split_paths(path)
        .filter(|directory| directory.is_absolute())
        .collect();
    let available: Vec<_> = SHELL_HELPERS
        .iter()
        .filter(|(name, _)| *name != "mchanges")
        .filter(|(name, _)| {
            directories
                .iter()
                .any(|directory| executable(&directory.join(name)))
        })
        .collect();
    if available.is_empty() {
        return String::new();
    }

    let mut description = String::from(
        "\n\n### Session shell helpers\n\nShell commands on `PATH` (ordinary pipes work; options are per-command; run `<cmd> --help` for usage).",
    );
    for (_, summary) in available {
        let _ = write!(description, "\n- {summary}");
    }
    if cfg!(target_os = "macos") {
        description.push_str(
            "\n- On macOS, set `shell` to `bash` unless the task requires another shell.",
        );
    }
    description
}

/// Core nested tools available inside Code Mode MCP JavaScript cells
/// (without `view_image`).
pub fn nested_code_mode_core_tool_specs(path: Option<&OsStr>) -> Vec<ToolSpec> {
    let mut exec_command = create_exec_command_tool(ExecCommandSpecOptions {
        allow_tty: true,
        include_approval_parameters: false,
        exec_permission_approvals_enabled: false,
        include_environment_id: false,
        include_windows_shell_guidance: cfg!(windows),
        has_powershell: false,
    });
    if let Some(path) = path
        && let ToolSpec::Function(ref mut tool) = exec_command
    {
        tool.description.push_str(&mcp_shell_guidance(path));
    }
    vec![
        default_request_user_input_async_tool_spec(),
        send_message_to_user_async_tool_spec(),
        exec_command,
        create_write_stdin_tool(),
        create_wait_command_tool(),
    ]
}

/// Renders the canonical Mekugi Code Mode `exec` description for the given
/// nested tool definitions.
pub fn build_mcp_exec_tool_description(
    enabled_tools: &[CodeModeToolDefinition],
    default_exec_yield_time_ms: u64,
) -> String {
    let (description, _) = build_exec_tool_description_and_definitions(
        enabled_tools,
        &[],
        &BTreeMap::new(),
        default_exec_yield_time_ms,
        /*code_mode_only*/ true,
        ImageDetailVisibility::Hidden,
        DeferredToolDiscovery::Catalog,
        /*incremental_exec_enabled*/ false,
        ToolCatalogFormat::Structured,
        /*messages*/ None,
    );
    description
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleWakeupArgs {
    after: Option<String>,
    at: Option<DateTime<Utc>>,
    reason: Option<String>,
}

/// Validates `schedule_wakeup` arguments using the same rules as `ScheduleWakeup`.
pub fn validate_schedule_wakeup_args(
    args: Value,
) -> Result<(DateTime<Utc>, Option<String>), String> {
    let parsed: ScheduleWakeupArgs = serde_json::from_value(args)
        .map_err(|err| format!("invalid schedule_wakeup arguments: {err}"))?;
    if parsed
        .reason
        .as_ref()
        .is_some_and(|s| s.trim().is_empty() || s.len() > 512)
    {
        return Err("reason must be 1-512 bytes of nonblank text".to_string());
    }
    let now = Utc::now();
    let due = match (parsed.after.as_deref(), parsed.at) {
        (None, Some(at)) => at,
        (Some(delay), None) => {
            let invalid = "use a positive integer followed by s, m, h or d";
            let unit = match delay.as_bytes().last() {
                Some(b's') => 1,
                Some(b'm') => 60,
                Some(b'h') => 3600,
                Some(b'd') => 86400,
                _ => return Err(invalid.to_string()),
            };
            let amount = delay[..delay.len() - 1]
                .parse::<i64>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| invalid.to_string())?;
            amount
                .checked_mul(unit)
                .and_then(TimeDelta::try_seconds)
                .and_then(|delta| now.checked_add_signed(delta))
                .ok_or_else(|| invalid.to_string())?
        }
        _ => return Err("provide exactly one of after or at".to_string()),
    };
    if due.timestamp_millis() <= now.timestamp_millis() {
        return Err("wake-up must be in the future".to_string());
    }
    Ok((due, parsed.reason))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SwitchProjectArgs {
    cwd: String,
}

/// Validates `switch_project` arguments and canonicalizes the target directory.
pub fn validate_switch_project_args(args: Value) -> Result<PathBuf, String> {
    let parsed: SwitchProjectArgs = serde_json::from_value(args)
        .map_err(|err| format!("invalid switch_project arguments: {err}"))?;
    let trimmed = parsed.cwd.trim();
    let candidate = PathBuf::from(trimmed);
    if !candidate.is_absolute() {
        return Err("Expected an absolute project directory.".to_string());
    }
    let canonical = std::fs::canonicalize(&candidate)
        .map_err(|err| format!("Expected an existing project directory: {err}"))?;
    if !canonical.is_dir() || canonical.to_str().is_none() {
        return Err("Expected a project directory.".to_string());
    }
    Ok(canonical)
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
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

#[doc(hidden)]
pub fn create_approval_parameters(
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
            JsonSchema::array(
                JsonSchema::string(None),
                Some(
                    r#"Reusable approval prefix for `cmd`, only with `sandbox_permissions: "require_escalated"`; for example ["git", "pull"]."#
                        .to_string(),
                ),
            ),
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

#[doc(hidden)]
pub fn permission_profile_schema() -> JsonSchema {
    let mut schema = JsonSchema::object(
        BTreeMap::from([
            ("network".to_string(), network_permissions_schema()),
            ("file_system".to_string(), file_system_permissions_schema()),
        ]),
        None,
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
        None,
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
                    JsonSchema::string(None),
                    Some(
                        "Absolute paths to grant read access; omit when none are needed."
                            .to_string(),
                    ),
                ),
            ),
            (
                "write".to_string(),
                JsonSchema::array(
                    JsonSchema::string(None),
                    Some(
                        "Absolute paths to grant write access; omit when none are needed."
                            .to_string(),
                    ),
                ),
            ),
        ]),
        None,
        Some(false.into()),
    );
    schema.description = Some("Filesystem access request.".into());
    schema
}

#[doc(hidden)]
pub fn windows_shell_guidance() -> &'static str {
    r#"Windows safety rules:
- Do not compose destructive filesystem commands across shells. Do not enumerate paths in PowerShell and then pass them to `cmd /c`, batch builtins, or another shell for deletion or moving. Use one shell end-to-end, prefer native PowerShell cmdlets such as `Remove-Item` / `Move-Item` with `-LiteralPath`, and avoid string-built shell commands for file operations.
- Before any recursive delete or move on Windows, verify the resolved absolute target paths stay within the intended workspace or explicitly named target directory. Never issue a recursive delete or move against a computed path if the final target has not been checked.
- When using `Start-Process` to launch a background helper or service, pass `-WindowStyle Hidden` unless the user explicitly asked for a visible interactive window. Use visible windows only for interactive tools the user needs to see or control."#
}

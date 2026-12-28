use super::*;
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;

#[test]
fn exec_command_tool_matches_expected_spec() {
    let tool = create_exec_command_tool(ExecCommandHandlerOptions {
        include_windows_shell_guidance: cfg!(windows),
        has_powershell: crate::shell::default_user_shell().shell_type
            == crate::shell::ShellType::PowerShell,
        ..Default::default()
    });

    let ToolSpec::Function(tool) = tool else {
        panic!("expected a function tool")
    };
    assert_eq!(tool.name, "exec_command");
    assert_eq!((tool.strict, tool.defer_loading), (false, None));
    assert_eq!(
        tool.description.contains(windows_shell_guidance()),
        cfg!(windows)
    );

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
            "shell".to_string(),
            JsonSchema::string(Some(
                    "Shell binary to launch. Defaults to the user's default shell.".to_string(),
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
        (
            "login".to_string(),
            JsonSchema::boolean(Some(
                    if crate::shell::default_user_shell().shell_type == crate::shell::ShellType::PowerShell {
                        "Login-shell startup. In PowerShell, false skips profiles. Keep them enabled for profile-defined commands, even unattended. Omit to inherit."
                    } else {
                        "Request login-shell startup. Omit to inherit."
                    }.to_string(),
                )),
        ),
    ]);
    properties.extend(create_approval_parameters(
        /*exec_permission_approvals_enabled*/ false,
    ));

    assert_eq!(
        tool.parameters,
        JsonSchema::object(
            properties,
            Some(vec!["cmd".to_string()]),
            Some(false.into())
        )
    );
    let output = tool
        .output_schema
        .expect("command output schema")
        .into_value();
    assert_eq!(
        output["required"],
        json!([
            "status",
            "wall_time_seconds",
            "output",
            "truncated",
            "original_token_count",
            "returned_token_count"
        ])
    );
    assert_eq!(
        output["properties"]["status"]["enum"],
        json!(["completed", "backgrounded", "interactive"])
    );
    assert_eq!(
        output["properties"]["handoff_reason"]["enum"],
        json!(["requested", "foreground_wait_elapsed"])
    );
}

#[test]
fn login_description_follows_the_reported_shell() {
    for (has_powershell, expected) in [
        (false, "Request login-shell startup. Omit to inherit."),
        (
            true,
            "Login-shell startup. In PowerShell, false skips profiles. Keep them enabled for profile-defined commands, even unattended. Omit to inherit.",
        ),
    ] {
        let ToolSpec::Function(tool) = create_exec_command_tool(ExecCommandHandlerOptions {
            has_powershell,
            ..Default::default()
        }) else {
            panic!("expected a function tool")
        };
        let schema = serde_json::to_value(tool.parameters).unwrap();
        assert_eq!(schema["properties"]["login"]["description"], expected);
    }
}

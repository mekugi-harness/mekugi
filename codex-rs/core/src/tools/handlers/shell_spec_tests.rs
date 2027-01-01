use super::*;
use codex_code_mode::ToolCatalogFormat;
use codex_tools::collect_code_mode_tool_definitions;
use core_test_support::validate_tool_schema;
use pretty_assertions::assert_eq;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn check_inputs<T: DeserializeOwned>(schema: &Value, cases: &[(Value, bool)]) {
    for (input, valid) in cases {
        assert_eq!(T::deserialize(input).is_ok(), *valid, "serde: {input}");
        assert_eq!(
            validate_tool_schema(schema, input).is_ok(),
            *valid,
            "published schema: {input} in {schema}"
        );
    }
}

#[test]
fn shell_inputs_match_the_handler_and_the_published_catalog() {
    let specs = crate::code_mode_mcp_contract::native_shell_tool_specs();
    let tools = collect_code_mode_tool_definitions(&specs, None, ToolCatalogFormat::Structured);
    assert_eq!(
        tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["exec_command", "wait_for"]
    );
    let exec = &tools[0];
    assert_eq!(
        exec.description.contains(windows_shell_guidance()),
        cfg!(windows)
    );
    check_inputs::<ExecCommandArgs>(
        exec.input_schema.as_ref().unwrap(),
        &[
            (json!({"cmd":"true"}), true),
            (
                json!({"cmd":"echo", "tty":true, "background":true, "login":false, "workdir":"tmp",
            "timeout_ms":1, "max_output_tokens":0, "shell":"bash",
            "sandbox_permissions":"require_escalated", "justification":"Continue?", "prefix_rule":["echo"]}),
                true,
            ),
            (
                json!({"cmd":"echo","sandbox_permissions":"use_default"}),
                true,
            ),
            (json!({"argv":["true"]}), false),
            (json!({"cmd":"false","timeout_ms":-1}), false),
            (json!({"cmd":"false","tty":"true"}), false),
            (json!({"cmd":"false","max_output_tokens":1.5}), false),
            (json!({"cmd":"false","yield_time_ms":1}), false),
        ],
    );
    let wait = tools[1].input_schema.as_ref().unwrap();
    check_inputs::<WaitForArgs>(
        wait,
        &[
            (json!({}), true),
            (json!({"session_ids":[1]}), true),
            (json!({"session_ids":[1,2],"max_output_tokens":0}), true),
            (json!({"session_ids":[1],"wait_mode":"all"}), false),
            (json!({"session_ids":[1.5]}), false),
            (json!({"session_id":1}), false),
            (json!({"session_ids":[1],"yield_time_ms":5}), false),
        ],
    );
    assert!(validate_tool_schema(wait, &json!({"session_ids":[]})).is_err());
}

#[test]
fn native_wait_schema_matches_command_and_reminder_calls() {
    let ToolSpec::Function(wait) = create_wait_for_tool(WaitForHandler::Both) else {
        panic!("expected native wait")
    };
    check_inputs::<WaitForArgs>(
        &json!(wait.parameters),
        &[
            (json!({}), true),
            (json!({"after":"1d","reason":"I'll check writes."}), true),
            (json!({"session_ids":[1],"at":"2027-01-01T12:00:00Z"}), true),
            (
                json!({"session_ids":[1],"after":"5m","max_output_tokens":12}),
                true,
            ),
            (json!({"recurring":true}), false),
            (json!({"session_ids":"1"}), false),
        ],
    );
}

#[test]
fn shell_catalog_respects_the_admitted_environment_and_policy() {
    let build = |options, lifetime| {
        let ToolSpec::Function(tool) = create_exec_command_tool(options, lifetime) else {
            panic!("expected a function tool")
        };
        json!(tool.parameters)
    };
    let default = build(
        ExecCommandHandlerOptions::default(),
        ExecCommandLifetime::Interactive,
    );
    let extra = json!({
        "cmd":"cat", "sandbox_permissions":"with_additional_permissions",
        "additional_permissions":{"file_system":{"read":[std::env::temp_dir()]}, "network":{"enabled":true}},
        "environment_id":"other"
    });
    assert!(
        validate_tool_schema(
            &default,
            &json!({"cmd":"ls","sandbox_permissions":"with_additional_permissions"})
        )
        .is_err()
    );
    assert!(validate_tool_schema(&default, &json!({"cmd":"ls","environment_id":"other"})).is_err());
    assert!(validate_tool_schema(&default, &json!({"cmd":"ls","tty":true})).is_err());
    let expanded = build(
        ExecCommandHandlerOptions {
            exec_permission_approvals_enabled: true,
            include_environment_id: true,
            ..Default::default()
        },
        ExecCommandLifetime::Interactive,
    );
    check_inputs::<ExecCommandArgs>(&expanded, &[(extra, true)]);
    let restricted = build(
        ExecCommandHandlerOptions {
            allow_tty: true,
            include_approval_parameters: false,
            ..Default::default()
        },
        ExecCommandLifetime::OneShot,
    );
    validate_tool_schema(&restricted, &json!({"cmd":"true","timeout_ms":100})).unwrap();
    for input in [
        json!({"cmd":"true","tty":true}),
        json!({"cmd":"true","background":true}),
        json!({"cmd":"true","sandbox_permissions":"require_escalated"}),
        json!({"cmd":"true","justification":"why"}),
    ] {
        assert!(
            validate_tool_schema(&restricted, &input).is_err(),
            "{input}"
        );
    }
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
        let ToolSpec::Function(tool) = create_exec_command_tool(
            ExecCommandHandlerOptions {
                has_powershell,
                ..Default::default()
            },
            ExecCommandLifetime::Interactive,
        ) else {
            panic!("expected a function tool")
        };
        let schema = serde_json::to_value(tool.parameters).unwrap();
        assert_eq!(schema["properties"]["login"]["description"], expected);
    }
}

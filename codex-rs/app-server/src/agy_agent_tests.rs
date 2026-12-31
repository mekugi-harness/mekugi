//! The committed agent doubles as the first-request golden for ACP.
use codex_app_server::agy_code_mode_mcp_catalog;
use codex_code_mode::acp_exec_description;
use codex_code_mode::render_json_schema_to_typescript;
use codex_models_manager::model_info::STRIPPED_BASE_INSTRUCTIONS;
use codex_tools::code_mode_mcp_contract::mcp_shell_helpers;
use pretty_assertions::assert_eq;
use std::path::Path;

fn render_agent(template: &str) -> String {
    // No build-host PATH, clock, or project facts in the shared agent.
    let (tools, mut nested) = agy_code_mode_mcp_catalog();
    // agy offloads MCP image blocks to disk. Its own reader shows the pixels.
    let image = codex_core::code_mode_mcp_contract::view_image_tool_spec();
    nested.retain(|tool| tool.name != image.name());
    let mcp_tools = tools
        .iter()
        .map(|tool| {
            let name = tool["name"].as_str().unwrap();
            let description = tool["description"].as_str().unwrap();
            let args = render_json_schema_to_typescript(&tool["inputSchema"]);
            format!("## `{name}`\n\n{description}\n\n```ts\n{name}(args: {args})\n```")
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let helpers = mcp_shell_helpers()
        .map(|(_, doc)| format!("- {doc}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (base, output) = STRIPPED_BASE_INSTRUCTIONS
        .split_once("# Output\n")
        .expect("shared output guidance");
    let interaction = base
        .lines()
        .find(|line| line.starts_with("- Use `send_message_to_user_async`"))
        .expect("shared mid-turn guidance");
    let mut rendered = String::new();
    for line in template.lines() {
        let section = match line {
            "{{ interaction }}" => interaction,
            "{{ mcp_tools }}" => &mcp_tools,
            "{{ code_mode }}" => &acp_exec_description(&nested),
            "{{ shell_helpers }}" => &helpers,
            "{{ output }}" => output.trim(),
            "{{ follow_up_actions }}" => codex_core::FOLLOW_UP_ACTIONS,
            "{{ environment_context }}" => line,
            _ if line.starts_with("{{") => panic!("unknown agy template slot {line}"),
            _ => line,
        };
        rendered.push_str(section);
        rendered.push('\n');
    }
    assert!(rendered.ends_with("\n{{ environment_context }}\n"));
    for tool in &nested {
        let signature = tool.signature.as_deref().expect("structured ACP catalog");
        assert_eq!(rendered.matches(signature).count(), 1, "{}", tool.name);
    }
    rendered
}

#[test]
fn agy_agent_matches_mcp_catalog() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../internal/acpbridge");
    let template = std::fs::read_to_string(dir.join("mekugi_agent.md.tmpl")).unwrap();
    let expected = render_agent(&template);
    let file = dir.join("mekugi_agent.md");
    if std::env::var_os("MEKUGI_WRITE_AGY_AGENT").as_deref() == Some("1".as_ref()) {
        std::fs::write(&file, &expected).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        expected,
        "run just write-agy-agent"
    );
}

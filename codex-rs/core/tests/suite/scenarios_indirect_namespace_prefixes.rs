//! Catalog function and namespace prefixes follow the current model without changing dispatch.

use super::super::code_mode::custom_tool_output_last_non_empty_text;
use super::super::rmcp_client::remote_aware_environment_id;
use super::super::rmcp_client::remote_aware_stdio_server_bin;
use codex_features::Feature;
use codex_protocol::openai_models::ToolMode;
use codex_protocol::protocol::Op;
use codex_protocol::protocol::ThreadSettingsOverrides;
use core_test_support::context_snapshot;
use core_test_support::context_snapshot::ContextSnapshotOptions;
use core_test_support::responses;
use core_test_support::skip_if_no_network;
use core_test_support::skip_if_wine_exec;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_mcp_server;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use std::collections::HashMap;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_namespace_prefixes_follow_the_selected_model() -> anyhow::Result<()> {
    skip_if_wine_exec!(
        Ok(()),
        "requires a Windows test_stdio_server in the Wine-exec environment"
    );
    skip_if_no_network!(Ok(()));
    let requests_per_turn = 2;
    let server = responses::start_mock_server().await;
    let command = remote_aware_stdio_server_bin()?;
    let environment_id = remote_aware_environment_id();
    let mut builder = test_codex().with_config(move |config| {
        super::configure_scenario_catalog(config);
        config
            .features
            .enable(Feature::MultiAgentV2)
            .expect("enable MAv2");
        config.multi_agent_v2.root_agent_usage_hint_text = Some("Coordinate sub-agents.".into());
        config
            .mcp_servers
            .set(HashMap::from([(
                "reports.one".to_string(),
                serde_json::from_value(json!({
                    "command": command,
                    "environment_id": environment_id,
                    "cwd": config.cwd,
                    "env": {"MCP_TEST_SERVER_INSTRUCTIONS": "Reports."},
                    "enabled_tools": ["echo"],
                    "default_tools_approval_mode": "approve",
                }))
                .expect("MCP fixture config"),
            )]))
            .expect("MCP fixture allowed");
    });
    for (slug, prefixes, mcp_prefix) in [
        (
            "prefixes-cleared",
            json!({"functions": "", "collaboration": ""}),
            "",
        ),
        ("gpt-5.5", json!({}), "Reports context."),
    ] {
        builder = builder.with_model_info_override(slug, move |model| {
            model.tool_mode = Some(ToolMode::CodeModeOnly);
            model.model_messages.as_mut().expect("model messages").tools = Some(
                serde_json::from_value(json!({
                    "functions_namespace_functions_description_prefixes": if slug == "gpt-5.5" {
                        json!({"exec": "Exec guidance.", "view_image": "Image guidance.",
                            "list_agents": "Wrong namespace.", "echo": "Wrong namespace."})
                    } else { json!({}) },
                    "indirect_description_prefixes": {
                        "namespaces": prefixes,
                        "builtin_tool_namespaces": if slug == "gpt-5.5" {
                            json!({"functions": "Functions context.", "collaboration": "Agents context.",
                                "mcp__reports_one": "Built-ins only."})
                        } else { json!({}) },
                        "mcp_servers": {"reports.one": mcp_prefix},
                    },
                }))
                .expect("sparse catalog tool messages"),
            );
        });
    }
    let test = builder.build_with_auto_env(&server).await?;
    wait_for_mcp_server(&test.codex, "reports.one").await?;
    let script = r#"
const descriptions = ["view_image", "collaboration__list_agents", "mcp__reports_one__echo"]
  .map(name => ALL_TOOLS.find(t => t.name === name).description);
const report = await tools.mcp__reports_one__echo({message: "ping"});
const agents = await tools.collaboration__list_agents({});
text({descriptions, echo: report.structuredContent.echo, agent: agents.agents[0].agent_name});
"#;
    let mock = responses::mount_sse_sequence(
        &server,
        [("run", "done"), ("run-cleared", "done-cleared")]
            .into_iter()
            .flat_map(|(run, done)| {
                [
                    responses::sse(vec![
                        responses::ev_custom_tool_call(run, "exec", script),
                        responses::ev_completed(run),
                    ]),
                    responses::sse(vec![
                        responses::ev_assistant_message(done, "Done."),
                        responses::ev_completed(done),
                    ]),
                ]
            })
            .collect(),
    )
    .await;
    test.submit_turn("Find echo, call it, and list the agents.")
        .await?;
    test.codex
        .submit(Op::ThreadSettings {
            thread_settings: ThreadSettingsOverrides {
                model: Some("prefixes-cleared".to_string()),
                ..Default::default()
            },
            reply: None,
        })
        .await?;
    test.submit_text_turn("Find echo again, call it, and list the agents.")
        .await?;
    let requests = mock.requests();
    assert_eq!(requests.len(), requests_per_turn * 2);
    let prefixes = ["Functions context.", "Reports context."];
    let direct_specs = [0, requests_per_turn].map(|index| {
        let mut tools = requests[index].body_json()["tools"]
            .as_array()
            .expect("tools")
            .clone();
        let exec = tools.remove(
            tools
                .iter()
                .position(|tool| tool["name"] == "exec")
                .expect("exec"),
        );
        let description = exec["description"].as_str().expect("description");
        assert_eq!(description.starts_with("Exec guidance.\n\n"), index == 0);
        assert_eq!(
            description.matches("Functions context.").count(),
            usize::from(index == 0)
        );
        assert!(!description.contains("Reports context."));
        assert!(
            prefixes
                .iter()
                .all(|prefix| !json!(tools).to_string().contains(*prefix))
        );
        if index == 0 {
            for tool in &mut tools {
                if tool["name"] == "view_image" {
                    tool["description"] = json!(
                        tool["description"]
                            .as_str()
                            .expect("tool description")
                            .strip_prefix("Image guidance.\n\n")
                            .expect("function prefix")
                    );
                }
            }
        }
        tools
    });
    assert_eq!(direct_specs[0], direct_specs[1]);
    let mut outputs = Vec::new();
    for (index, call_id) in [
        (requests_per_turn - 1, "run"),
        (requests_per_turn * 2 - 1, "run-cleared"),
    ] {
        let output: Value = serde_json::from_str(
            &custom_tool_output_last_non_empty_text(&requests[index], call_id)
                .expect("exec JSON output"),
        )?;
        assert_eq!(
            (&output["echo"], &output["agent"]),
            (&json!("ECHOING: ping"), &json!("/root")),
        );
        outputs.push(output);
    }
    let mut expected = outputs[1].clone();
    expected["descriptions"][0] = json!(format!(
        "Image guidance.\n\n{}",
        expected["descriptions"][0]
            .as_str()
            .expect("tool description")
    ));
    expected["descriptions"][2] = json!(format!(
        "Reports context.\n\n{}",
        expected["descriptions"][2]
            .as_str()
            .expect("MCP tool description")
    ));
    assert_eq!(outputs[0], expected);
    insta::assert_snapshot!(
        "catalog_indirect_namespace_prefixes",
        context_snapshot::format_request_history_snapshot(
            "Function prefixes annotate individual tools. Built-in namespace prefixes annotate headers. MCP guidance also appears in flat entries. A model switch clears both without changing dispatch.",
            &requests,
            &ContextSnapshotOptions::default()
                .rewrite_known_segments()
                .include_request_settings(),
        )
    );
    Ok(())
}

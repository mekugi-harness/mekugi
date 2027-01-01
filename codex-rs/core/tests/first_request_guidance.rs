//! Snapshot of the first native model request's guidance and tool descriptions.
//!
//! Its own test target keeps `just test-native` from compiling the whole `all` suite.

#![allow(clippy::expect_used)]

use anyhow::Result;
use codex_core::config::Constrained;
#[cfg(unix)]
use codex_exec_server::CODEX_ARG0_EXEC_HELPER_ARG1;
use codex_exec_server::CODEX_FS_HELPER_ARG1;
use codex_model_provider_info::built_in_model_providers;
use codex_models_manager::bundled_models_response;
use codex_protocol::config_types::ApprovalsReviewer;
use codex_protocol::models::PermissionProfile;
use codex_protocol::openai_models::ReasoningEffort;
use codex_protocol::protocol::AskForApproval;
use codex_test_binary_support::TestBinaryDispatchGuard;
use codex_test_binary_support::TestBinaryDispatchMode;
use codex_test_binary_support::configure_test_binary_dispatch;
use core_test_support::responses;
use core_test_support::responses::mount_sse_sequence;
use core_test_support::responses::sse_completed;
use core_test_support::responses::start_mock_server;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::executor_path_uri;
use core_test_support::test_codex::test_codex;
use ctor::ctor;
use pretty_assertions::assert_eq;
use regex_lite::Regex;
use serde_json::Value;
use std::path::Path;

const MACOS_SHELL_HINT: &str =
    "- On macOS, set `shell` to `bash` unless the task requires another shell.";
const PRIOR_PROACTIVE_REVOKE_PREFIX: &str =
    "Any earlier instruction enabling proactive multi-agent delegation no longer applies.";
const STALE_NON_OPENAI_PHRASES: &[&str] = &[
    "# Escalation Requests",
    "While commands are running inside the sandbox",
    "Filesystem sandboxing defines",
    "Per-command sandbox override",
    "analysis channel",
    "final channel",
    "to=/root",
    PRIOR_PROACTIVE_REVOKE_PREFIX,
];

// Lets the test binary dispatch native execution helpers when re-executed, as in the `all` suite.
#[ctor]
pub static CODEX_ALIASES_TEMP_DIR: Option<TestBinaryDispatchGuard> = {
    configure_test_binary_dispatch("codex-core-tests", |_, argv1| {
        #[cfg(unix)]
        if argv1 == Some(CODEX_ARG0_EXEC_HELPER_ARG1) {
            return TestBinaryDispatchMode::DispatchArg0Only;
        }
        if argv1 == Some(CODEX_FS_HELPER_ARG1) {
            return TestBinaryDispatchMode::DispatchArg0Only;
        }
        TestBinaryDispatchMode::InstallAliases
    })
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_request_guidance_snapshot() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = start_mock_server().await;
    let mock = mount_sse_sequence(&server, vec![sse_completed("first-response")]).await;
    let helpers = tempfile::tempdir()?;
    for name in ["mfinspect", "mcat", "msymbol", "mrun"] {
        let path = helpers.path().join(name);
        #[cfg(unix)]
        codex_utils_cargo_bin::write_executable(&path, "")?;
        #[cfg(not(unix))]
        std::fs::write(path, "")?;
    }
    let helper_path = helpers.path().display().to_string();
    let model_catalog = bundled_models_response()?;
    let test = test_codex()
        .with_model("gpt-6.2-sol")
        .with_config(move |config| {
            config.model_catalog = Some(model_catalog);
            config
                .permissions
                .shell_environment_policy
                .r#set
                .insert("PATH".to_string(), helper_path);
        })
        .build(&server)
        .await?;
    test.submit_turn("Inspect the available tools.").await?;

    let request = mock.single_request();
    assert_collaboration_namespace(&request, /*expected*/ true);
    let mut snapshot = request.instructions_text();
    let catalogs = request.inputs_of_type("additional_tools");
    for name in ["exec", "wait"] {
        let mut tool = catalogs
            .iter()
            .find_map(|item| responses::namespace_child_tool(item, "functions", name))
            .cloned()
            .unwrap_or_else(|| panic!("missing functions.{name}"));
        let description = tool
            .as_object_mut()
            .expect("tool definition")
            .remove("description")
            .expect("tool description");
        snapshot.push_str(&format!(
            "\n\n# functions.{name}\n{}\n\n{}",
            description.as_str().expect("tool description text"),
            serde_json::to_string_pretty(&tool)?,
        ));
    }
    let initial_multi_agent_modes: Vec<_> = request
        .message_input_texts("developer")
        .into_iter()
        .filter(|text| text.contains("<multi_agent_mode>"))
        .collect();
    assert_eq!(initial_multi_agent_modes.len(), 1);
    assert!(
        !initial_multi_agent_modes[0].contains(PRIOR_PROACTIVE_REVOKE_PREFIX),
        "initial non-ultra <multi_agent_mode> must not revoke a prior proactive mode: {}",
        initial_multi_agent_modes[0]
    );
    assert_eq!(
        snapshot.lines().any(|line| line == MACOS_SHELL_HINT),
        cfg!(target_os = "macos")
    );
    let snapshot = snapshot
        .lines()
        .filter(|line| *line != MACOS_SHELL_HINT)
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!("first_request_guidance", snapshot);
    Ok(())
}

fn assert_collaboration_namespace(request: &responses::ResponsesRequest, expected: bool) {
    let mut count = 0;
    for item in request.inputs_of_type("message") {
        let kinds = &item["internal_chat_message_metadata_passthrough"]["content_item_kinds"];
        for (index, content) in item["content"]
            .as_array()
            .expect("message content")
            .iter()
            .enumerate()
        {
            let text = content["text"].as_str().unwrap_or_default();
            let namespace = text.starts_with("<tools>");
            assert_eq!(
                kinds[index] == "tools.deferred_namespaces",
                namespace,
                "{text}"
            );
            if namespace {
                assert_eq!(item["role"], "developer");
                assert!(
                    text.lines()
                        .any(|line| line.starts_with("- collaboration:")),
                    "{text}"
                );
                count += 1;
            }
        }
    }
    assert_eq!(count, usize::from(expected));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_request_without_deferred_tools_omits_namespace() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = start_mock_server().await;
    let mock = mount_sse_sequence(&server, vec![sse_completed("first-response")]).await;
    let test = test_codex()
        .with_model("gpt-6.2-sol")
        .with_config(|config| config.multi_agent_v2.disable_native_tools = true)
        .build(&server)
        .await?;
    test.submit_turn("Inspect the available tools.").await?;
    assert_collaboration_namespace(&mock.single_request(), /*expected*/ false);
    Ok(())
}

async fn capture_non_openai_first_request(
    approval_policy: AskForApproval,
    approvals_reviewer: ApprovalsReviewer,
    developer_instructions: Option<&str>,
    approved_rules: Option<&str>,
) -> Result<String> {
    let server = start_mock_server().await;
    let mock = mount_sse_sequence(&server, vec![sse_completed("first-response")]).await;
    let helpers = tempfile::tempdir()?;
    for name in ["mfinspect", "mcat", "msymbol", "mrun", "mchanges"] {
        let path = helpers.path().join(name);
        #[cfg(unix)]
        codex_utils_cargo_bin::write_executable(&path, "")?;
        #[cfg(not(unix))]
        std::fs::write(path, "")?;
    }
    let helper_path = helpers.path().display().to_string();
    let developer_instructions = developer_instructions.map(str::to_owned);
    let approved_rules = approved_rules.map(str::to_owned);
    let mut provider = built_in_model_providers(/*openai_base_url*/ None)["openai"].clone();
    provider.name = "custom-3p".to_string();
    provider.base_url = Some(format!("{}/v1", server.uri()));
    provider.requires_openai_auth = false;
    provider.supports_websockets = false;

    let test = test_codex()
        .with_model("gemini-4-neon-task")
        .with_pre_build_hook(move |codex_home| {
            if let Some(rules) = approved_rules {
                let rules_dir = codex_home.join("rules");
                std::fs::create_dir_all(&rules_dir).expect("create rules dir");
                std::fs::write(rules_dir.join("approved.rules"), rules).expect("write rules");
            }
        })
        .with_workspace_setup(|cwd, fs| async move {
            fs.write_file(
                &executor_path_uri(cwd.join("AGENTS.md"))?,
                b"Fixture project instructions.\n".to_vec(),
                Default::default(),
                /*sandbox*/ None,
            )
            .await?;
            Ok(())
        })
        .with_config(move |config| {
            config.model_provider_id = provider.name.clone();
            config.model_provider = provider;
            config.model_catalog = None;
            config.model_reasoning_effort = Some(ReasoningEffort::High);
            config.workspace_roots = vec![config.cwd.clone()];
            config.permissions.approval_policy = Constrained::allow_any(approval_policy);
            config.approvals_reviewer = approvals_reviewer;
            config
                .permissions
                .set_permission_profile(PermissionProfile::Disabled)
                .expect("danger-full-access permission profile should be allowed");
            config.developer_instructions = developer_instructions;
            config
                .permissions
                .shell_environment_policy
                .r#set
                .insert("PATH".to_string(), helper_path);
        })
        .build(&server)
        .await?;
    test.submit_text_turn("Inspect the available tools.")
        .await?;

    let request = mock.single_request();
    let rendered = render_untruncated_first_request(
        &request,
        test.cwd_path(),
        test.codex_home_path(),
        helpers.path(),
    )?;
    for phrase in STALE_NON_OPENAI_PHRASES {
        assert!(
            !rendered.contains(phrase),
            "non-OpenAI first request contains stale phrase {phrase:?}"
        );
    }
    Ok(rendered)
}

fn render_untruncated_first_request(
    request: &responses::ResponsesRequest,
    cwd: &Path,
    codex_home: &Path,
    helper_dir: &Path,
) -> Result<String> {
    let mut body = request.body_json();
    let tools = body
        .as_object_mut()
        .expect("request body object")
        .remove("tools")
        .unwrap_or(Value::Array(Vec::new()));
    let input = body
        .as_object_mut()
        .expect("request body object")
        .remove("input")
        .unwrap_or(Value::Array(Vec::new()));
    let settings = body.as_object_mut().expect("request body object");
    settings.remove("client_metadata");
    if settings.contains_key("prompt_cache_key") {
        settings.insert(
            "prompt_cache_key".to_string(),
            Value::String("<PROMPT_CACHE_KEY>".to_string()),
        );
    }
    body.sort_all_objects();

    let mut out = String::from("# settings\n");
    out.push_str(&serde_json::to_string_pretty(&body)?);

    out.push_str("\n\n# tools");
    for (index, mut tool) in tools
        .as_array()
        .expect("tools array")
        .iter()
        .cloned()
        .enumerate()
    {
        let tool_type = tool
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let name = tool
            .get("name")
            .or_else(|| tool.get("function").and_then(|f| f.get("name")))
            .and_then(Value::as_str)
            .map(|name| format!("/{name}"))
            .unwrap_or_default();
        let description = tool
            .as_object_mut()
            .and_then(|obj| obj.remove("description"))
            .and_then(|value| value.as_str().map(str::to_owned));
        tool.sort_all_objects();
        out.push_str(&format!("\n\n## tools[{index}]: {tool_type}{name}"));
        if let Some(description) = description {
            out.push('\n');
            out.push_str(&description);
        }
        out.push_str("\n\n");
        out.push_str(&serde_json::to_string_pretty(&tool)?);
    }

    out.push_str("\n\n# input");
    for (index, item) in input.as_array().expect("input array").iter().enumerate() {
        let item_type = item
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let role = item
            .get("role")
            .and_then(Value::as_str)
            .map(|role| format!(" role={role}"))
            .unwrap_or_default();
        out.push_str(&format!("\n\n## input[{index}]: {item_type}{role}"));
        if let Some(parts) = item.get("content").and_then(Value::as_array) {
            for (part_index, part) in parts.iter().enumerate() {
                let part_type = part
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                out.push_str(&format!("\n\n### content[{part_index}] ({part_type})\n"));
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    out.push_str(text);
                } else {
                    let mut part = part.clone();
                    part.sort_all_objects();
                    out.push_str(&serde_json::to_string_pretty(&part)?);
                }
            }
        } else {
            let mut item = item.clone();
            item.sort_all_objects();
            out.push('\n');
            out.push_str(&serde_json::to_string_pretty(&item)?);
        }
    }

    assert_eq!(
        out.lines().any(|line| line == MACOS_SHELL_HINT),
        cfg!(target_os = "macos")
    );
    let normalized = normalize_snapshot_text(&out, cwd, codex_home, helper_dir);
    Ok(normalized
        .lines()
        .filter(|line| *line != MACOS_SHELL_HINT)
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n"))
}

fn normalize_snapshot_text(text: &str, cwd: &Path, codex_home: &Path, helper_dir: &Path) -> String {
    let mut text = text.replace("\r\n", "\n");
    let env_facts = Regex::new(
        r"(?s)\n  <environment_facts>\n.*?  </environment_facts>\n</environment_context>",
    )
    .expect("environment_facts regex");
    text = env_facts
        .replace_all(&text, "\n</environment_context>")
        .into_owned();
    let host_tags =
        Regex::new(r"(<(shell|shell_version|current_date|current_date_utc|timezone)>)[^<]*")
            .expect("host tag regex");
    text = host_tags
        .replace_all(&text, |captures: &regex_lite::Captures<'_>| {
            let label = match &captures[2] {
                "shell" => "HOST_SHELL",
                "shell_version" => "HOST_SHELL_VERSION",
                "current_date" | "current_date_utc" => "CURRENT_DATE",
                "timezone" => "HOST_TIMEZONE",
                _ => unreachable!(),
            };
            format!("{}<{label}>", &captures[1])
        })
        .into_owned();

    let mut path_replacements = Vec::new();
    for (path, label) in [
        (cwd, "<CWD>"),
        (codex_home, "<CODEX_HOME>"),
        (helper_dir, "<HELPERS_DIR>"),
    ] {
        let raw = path.to_string_lossy().into_owned();
        path_replacements.push((raw, label));
        if let Ok(canonical) = path.canonicalize() {
            let canonical = canonical.to_string_lossy().into_owned();
            if !path_replacements
                .iter()
                .any(|(existing, _)| existing == &canonical)
            {
                path_replacements.push((canonical, label));
            }
        }
    }
    path_replacements.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
    for (path, label) in path_replacements {
        text = text.replace(&path, label);
    }

    let uuid = Regex::new(
        r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b",
    )
    .expect("uuid regex");
    let mut seen_uuids: Vec<String> = Vec::new();
    uuid.replace_all(&text, |captures: &regex_lite::Captures<'_>| {
        let id = captures[0].to_ascii_lowercase();
        let index = if let Some(pos) = seen_uuids.iter().position(|known| known == &id) {
            pos + 1
        } else {
            seen_uuids.push(id);
            seen_uuids.len()
        };
        format!("<UUID {index}>")
    })
    .into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_openai_first_request_yolo_snapshot() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let snapshot = capture_non_openai_first_request(
        AskForApproval::Never,
        ApprovalsReviewer::AutoReview,
        Some("Profile developer note."),
        /*approved_rules*/ None,
    )
    .await?;
    assert!(
        !snapshot.contains("`approvals_reviewer` is `auto_review`"),
        "yolo first request must omit auto_review approval instructions"
    );
    insta::assert_snapshot!("non_openai_first_request_yolo", snapshot);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_openai_first_request_on_request_auto_review_snapshot() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let snapshot = capture_non_openai_first_request(
        AskForApproval::OnRequest,
        ApprovalsReviewer::AutoReview,
        /*developer_instructions*/ None,
        Some(r#"prefix_rule(pattern=["rtk", "scripts/test.sh"], decision="allow")"#),
    )
    .await?;
    assert!(
        snapshot.contains(
            "Approval policy is `on-request`: commands run directly on the host without an OS sandbox"
        ),
        "on-request first request must include host-only approval policy"
    );
    assert!(
        snapshot.contains("## Approved command prefixes")
            && snapshot.contains(r#"["rtk", "scripts/test.sh"]"#),
        "on-request first request must include approved command prefixes"
    );
    assert!(
        snapshot.contains(
            "`approvals_reviewer` is `auto_review`: Commands and actions requiring approval"
        ),
        "on-request auto_review first request must include updated auto-review guidance"
    );
    assert!(
        !snapshot.contains("Sandbox escalations with require_escalated"),
        "on-request auto_review first request must omit stale sandbox escalation text"
    );
    insta::assert_snapshot!("non_openai_first_request_on_request_auto_review", snapshot);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gpt_6_3_astra_first_request_uses_stripped_instructions() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = start_mock_server().await;
    let mock = mount_sse_sequence(&server, vec![sse_completed("first-response")]).await;
    let model_catalog = bundled_models_response()?;
    let messages = model_catalog
        .models
        .iter()
        .find(|model| model.slug == "gpt-6.3-astra")
        .and_then(|model| model.model_messages.clone())
        .expect("bundled Astra guidance");
    let test = test_codex()
        .with_model("gpt-6.3-astra")
        .with_config(move |config| {
            config.model_catalog = Some(model_catalog);
            config.model_reasoning_effort = Some(ReasoningEffort::Persistent);
        })
        .build(&server)
        .await?;
    test.submit_text_turn("Inspect the available tools.")
        .await?;

    let request = mock.single_request();
    let developer = request.message_input_texts("developer").join("\n");
    assert!(developer.contains(&messages.persistent_instructions.unwrap()));
    assert!(developer.contains(&messages.persistent_turn_budget.unwrap().instructions));
    let instructions = request.instructions_text();
    assert_eq!(
        instructions,
        codex_models_manager::model_info::STRIPPED_BASE_INSTRUCTIONS
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_openai_first_request_stripped_mode_uses_stripped_instructions() -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = start_mock_server().await;
    let mock = mount_sse_sequence(&server, vec![sse_completed("first-response")]).await;
    let mut provider = built_in_model_providers(/*openai_base_url*/ None)["openai"].clone();
    provider.name = "custom-3p".to_string();
    provider.base_url = Some(format!("{}/v1", server.uri()));
    provider.requires_openai_auth = false;
    provider.supports_websockets = false;
    let test = test_codex()
        .with_model("gemini-4-neon-task")
        .with_config(move |config| {
            config.model_provider_id = provider.name.clone();
            config.model_provider = provider;
            config.model_catalog = None;
            config.instructions_mode = codex_protocol::config_types::InstructionsMode::Stripped;
        })
        .build(&server)
        .await?;
    test.submit_text_turn("Inspect the available tools.")
        .await?;

    let body = mock.single_request().body_json();
    let rendered = serde_json::to_string(&body)?;
    assert!(
        rendered.contains("# Workspace and `AGENTS.md`"),
        "stripped non-OpenAI request should include stripped base instructions"
    );
    assert!(
        !rendered.contains("materially different designs"),
        "stripped non-OpenAI request should omit full prompt.md prose"
    );
    Ok(())
}

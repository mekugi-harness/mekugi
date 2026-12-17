//! Snapshot of the first native model request's guidance and tool descriptions.
//!
//! Its own test target keeps `just test-native` from compiling the whole `all` suite.

#![allow(clippy::expect_used)]

use anyhow::Result;
use codex_context_fragments::set_annotated_content;
use codex_context_fragments::to_annotated_content;
#[cfg(unix)]
use codex_exec_server::CODEX_ARG0_EXEC_HELPER_ARG1;
use codex_exec_server::CODEX_FS_HELPER_ARG1;
use codex_history::RolloutItem;
use codex_models_manager::bundled_models_response;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ResponseItem;
use codex_test_binary_support::TestBinaryDispatchGuard;
use codex_test_binary_support::TestBinaryDispatchMode;
use codex_test_binary_support::configure_test_binary_dispatch;
use core_test_support::responses;
use core_test_support::responses::mount_sse_sequence;
use core_test_support::responses::sse_completed;
use core_test_support::responses::start_mock_server;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::test_codex;
use ctor::ctor;
use pretty_assertions::assert_eq;
use test_case::test_case;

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
    let macos_hint = "- On macOS, set `shell` to `bash` unless the task requires another shell.";
    assert_eq!(
        snapshot.lines().any(|line| line == macos_hint),
        cfg!(target_os = "macos")
    );
    let snapshot = snapshot
        .lines()
        .filter(|line| *line != macos_hint)
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!("first_request_guidance", snapshot);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[test_case(false, false; "before authoring")]
#[test_case(true, false; "before authoring checkpoint")]
#[test_case(true, true; "before resolved path")]
async fn cold_resume_recovers_transcript_authoring_once(
    had_guide: bool,
    retained_old_path: bool,
) -> Result<()> {
    skip_if_no_network!(Ok(()));
    const GUIDE: &str = "## Mekugi transcript authoring (Main)";
    let server = start_mock_server().await;
    let before = mount_sse_sequence(&server, vec![sse_completed("before")]).await;
    let original = test_codex().build(&server).await?;
    original.submit_turn("Before upgrading").await?;
    assert!(
        before
            .single_request()
            .message_input_texts("developer")
            .iter()
            .any(|text| text.starts_with(GUIDE))
    );
    let rollout = original.codex.rollout_path().expect("saved turn");
    original.codex.shutdown_and_wait().await?;

    // Keep a real completed turn, then replay the earlier on-disk cases:
    // no section, a guide without a checkpoint, or a guide with an old path.
    let mut removed_checkpoint = false;
    let mut removed_guide = false;
    let mut old_rollout = Vec::new();
    for record in std::fs::read_to_string(&rollout)?.lines() {
        let mut line = codex_rollout::parse_rollout_line(record)?;
        if !retained_old_path && let RolloutItem::WorldState(world_state) = &mut line.item {
            removed_checkpoint |= world_state.state.remove("transcript_authoring").is_some();
        }
        if (!had_guide || retained_old_path)
            && let RolloutItem::ResponseItem(envelope) = &mut line.item
            && matches!(&envelope.item, ResponseItem::Message { role, .. } if role == "developer")
            && let Some(mut parts) = to_annotated_content(&mut envelope.item)
        {
            let old_len = parts.len();
            if retained_old_path {
                for part in &mut parts {
                    if let ContentItem::InputText { text } = part.content_mut()
                        && text.starts_with(GUIDE)
                    {
                        *text = format!(
                            "{GUIDE}\nUse ${{XDG_STATE_HOME:-$HOME/.local/state}}/agent-work/codex-$CODEX_SESSION_ID.json."
                        );
                    }
                }
            } else {
                parts.retain(|part| {
                    !matches!(part.content(), ContentItem::InputText { text } if text.starts_with(GUIDE))
                });
            }
            removed_guide |= parts.len() != old_len;
            if parts.is_empty() {
                continue;
            }
            set_annotated_content(&mut envelope.item, parts).expect("developer message");
        }
        old_rollout.push(serde_json::to_string(&line)?);
    }
    assert_eq!(removed_checkpoint, !retained_old_path);
    assert_eq!(removed_guide, !had_guide);
    std::fs::write(&rollout, format!("{}\n", old_rollout.join("\n")))?;

    let after =
        mount_sse_sequence(&server, vec![sse_completed("after"), sse_completed("next")]).await;
    let resumed = test_codex()
        .resume(&server, original.home.clone(), rollout)
        .await?;
    resumed.submit_turn("First turn after upgrading").await?;
    resumed.submit_turn("Next ordinary turn").await?;
    assert_eq!(after.requests().len(), 2);
    for request in after.requests() {
        let developer = request.message_input_texts("developer");
        let guides = developer
            .iter()
            .filter(|text| text.starts_with(GUIDE))
            .collect::<Vec<_>>();
        assert_eq!(guides.len(), 1);
        assert!(guides[0].contains("resolved task ledger path"));
    }
    Ok(())
}

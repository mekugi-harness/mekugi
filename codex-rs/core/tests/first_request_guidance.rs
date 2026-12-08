//! Snapshot of the first native model request's guidance and tool descriptions.
//!
//! Its own test target keeps `just test-native` from compiling the whole `all` suite.

#![allow(clippy::expect_used)]

use anyhow::Result;
#[cfg(unix)]
use codex_exec_server::CODEX_ARG0_EXEC_HELPER_ARG1;
use codex_exec_server::CODEX_FS_HELPER_ARG1;
use codex_models_manager::bundled_models_response;
use codex_sandboxing::linux::CODEX_LINUX_SANDBOX_ARG0;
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

// Lets the test binary dispatch native execution helpers when re-executed, as in the `all` suite.
#[ctor]
pub static CODEX_ALIASES_TEMP_DIR: Option<TestBinaryDispatchGuard> = {
    configure_test_binary_dispatch("codex-core-tests", |exe_name, argv1| {
        #[cfg(unix)]
        if argv1 == Some(CODEX_ARG0_EXEC_HELPER_ARG1) {
            return TestBinaryDispatchMode::DispatchArg0Only;
        }
        if argv1 == Some(CODEX_FS_HELPER_ARG1) {
            return TestBinaryDispatchMode::DispatchArg0Only;
        }
        if argv1 == Some(codex_sandboxing::CODEX_WINDOWS_MXC_ARG1) {
            return TestBinaryDispatchMode::DispatchArg0Only;
        }
        if exe_name == CODEX_LINUX_SANDBOX_ARG0 {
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

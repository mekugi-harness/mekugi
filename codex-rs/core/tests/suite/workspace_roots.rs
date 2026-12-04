use anyhow::Context;
use anyhow::Result;
use codex_core::EnvironmentConfig;
use codex_exec_server::CreateDirectoryOptions;
use codex_exec_server::RemoveOptions;
use codex_protocol::config_types::WindowsSandboxLevel;
use codex_protocol::models::PermissionProfile;
use codex_protocol::models::PermissionProfileSnapshot;
use codex_protocol::permissions::NetworkSandboxPolicy;
use codex_protocol::sandbox::SandboxType;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::PathUri;
#[cfg(windows)]
use core_test_support::PathExt;
use core_test_support::TestTargetOs;
use core_test_support::responses::ResponseMock;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_function_call;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::mount_sse_sequence;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use core_test_support::skip_if_wine_exec;
use core_test_support::test_codex::TestCodex;
use core_test_support::test_codex::test_codex;
use core_test_support::test_target_os;
use serde_json::json;
use test_case::test_case;
use wiremock::MockServer;

const COMMAND_CALL_ID: &str = "workspace-root-command";

fn workspace_roots_profile() -> PermissionProfile {
    PermissionProfile::workspace_write_with(
        &[],
        NetworkSandboxPolicy::Restricted,
        /*exclude_tmpdir_env_var*/ true,
        /*exclude_slash_tmp*/ true,
    )
}

async fn workspace_roots_test(server: &MockServer) -> Result<TestCodex> {
    let mut builder = test_codex().with_config(|config| {
        #[cfg(windows)]
        {
            config.cwd = dunce::canonicalize(config.cwd.as_path())
                .expect("test workspace should be canonicalizable")
                .abs();
        }
        config.workspace_roots = vec![config.cwd.clone()];
        config.set_windows_sandbox_enabled(/*value*/ true);
    });
    builder.build_with_auto_env(server).await
}

fn outside_workspace_path(test: &TestCodex, file_name: &str) -> Result<PathUri> {
    let file_name = format!("codex-workspace-roots-{}-{file_name}", std::process::id());
    PathUri::from_abs_path(&test.config.cwd)
        .parent()
        .context("test workspace should have a parent")?
        .join(&file_name)
        .map_err(Into::into)
}

fn sibling_workspace_root_name(cwd: &AbsolutePathBuf, suffix: &str) -> String {
    let cwd_name = cwd
        .file_name()
        .expect("test workspace should have a file name")
        .to_string_lossy();
    format!("{cwd_name}-{suffix}")
}

fn command_arguments(path: &str, contents: &str) -> Result<String> {
    let (shell, command) = match test_target_os() {
        TestTargetOs::Linux | TestTargetOs::MacOs => {
            ("bash", format!("printf %s '{contents}' > '{path}'"))
        }
        TestTargetOs::Windows => ("cmd", format!("echo {contents}>{path}")),
    };
    Ok(serde_json::to_string(&json!({
        "cmd": command,
        "shell": shell,
        "login": false,
    }))?)
}

async fn mount_command_call(
    server: &MockServer,
    command_path: &str,
    command_contents: &str,
) -> Result<ResponseMock> {
    let command_arguments = command_arguments(command_path, command_contents)?;
    Ok(mount_sse_sequence(
        server,
        vec![
            sse(vec![
                ev_response_created("resp-1"),
                ev_function_call(COMMAND_CALL_ID, "exec_command", &command_arguments),
                ev_completed("resp-1"),
            ]),
            sse(vec![
                ev_response_created("resp-2"),
                ev_assistant_message("msg-1", "done"),
                ev_completed("resp-2"),
            ]),
        ],
    )
    .await)
}

async fn submit_workspace_turn(test: &TestCodex, prompt: &str) -> Result<()> {
    test.submit_turn_with_permission_profile(prompt, workspace_roots_profile())
        .await
}

async fn read_file(test: &TestCodex, path: &PathUri) -> Result<String> {
    Ok(String::from_utf8(
        test.fs()
            .read_file(path, Default::default(), /*sandbox*/ None)
            .await?,
    )?)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_roots_allow_command_writes() -> Result<()> {
    const COMMAND_CONTENTS: &str = "workspace root command access";

    skip_if_wine_exec!(
        Ok(()),
        "Wine does not emulate Windows restricted-token and ACL sandbox semantics"
    );

    let server = start_mock_server().await;
    let test = workspace_roots_test(&server).await?;
    let cwd = PathUri::from_abs_path(&test.config.cwd);
    let command_path = cwd.join("workspace-root-command.txt")?;
    let response_mock =
        mount_command_call(&server, "workspace-root-command.txt", COMMAND_CONTENTS).await?;
    submit_workspace_turn(&test, "write a file inside the workspace roots").await?;

    let request = response_mock
        .last_request()
        .context("model should receive the workspace-root command result")?;

    let (_, command_success) = request
        .function_call_output_content_and_success(COMMAND_CALL_ID)
        .context("command result should be present")?;
    assert_ne!(command_success, Some(false));
    assert_eq!(
        read_file(&test, &command_path).await?.trim_end(),
        COMMAND_CONTENTS
    );

    test.fs()
        .remove(
            &command_path,
            RemoveOptions {
                recursive: false,
                force: true,
                follow_symlinks: true,
            },
            /*sandbox*/ None,
        )
        .await?;
    Ok(())
}

#[test_case(false; "thread-owned secondary root")]
#[test_case(true; "owner-resolved secondary root")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_roots_allow_command_writes_in_secondary_root(
    owner_resolved_roots: bool,
) -> Result<()> {
    const SECONDARY_ROOT_NAME: &str = "secondary-workspace-root";
    const COMMAND_CONTENTS: &str = "secondary root command";

    skip_if_wine_exec!(
        Ok(()),
        "Wine does not emulate Windows restricted-token and ACL sandbox semantics"
    );

    let server = start_mock_server().await;
    let mut builder = test_codex()
        .with_config(move |config| {
            #[cfg(windows)]
            {
                config.cwd = dunce::canonicalize(config.cwd.as_path())
                    .expect("primary workspace root should be canonicalizable")
                    .abs();
            }
            let secondary_root = config
                .cwd
                .parent()
                .expect("workspace should have a parent")
                .join(sibling_workspace_root_name(
                    &config.cwd,
                    SECONDARY_ROOT_NAME,
                ));
            config.workspace_roots = vec![config.cwd.clone()];
            if !owner_resolved_roots {
                config.workspace_roots.push(secondary_root);
            }
            // Owner-provided sandbox settings must work independently of thread defaults.
            config.set_windows_sandbox_enabled(!owner_resolved_roots);
        })
        .with_workspace_setup(|cwd, fs| async move {
            let secondary_root = cwd
                .parent()
                .context("workspace should have a parent")?
                .join(sibling_workspace_root_name(&cwd, SECONDARY_ROOT_NAME));
            fs.create_directory(
                &PathUri::from_abs_path(&secondary_root),
                CreateDirectoryOptions {
                    recursive: true,
                    follow_symlinks: true,
                },
                /*sandbox*/ None,
            )
            .await?;
            Ok(())
        });
    let test = builder.build_with_auto_env(&server).await?;
    let secondary_root_name = sibling_workspace_root_name(&test.config.cwd, SECONDARY_ROOT_NAME);
    let secondary_root = PathUri::from_abs_path(&test.config.cwd)
        .parent()
        .context("workspace should have a parent")?
        .join(&secondary_root_name)?;
    if owner_resolved_roots {
        let selection = test
            .codex
            .environment_selections()
            .await
            .into_iter()
            .next()
            .context("thread should select its executor environment")?;
        test.codex
            .environment_ready(
                &selection,
                EnvironmentConfig {
                    environment_hooks: Default::default(),
                    allow_login_shell: test.config.permissions.allow_login_shell,
                    workspace_roots: vec![selection.cwd.clone(), secondary_root.clone()],
                    permission_profile: PermissionProfileSnapshot::legacy(
                        workspace_roots_profile(),
                    ),
                    shell_environment_policy: Default::default(),
                    windows_sandbox_level: WindowsSandboxLevel::RestrictedToken,
                    windows_sandbox_type: SandboxType::WindowsRestrictedToken,
                    use_legacy_landlock: test.config.features.use_legacy_landlock(),
                    exec_policy: None,
                    mcp_policy: None,
                    network_policy: None,
                    selected_capability_roots: Vec::new(),
                },
            )
            .await?;
    }
    let response_mock = mount_command_call(
        &server,
        &format!("../{secondary_root_name}/secondary-root-command.txt"),
        COMMAND_CONTENTS,
    )
    .await?;

    submit_workspace_turn(&test, "write in the secondary workspace root").await?;

    let request = response_mock
        .last_request()
        .context("model should receive the command result")?;
    let (_, command_success) = request
        .function_call_output_content_and_success(COMMAND_CALL_ID)
        .context("command result should be present")?;
    assert_ne!(command_success, Some(false));
    let command_file = secondary_root.join("secondary-root-command.txt")?;
    assert_eq!(
        read_file(&test, &command_file).await?.trim_end(),
        COMMAND_CONTENTS
    );

    test.fs()
        .remove(
            &secondary_root,
            RemoveOptions {
                recursive: true,
                force: true,
                follow_symlinks: true,
            },
            /*sandbox*/ None,
        )
        .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_roots_deny_command_writes_outside_roots() -> Result<()> {
    const COMMAND_CONTENTS: &str = "outside workspace root command";

    skip_if_wine_exec!(
        Ok(()),
        "Wine does not emulate Windows restricted-token and ACL sandbox semantics"
    );

    let server = start_mock_server().await;
    let test = workspace_roots_test(&server).await?;
    let command_path = outside_workspace_path(&test, "outside-command.txt")?;
    let command_path_display = command_path.inferred_native_path_string();
    let response_mock =
        mount_command_call(&server, &command_path_display, COMMAND_CONTENTS).await?;
    submit_workspace_turn(&test, "try to write a file outside the workspace roots").await?;

    let request = response_mock
        .last_request()
        .context("model should receive the denied command result")?;

    let (command_output, _) = request
        .function_call_output_content_and_success(COMMAND_CALL_ID)
        .context("denied command result should be present")?;
    let command_output = command_output.context("denied command output should be present")?;
    assert!(
        command_output.contains("Access is denied")
            || command_output.contains(&command_path_display),
        "outside command should be denied, got {command_output:?}"
    );
    assert!(
        test.fs()
            .read_file(&command_path, Default::default(), /*sandbox*/ None)
            .await
            .is_err()
    );

    Ok(())
}

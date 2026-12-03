use super::*;
use crate::shell::Shell;
use crate::shell::ShellType;
use core_test_support::PathExt;
use pretty_assertions::assert_eq;
use std::path::PathBuf;
use std::process::Command;

fn shell_with_snapshot(
    shell_type: ShellType,
    shell_path: &str,
    snapshot_path: AbsolutePathBuf,
) -> (Shell, AbsolutePathBuf) {
    (
        Shell {
            shell_type,
            shell_path: PathBuf::from(shell_path),
        },
        snapshot_path,
    )
}

#[test]
fn user_shell_snapshot_preserves_package_path_prepend() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let snapshot_path = dir.path().join("snapshot.sh");
    std::fs::write(
        &snapshot_path,
        "# Snapshot file\nexport PATH='/snapshot/bin'\n",
    )
    .expect("write snapshot");
    let (session_shell, shell_snapshot) =
        shell_with_snapshot(ShellType::Bash, "/bin/bash", snapshot_path.abs());
    let command = vec![
        "/bin/bash".to_string(),
        "-lc".to_string(),
        "printf '%s' \"$PATH\"".to_string(),
    ];
    let package_path_dir = dir.path().join("codex-path");
    let mut env = HashMap::from([("PATH".to_string(), "/worktree/bin".to_string())]);
    let rewritten = prepare_user_shell_exec_command_with_path_prepend(
        &command,
        &session_shell,
        Some(&shell_snapshot),
        &HashMap::new(),
        &mut env,
        |env, runtime_path_prepends| {
            runtime_path_prepends.prepend(env, package_path_dir.as_path());
        },
    );
    let output = Command::new(&rewritten[0])
        .args(&rewritten[1..])
        .env("PATH", env.get("PATH").expect("PATH should be set"))
        .output()
        .expect("run rewritten command");

    assert!(output.status.success(), "command failed: {output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{}:/snapshot/bin", package_path_dir.display())
    );
}

#[test]
fn user_shell_snapshot_preserves_arg0_path_and_session_tmp_over_snapshot_path() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let snapshot_path = dir.path().join("snapshot.sh");
    std::fs::write(
        &snapshot_path,
        "# Snapshot file\nexport PATH='/snapshot/bin'\nexport CODEX_ARG0_PATH_DIR='/stale/arg0'\n",
    )
    .expect("write snapshot");
    let arg0_dir = dir.path().join("arg0");
    let session_tmp = dir.path().join("session-tmp");
    std::fs::create_dir_all(&arg0_dir).expect("create arg0 dir");
    std::fs::create_dir_all(&session_tmp).expect("create session tmp dir");
    let (session_shell, shell_snapshot) =
        shell_with_snapshot(ShellType::Bash, "/bin/bash", snapshot_path.abs());
    let command = vec![
        "/bin/bash".to_string(),
        "-lc".to_string(),
        "printf '%s|%s' \"$CODEX_ARG0_PATH_DIR\" \"$PATH\"".to_string(),
    ];
    let mut env = HashMap::from([("PATH".to_string(), "/worktree/bin".to_string())]);
    let rewritten = prepare_user_shell_exec_command_with_path_prepend(
        &command,
        &session_shell,
        Some(&shell_snapshot),
        &HashMap::new(),
        &mut env,
        |env, runtime_path_prepends| {
            apply_runtime_path_prepends(env, runtime_path_prepends, Some(arg0_dir.as_path()));
            runtime_path_prepends.append(env, session_tmp.as_path());
        },
    );
    let output = Command::new(&rewritten[0])
        .args(&rewritten[1..])
        .env_clear()
        .envs(&env)
        .output()
        .expect("run rewritten command");

    assert!(output.status.success(), "command failed: {output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!(
            "{}|{}:/snapshot/bin:{}",
            arg0_dir.display(),
            arg0_dir.display(),
            session_tmp.display(),
        )
    );
}

#[test]
fn user_shell_login_without_snapshot_restores_arg0_path_and_session_tmp_after_profile_reset() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("create temp dir");
    let home_dir = dir.path().join("home");
    let arg0_dir = dir.path().join("arg0");
    let session_tmp = dir.path().join("session-tmp");
    std::fs::create_dir_all(&home_dir).expect("create home dir");
    std::fs::create_dir_all(&arg0_dir).expect("create arg0 dir");
    std::fs::create_dir_all(&session_tmp).expect("create session tmp dir");
    // Simulate login startup (e.g. /etc/profile) resetting PATH.
    std::fs::write(
        home_dir.join(".bash_profile"),
        "export PATH='/usr/bin:/bin'\n",
    )
    .expect("write bash_profile");
    let helper_path = arg0_dir.join("mchanges");
    std::fs::write(&helper_path, "#!/bin/sh\nprintf 'arg0-mchanges-ok'\n").expect("write helper");
    std::fs::set_permissions(&helper_path, std::fs::Permissions::from_mode(0o755))
        .expect("chmod helper");

    let session_shell = Shell {
        shell_type: ShellType::Bash,
        shell_path: PathBuf::from("/bin/bash"),
    };
    let command = vec![
        "/bin/bash".to_string(),
        "-lc".to_string(),
        "mchanges --summary && printf '|%s' \"$PATH\"".to_string(),
    ];
    let mut env = HashMap::from([
        ("HOME".to_string(), home_dir.to_string_lossy().into_owned()),
        ("PATH".to_string(), "/worktree/bin".to_string()),
    ]);
    let rewritten = prepare_user_shell_exec_command_with_path_prepend(
        &command,
        &session_shell,
        /*shell_snapshot*/ None,
        &HashMap::new(),
        &mut env,
        |env, runtime_path_prepends| {
            apply_runtime_path_prepends(env, runtime_path_prepends, Some(arg0_dir.as_path()));
            runtime_path_prepends.append(env, session_tmp.as_path());
        },
    );
    let output = Command::new(&rewritten[0])
        .args(&rewritten[1..])
        .env_clear()
        .envs(&env)
        .output()
        .expect("run rewritten command");

    assert!(output.status.success(), "command failed: {output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!(
            "arg0-mchanges-ok|{}:/usr/bin:/bin:{}",
            arg0_dir.display(),
            session_tmp.display(),
        )
    );
}

#[test]
fn user_shell_login_without_snapshot_respects_explicit_path_override() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let arg0_dir = dir.path().join("arg0");
    let session_shell = Shell {
        shell_type: ShellType::Bash,
        shell_path: PathBuf::from("/bin/bash"),
    };
    let command = vec![
        "/bin/bash".to_string(),
        "-lc".to_string(),
        "printf '%s' \"$PATH\"".to_string(),
    ];
    let explicit_env = HashMap::from([("PATH".to_string(), "/explicit/bin".to_string())]);
    let mut env = explicit_env.clone();
    let rewritten = prepare_user_shell_exec_command_with_path_prepend(
        &command,
        &session_shell,
        /*shell_snapshot*/ None,
        &explicit_env,
        &mut env,
        |env, runtime_path_prepends| {
            apply_runtime_path_prepends(env, runtime_path_prepends, Some(arg0_dir.as_path()));
        },
    );
    assert_eq!(rewritten, command);
}

#[test]
fn privilege_escalation_detection_checks_command_positions_only() {
    assert!(command_uses_privilege_escalation("sudo apt update"));
    assert!(command_uses_privilege_escalation("/usr/bin/sudo -E make"));
    assert!(command_uses_privilege_escalation(
        "FOO=1 env -i BAR=2 sudo ls"
    ));
    assert!(command_uses_privilege_escalation("echo hi && sudo reboot"));
    assert!(command_uses_privilege_escalation(
        "echo hi | doas tee /etc/foo"
    ));
    assert!(command_uses_privilege_escalation("pkexec true"));

    assert!(!command_uses_privilege_escalation("echo ready > sudo.log"));
    assert!(!command_uses_privilege_escalation("cat /tmp/sudo"));
    assert!(!command_uses_privilege_escalation("grep pkexec README.md"));
    assert!(!command_uses_privilege_escalation(
        "printf 'sudo\\n' > out.txt"
    ));
}

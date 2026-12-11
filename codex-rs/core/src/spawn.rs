use codex_utils_absolute_path::AbsolutePathBuf;
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use tokio::process::Child;
use tokio::process::Command;
use tracing::trace;

use codex_protocol::shell_environment::is_non_inheritable_tool_env_var;

/// Optional marker inherited from an external network-isolation environment.
pub const CODEX_SANDBOX_NETWORK_DISABLED_ENV_VAR: &str = "CODEX_SANDBOX_NETWORK_DISABLED";

/// Should be set when the process is spawned under a sandbox. Currently, the
/// value is "seatbelt" for macOS, but it may change in the future to
/// accommodate sandboxing configuration and other sandboxing mechanisms.
pub const CODEX_SANDBOX_ENV_VAR: &str = "CODEX_SANDBOX";

/// Process arguments and environment for a direct host launch.
pub(crate) struct SpawnChildRequest<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    pub cwd: AbsolutePathBuf,
    pub env: HashMap<String, String>,
}

pub(crate) fn spawn_child(request: SpawnChildRequest<'_>) -> std::io::Result<Child> {
    let SpawnChildRequest {
        program,
        args,
        cwd,
        mut env,
    } = request;

    env.retain(|name, _| !is_non_inheritable_tool_env_var(name));

    // Both command arguments and environment variables can contain credentials.
    trace!(
        ?program,
        ?cwd,
        arg_count = args.len(),
        env_count = env.len(),
        "spawn_child"
    );

    let mut cmd = Command::from(codex_utils_process::background_command(program));
    cmd.args(args);
    cmd.current_dir(cwd);
    cmd.env_clear();
    cmd.envs(env);

    // If this Codex process dies (including being killed via SIGKILL), we want
    // any child processes that were spawned as part of a `"shell"` tool call
    // to also be terminated.

    #[cfg(unix)]
    unsafe {
        #[cfg(target_os = "linux")]
        let parent_pid = libc::getpid();
        cmd.pre_exec(move || {
            codex_utils_pty::process_group::detach_from_tty()?;

            // This relies on prctl(2), so it only works on Linux.
            #[cfg(target_os = "linux")]
            {
                // This prctl call effectively requests, "deliver SIGTERM when my
                // current parent dies."
                codex_utils_pty::process_group::set_parent_death_signal(parent_pid)?;
            }
            // Close descriptors accidentally inherited by the child.
            #[cfg(target_os = "macos")]
            codex_utils_pty::pty::close_inherited_fds_except(&[]);
            Ok(())
        });
    }

    // Close stdin so commands such as ripgrep do not wait for input.
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.kill_on_drop(true).spawn()
}

#[cfg(test)]
#[path = "spawn_tests.rs"]
mod tests;

/*
Module: runtimes

Concrete ToolRuntime implementations for specific tools. Each runtime stays
small and focused and reuses the orchestrator for approvals + sandbox + retry.
*/
use crate::exec_env::CODEX_PERMISSION_PROFILE_ENV_VAR;
use crate::exec_env::CODEX_SESSION_ID_ENV_VAR;
use crate::exec_env::CODEX_THREAD_ID_ENV_VAR;
use crate::exec_env::CODEX_TOOL_CALL_ID_ENV_VAR;
use crate::exec_env::CODEX_VERSION_ENV_VAR;
use crate::exec_env::MEKUGI_CHANGE_HISTORY_DIR_ENV_VAR;
use crate::exec_env::SESSION_TMP_ENV_VAR;
use crate::sandboxing::SandboxPermissions;
use crate::shell::Shell;
use crate::shell::ShellType;
use codex_core_plugins::PLUGIN_METRICS_OUTPUT_ENV_VAR;
use codex_file_system::WindowsSandboxSelection;
#[cfg(unix)]
use codex_install_context::InstallContext;
use codex_protocol::shell_environment::is_non_inheritable_tool_env_var;
use codex_utils_absolute_path::AbsolutePathBuf;
#[cfg(unix)]
use codex_utils_path_uri::PathUri;
use std::collections::HashMap;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

pub(crate) mod unified_exec;

pub(crate) fn exec_env_for_sandbox_permissions(
    env: &HashMap<String, String>,
    _sandbox_permissions: SandboxPermissions,
) -> HashMap<String, String> {
    env.clone()
}

/// Prepends `path_entry` to `PATH`, removing duplicate and empty existing
/// entries.
///
/// Returns the updated `PATH` value when `env` was changed. Returns `None` when
/// `path_entry` is empty, leaving `env` untouched so an empty entry does not add
/// the current working directory to command lookup.
#[cfg(unix)]
fn prepend_path_entry(env: &mut HashMap<String, String>, path_entry: &str) -> Option<String> {
    if path_entry.is_empty() {
        None
    } else {
        let updated_path = match env.get("PATH") {
            Some(path) if !path.is_empty() => std::iter::once(path_entry)
                .chain(
                    path.split(':')
                        .filter(|entry| !entry.is_empty() && *entry != path_entry),
                )
                .collect::<Vec<_>>()
                .join(":"),
            _ => path_entry.to_string(),
        };
        env.insert("PATH".to_string(), updated_path.clone());
        Some(updated_path)
    }
}

/// Appends `path_entry` to `PATH`, removing duplicate and empty existing
/// entries.
///
/// Returns the updated `PATH` value when `env` was changed. Returns `None` when
/// `path_entry` is empty, leaving `env` untouched so an empty entry does not add
/// the current working directory to command lookup.
#[cfg(unix)]
fn append_path_entry(env: &mut HashMap<String, String>, path_entry: &str) -> Option<String> {
    if path_entry.is_empty() {
        None
    } else {
        let updated_path = match env.get("PATH") {
            Some(path) if !path.is_empty() => path
                .split(':')
                .filter(|entry| !entry.is_empty() && *entry != path_entry)
                .chain(std::iter::once(path_entry))
                .collect::<Vec<_>>()
                .join(":"),
            _ => path_entry.to_string(),
        };
        env.insert("PATH".to_string(), updated_path.clone());
        Some(updated_path)
    }
}

/// PATH entries owned by Codex runtime setup.
///
/// These are applied to the live exec environment immediately and replayed after
/// restoring a shell snapshot, unless the user explicitly overrides `PATH`.
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct RuntimePathPrepends {
    entries: Vec<String>,
    append_entries: Vec<String>,
}

impl RuntimePathPrepends {
    #[cfg(unix)]
    pub(crate) fn prepend(&mut self, env: &mut HashMap<String, String>, path_entry: &Path) {
        let path_entry = path_entry.to_string_lossy().to_string();
        if prepend_path_entry(env, &path_entry).is_some() {
            self.entries.retain(|entry| entry != &path_entry);
            self.entries.push(path_entry);
        }
    }

    #[cfg(unix)]
    pub(crate) fn append(&mut self, env: &mut HashMap<String, String>, path_entry: &Path) {
        let path_entry = path_entry.to_string_lossy().to_string();
        if append_path_entry(env, &path_entry).is_some() {
            self.append_entries.retain(|entry| entry != &path_entry);
            self.append_entries.push(path_entry);
        }
    }

    pub(crate) fn shell_exports_after_snapshot(
        &self,
        explicit_env_overrides: &HashMap<String, String>,
    ) -> String {
        if explicit_env_overrides.contains_key("PATH") {
            return String::new();
        }

        self.entries
            .iter()
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let entry = shell_single_quote(entry);
                format!(
                    "if [ -n \"${{PATH:-}}\" ]; then export PATH='{entry}':\"$PATH\"; else export PATH='{entry}'; fi"
                )
            })
            .chain(
                self.append_entries
                    .iter()
                    .filter(|entry| !entry.is_empty())
                    .map(|entry| {
                        let entry = shell_single_quote(entry);
                        format!(
                            "if [ -n \"${{PATH:-}}\" ]; then export PATH=\"$PATH\":'{entry}'; else export PATH='{entry}'; fi"
                        )
                    }),
            )
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub(crate) const CODEX_ARG0_PATH_DIR_ENV_VAR: &str = "CODEX_ARG0_PATH_DIR";

#[cfg(unix)]
pub(crate) fn arg0_path_dir_from_env() -> Option<PathBuf> {
    let raw = std::env::var_os(CODEX_ARG0_PATH_DIR_ENV_VAR)?;
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    path.is_absolute().then_some(path)
}

#[cfg(unix)]
pub(crate) fn apply_package_path_prepend(
    env: &mut HashMap<String, String>,
    runtime_path_prepends: &mut RuntimePathPrepends,
) {
    let Some(path_dir) = InstallContext::current()
        .package_layout
        .as_ref()
        .and_then(|package_layout| package_layout.path_dir.as_ref())
    else {
        return;
    };

    runtime_path_prepends.prepend(env, path_dir.as_path());
}

#[cfg(unix)]
pub(crate) fn apply_runtime_path_prepends(
    env: &mut HashMap<String, String>,
    runtime_path_prepends: &mut RuntimePathPrepends,
    arg0_path_dir: Option<&Path>,
) {
    apply_package_path_prepend(env, runtime_path_prepends);
    if let Some(arg0_dir) = arg0_path_dir
        && arg0_dir.is_absolute()
    {
        env.insert(
            CODEX_ARG0_PATH_DIR_ENV_VAR.to_string(),
            arg0_dir.to_string_lossy().into_owned(),
        );
        runtime_path_prepends.prepend(env, arg0_dir);
    }
}

#[cfg(unix)]
pub(crate) fn login_shell_prepend_path_dirs(
    include_package_path: bool,
    package_dirs: &[PathUri],
    arg0_path_dir: Option<&Path>,
) -> Vec<PathUri> {
    let mut dirs = Vec::new();
    if include_package_path {
        dirs.extend(package_dirs.iter().cloned());
    }
    if let Some(arg0_dir) = arg0_path_dir
        && arg0_dir.is_absolute()
        && let Ok(arg0_uri) = PathUri::from_host_native_path(arg0_dir)
    {
        dirs.retain(|existing| existing != &arg0_uri);
        dirs.insert(0, arg0_uri);
    }
    dirs
}

pub(crate) fn prepare_powershell_command_for_windows_sandbox(
    command: &[String],
    shell_type: Option<&ShellType>,
    sandbox_requested: bool,
    windows_sandbox: WindowsSandboxSelection,
    environment_is_remote: bool,
) -> Vec<String> {
    prepare_powershell_command_for_windows_sandbox_with_fallback(
        command,
        shell_type,
        sandbox_requested,
        windows_sandbox,
        environment_is_remote,
        codex_shell_command::shell_detect::fallback_powershell_shell_for_windows_sandbox,
    )
}

fn prepare_powershell_command_for_windows_sandbox_with_fallback(
    command: &[String],
    shell_type: Option<&ShellType>,
    sandbox_requested: bool,
    windows_sandbox: WindowsSandboxSelection,
    environment_is_remote: bool,
    find_fallback: impl FnOnce(&Path) -> Option<codex_shell_command::shell_detect::DetectedShell>,
) -> Vec<String> {
    if shell_type != Some(&ShellType::PowerShell)
        || !sandbox_requested
        || !matches!(
            windows_sandbox,
            WindowsSandboxSelection::Elevated | WindowsSandboxSelection::Mxc
        )
        || command.is_empty()
    {
        return command.to_vec();
    }

    let mut command = command.to_vec();
    if !environment_is_remote && let Some(fallback) = find_fallback(Path::new(&command[0])) {
        command[0] = fallback.shell_path.to_string_lossy().to_string();
    }

    if windows_sandbox != WindowsSandboxSelection::Elevated
        || command[1..]
            .iter()
            .any(|arg| arg.eq_ignore_ascii_case("-NoProfile"))
    {
        return command;
    }

    // The elevated Windows sandbox runs as a dedicated sandbox account while
    // HOME/USERPROFILE may still point at the real user profile. Loading
    // PowerShell profiles in that mixed context is not a valid login shell.
    command.insert(1, "-NoProfile".to_string());
    command
}

/// POSIX-only helper: for commands produced by `Shell::derive_exec_args`
/// for Bash/Zsh/sh of the form `[shell_path, "-lc", "<script>"]` or brokered
/// `[shell_path, "-c", "<script>"]`, and
/// when a snapshot is configured on the session shell, rewrite the argv
/// to a single non-login shell that sources the snapshot before running
/// the original script:
///
///   shell -lc "<script>"
///   => user_shell -c ". SNAPSHOT (best effort); exec shell -c <script>"
///
/// Brokered Bash and Zsh commands targeting the session shell run in that process
/// to preserve captured shell functions and avoid asking patched Zsh to exec itself.
/// Brokered Zsh wrappers use `-f` so startup files cannot overwrite credentials
/// after the proxy has replaced them with dummies.
///
/// This wrapper script uses POSIX constructs (`if`, `.`, `exec`) so it can
/// be run by Bash/Zsh/sh. On non-matching commands, or when command cwd does
/// not match the snapshot cwd, this is a no-op.
///
/// `explicit_env_overrides` and `env` are intentionally separate inputs.
/// `explicit_env_overrides` contains policy-driven shell env overrides that
/// should win after the snapshot is sourced, while `env` is the full live exec
/// environment. We need access to both so snapshot restore logic can preserve
/// runtime-only vars like `CODEX_THREAD_ID` without pretending they came from
/// the explicit override policy.
///
/// `runtime_path_prepends` contains Codex-owned PATH entries already applied to
/// the live `env`; snapshot wrapping replays them after restoring the snapshot
/// PATH unless the user explicitly overrides `PATH`.
pub(crate) fn maybe_wrap_shell_lc_with_snapshot(
    command: &[String],
    session_shell: &Shell,
    shell_snapshot: Option<&AbsolutePathBuf>,
    explicit_env_overrides: &HashMap<String, String>,
    env: &HashMap<String, String>,
    runtime_path_prepends: &RuntimePathPrepends,
) -> Vec<String> {
    if cfg!(windows) {
        return command.to_vec();
    }

    let Some(snapshot) = shell_snapshot else {
        return command.to_vec();
    };

    if !snapshot.exists() {
        return command.to_vec();
    }

    if command.len() < 3 {
        return command.to_vec();
    }

    let flag = command[1].as_str();
    if flag != "-lc" {
        return command.to_vec();
    }

    let snapshot_path = snapshot.to_string_lossy();
    let shell_path = session_shell.shell_path.to_string_lossy();
    let original_shell_flag = "-c";
    let original_shell = shell_single_quote(&command[0]);
    let snapshot_path = shell_single_quote(snapshot_path.as_ref());
    let trailing_args = command[3..]
        .iter()
        .map(|arg| format!(" '{}'", shell_single_quote(arg)))
        .collect::<String>();
    let mut override_env = explicit_env_overrides.clone();
    for key in [
        CODEX_SESSION_ID_ENV_VAR,
        CODEX_THREAD_ID_ENV_VAR,
        CODEX_TOOL_CALL_ID_ENV_VAR,
        CODEX_VERSION_ENV_VAR,
        CODEX_ARG0_PATH_DIR_ENV_VAR,
        SESSION_TMP_ENV_VAR,
        MEKUGI_CHANGE_HISTORY_DIR_ENV_VAR,
        CODEX_PERMISSION_PROFILE_ENV_VAR,
        PLUGIN_METRICS_OUTPUT_ENV_VAR,
        codex_shell_guard::SOCKET_ENV_VAR,
        codex_shell_guard::VCS_DIR_ENV_VAR,
        codex_shell_guard::SUDO_DIR_ENV_VAR,
    ] {
        if let Some(value) = env.get(key) {
            override_env.insert(key.to_string(), value.clone());
        }
    }
    // Do not let a snapshot resurrect stale runtime state when it is inactive.
    let (override_captures, override_exports) = build_override_exports(
        &override_env,
        &[
            CODEX_PERMISSION_PROFILE_ENV_VAR,
            PLUGIN_METRICS_OUTPUT_ENV_VAR,
            CODEX_TOOL_CALL_ID_ENV_VAR,
            CODEX_ARG0_PATH_DIR_ENV_VAR,
            SESSION_TMP_ENV_VAR,
            MEKUGI_CHANGE_HISTORY_DIR_ENV_VAR,
            codex_shell_guard::SOCKET_ENV_VAR,
            codex_shell_guard::VCS_DIR_ENV_VAR,
            codex_shell_guard::SUDO_DIR_ENV_VAR,
        ],
    );
    let original_script = command[2].clone();
    let runtime_path_prepend_exports =
        runtime_path_prepends.shell_exports_after_snapshot(explicit_env_overrides);
    let override_exports = join_shell_blocks([override_exports, runtime_path_prepend_exports]);
    let original_script = shell_single_quote(&original_script);
    let run_original =
        format!("exec '{original_shell}' {original_shell_flag} '{original_script}'{trailing_args}");
    let rewritten_script = if override_exports.is_empty() {
        format!("if . '{snapshot_path}' >/dev/null 2>&1; then :; fi\n\n{run_original}")
    } else {
        format!(
            "{override_captures}\n\nif . '{snapshot_path}' >/dev/null 2>&1; then :; fi\n\n{override_exports}\n\n{run_original}"
        )
    };

    vec![shell_path.to_string(), "-c".to_string(), rewritten_script]
}

fn build_override_exports(
    explicit_env_overrides: &HashMap<String, String>,
    restore_even_when_absent: &[&str],
) -> (String, String) {
    let mut keys = explicit_env_overrides
        .keys()
        .map(String::as_str)
        .chain(restore_even_when_absent.iter().copied())
        .filter(|key| !is_non_inheritable_tool_env_var(key))
        .filter(|key| is_valid_shell_variable_name(key))
        .collect::<Vec<_>>();
    keys.sort_unstable();
    keys.dedup();

    build_override_exports_for_keys("__CODEX_SNAPSHOT_OVERRIDE", &keys)
}

fn build_override_exports_for_keys(variable_prefix: &str, keys: &[&str]) -> (String, String) {
    if keys.is_empty() {
        return (String::new(), String::new());
    }

    let captures = keys
        .iter()
        .enumerate()
        .map(|(idx, key)| {
            let set_var = format!("{variable_prefix}_SET_{idx}");
            let value_var = format!("{variable_prefix}_{idx}");
            format!("{set_var}=\"${{{key}+x}}\"\n{value_var}=\"${{{key}-}}\"")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let restores = keys
        .iter()
        .enumerate()
        .map(|(idx, key)| {
            let set_var = format!("{variable_prefix}_SET_{idx}");
            let value_var = format!("{variable_prefix}_{idx}");
            format!(
                "if [ -n \"${{{set_var}}}\" ]; then\n  if [ -z \"${{{key}+x}}\" ] || [ \"${{{key}-}}\" != \"${{{value_var}}}\" ]; then export {key}=\"${{{value_var}}}\"; else export {key}; fi\nelse builtin unset {key} 2>/dev/null || command unset {key}; fi\nbuiltin unset {set_var} {value_var} 2>/dev/null || command unset {set_var} {value_var}"
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    (captures, restores)
}

fn join_shell_blocks(blocks: impl IntoIterator<Item = String>) -> String {
    blocks
        .into_iter()
        .filter(|block| !block.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_valid_shell_variable_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first == '_' || first.is_ascii_alphabetic()) {
        return false;
    }
    chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

fn shell_single_quote(input: &str) -> String {
    input.replace('\'', r#"'"'"'"#)
}

#[cfg(test)]
mod prepare_powershell_command_tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn inserts_no_profile_for_elevated_windows_sandbox() {
        let command = vec![
            "powershell.exe".to_string(),
            "-Command".to_string(),
            "Write-Output ok".to_string(),
        ];

        let rewritten = prepare_powershell_command_for_windows_sandbox(
            &command,
            Some(&ShellType::PowerShell),
            /*sandbox_requested*/ true,
            WindowsSandboxSelection::Elevated,
            /*environment_is_remote*/ false,
        );

        assert_eq!(
            rewritten,
            vec![
                "powershell.exe".to_string(),
                "-NoProfile".to_string(),
                "-Command".to_string(),
                "Write-Output ok".to_string(),
            ]
        );
    }

    #[test]
    fn inserts_no_profile_before_encoded_command() {
        let command = vec![
            "powershell.exe".to_string(),
            "-EncodedCommand".to_string(),
            "VwByAGkAdABlAC0ATwB1AHQAcAB1AHQAIABvAGsA".to_string(),
        ];

        let rewritten = prepare_powershell_command_for_windows_sandbox(
            &command,
            Some(&ShellType::PowerShell),
            /*sandbox_requested*/ true,
            WindowsSandboxSelection::Elevated,
            /*environment_is_remote*/ false,
        );

        assert_eq!(
            rewritten,
            vec![
                "powershell.exe".to_string(),
                "-NoProfile".to_string(),
                "-EncodedCommand".to_string(),
                "VwByAGkAdABlAC0ATwB1AHQAcAB1AHQAIABvAGsA".to_string(),
            ]
        );
    }

    #[test_case::test_case(WindowsSandboxSelection::Elevated; "elevated")]
    #[test_case::test_case(WindowsSandboxSelection::Mxc; "mxc")]
    fn preserves_existing_no_profile(windows_sandbox: WindowsSandboxSelection) {
        let command = vec![
            "pwsh.exe".to_string(),
            "-NoProfile".to_string(),
            "-Command".to_string(),
            "Write-Output ok".to_string(),
        ];

        let rewritten = prepare_powershell_command_for_windows_sandbox(
            &command,
            Some(&ShellType::PowerShell),
            /*sandbox_requested*/ true,
            windows_sandbox,
            /*environment_is_remote*/ false,
        );

        assert_eq!(rewritten, command);
    }

    #[test]
    fn leaves_legacy_restricted_token_backend_alone() {
        let command = vec![
            r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.6.4.0_x64__8wekyb3d8bbwe\pwsh.exe"
                .to_string(),
            "-Command".to_string(),
            "Write-Output ok".to_string(),
        ];

        let rewritten = prepare_powershell_command_for_windows_sandbox(
            &command,
            Some(&ShellType::PowerShell),
            /*sandbox_requested*/ true,
            WindowsSandboxSelection::RestrictedToken,
            /*environment_is_remote*/ false,
        );

        assert_eq!(rewritten, command);
    }

    #[test_case::test_case(WindowsSandboxSelection::Elevated; "elevated")]
    #[test_case::test_case(WindowsSandboxSelection::Mxc; "mxc")]
    fn leaves_unsandboxed_attempts_alone(windows_sandbox: WindowsSandboxSelection) {
        let command = vec![
            r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.6.4.0_x64__8wekyb3d8bbwe\pwsh.exe"
                .to_string(),
            "-Command".to_string(),
            "Write-Output ok".to_string(),
        ];

        let rewritten = prepare_powershell_command_for_windows_sandbox(
            &command,
            Some(&ShellType::PowerShell),
            /*sandbox_requested*/ false,
            windows_sandbox,
            /*environment_is_remote*/ false,
        );

        assert_eq!(rewritten, command);
    }

    #[test_case::test_case(WindowsSandboxSelection::Elevated; "elevated")]
    #[test_case::test_case(WindowsSandboxSelection::Mxc; "mxc")]
    fn leaves_non_powershell_alone(windows_sandbox: WindowsSandboxSelection) {
        let command = vec![
            "/bin/bash".to_string(),
            "-lc".to_string(),
            "echo ok".to_string(),
        ];

        let rewritten = prepare_powershell_command_for_windows_sandbox(
            &command,
            Some(&ShellType::Bash),
            /*sandbox_requested*/ true,
            windows_sandbox,
            /*environment_is_remote*/ false,
        );

        assert_eq!(rewritten, command);
    }
    #[test_case::test_case(WindowsSandboxSelection::Elevated, &["-NoProfile", "-Command", "Write-Output ok"]; "elevated")]
    #[test_case::test_case(WindowsSandboxSelection::Mxc, &["-Command", "Write-Output ok"]; "mxc")]
    fn local_sandboxed_powershell_uses_discovered_fallback(
        windows_sandbox: WindowsSandboxSelection,
        expected_args: &[&str],
    ) {
        let command = vec![
            r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.6.4.0_x64__8wekyb3d8bbwe\pwsh.exe"
                .to_string(),
            "-Command".to_string(),
            "Write-Output ok".to_string(),
        ];
        let fallback_path = std::path::PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe");

        let rewritten = prepare_powershell_command_for_windows_sandbox_with_fallback(
            &command,
            Some(&ShellType::PowerShell),
            /*sandbox_requested*/ true,
            windows_sandbox,
            /*environment_is_remote*/ false,
            |_| {
                Some(codex_shell_command::shell_detect::DetectedShell {
                    shell_type: ShellType::PowerShell,
                    shell_path: fallback_path.clone(),
                })
            },
        );

        assert_eq!(
            rewritten,
            vec![fallback_path.to_string_lossy().to_string()]
                .into_iter()
                .chain(expected_args.iter().map(std::string::ToString::to_string))
                .collect::<Vec<_>>()
        );
    }

    #[test_case::test_case(WindowsSandboxSelection::Elevated, &["-NoProfile", "-Command", "Write-Output ok"]; "elevated")]
    #[test_case::test_case(WindowsSandboxSelection::Mxc, &["-Command", "Write-Output ok"]; "mxc")]
    fn remote_sandboxed_powershell_keeps_remote_store_path(
        windows_sandbox: WindowsSandboxSelection,
        expected_args: &[&str],
    ) {
        let command = vec![
            r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.6.4.0_x64__8wekyb3d8bbwe\pwsh.exe"
                .to_string(),
            "-Command".to_string(),
            "Write-Output ok".to_string(),
        ];

        let mut discovery_called = false;
        let rewritten = prepare_powershell_command_for_windows_sandbox_with_fallback(
            &command,
            Some(&ShellType::PowerShell),
            /*sandbox_requested*/ true,
            windows_sandbox,
            /*environment_is_remote*/ true,
            |_| {
                discovery_called = true;
                Some(codex_shell_command::shell_detect::DetectedShell {
                    shell_type: ShellType::PowerShell,
                    shell_path: std::path::PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe"),
                })
            },
        );

        assert!(!discovery_called);
        assert_eq!(
            rewritten,
            vec![command[0].clone()]
                .into_iter()
                .chain(expected_args.iter().map(std::string::ToString::to_string))
                .collect::<Vec<_>>()
        );
    }
}

#[cfg(all(test, unix))]
mod session_tmp_path_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn runtime_path_prepends_records_runtime_path_append() {
        let mut env = HashMap::from([("PATH".to_string(), "/usr/bin:/bin".to_string())]);
        let mut runtime_path_prepends = RuntimePathPrepends::default();

        runtime_path_prepends.append(&mut env, PathBuf::from("/tmp/mekugi-session-1").as_path());

        assert_eq!(
            env.get("PATH").map(String::as_str),
            Some("/usr/bin:/bin:/tmp/mekugi-session-1"),
        );
        assert_eq!(
            runtime_path_prepends.append_entries,
            vec!["/tmp/mekugi-session-1"],
        );
        assert_eq!(
            runtime_path_prepends.shell_exports_after_snapshot(&HashMap::new()),
            "if [ -n \"${PATH:-}\" ]; then export PATH=\"$PATH\":'/tmp/mekugi-session-1'; else export PATH='/tmp/mekugi-session-1'; fi",
        );
    }

    #[test]
    fn runtime_path_prepends_append_drops_empty_and_duplicate_entries() {
        let mut env = HashMap::from([(
            "PATH".to_string(),
            ":/usr/bin:/tmp/mekugi-session-1::/bin:".to_string(),
        )]);
        let mut runtime_path_prepends = RuntimePathPrepends::default();

        runtime_path_prepends.append(&mut env, PathBuf::from("/tmp/mekugi-session-1").as_path());

        assert_eq!(
            env.get("PATH").map(String::as_str),
            Some("/usr/bin:/bin:/tmp/mekugi-session-1"),
        );
        assert_eq!(
            runtime_path_prepends.append_entries,
            vec!["/tmp/mekugi-session-1"],
        );
    }
}

#[cfg(all(test, unix))]
#[path = "mod_tests.rs"]
mod tests;

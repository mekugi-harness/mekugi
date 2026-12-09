use super::windows_codex_system_dir;

/// Coarse compatibility result for the default Windows system-config namespace.
#[derive(Clone, Copy)]
pub enum WindowsSystemConfigNamespaceProbe {
    Missing,
    Expected,
    UnexpectedType,
    UnexpectedOwner,
    StandardUserMutationAcl,
    CheckError,
}

/// Observes the common user-preclaimed-directory shape without changing config loading.
pub fn probe_windows_system_config_namespace() -> WindowsSystemConfigNamespaceProbe {
    let codex_dir = windows_codex_system_dir();
    let has_system_file = match (
        codex_dir.join("config.toml").try_exists(),
        codex_dir.join("requirements.toml").try_exists(),
    ) {
        (Ok(true), _) | (_, Ok(true)) => true,
        (Ok(false), Ok(false)) => false,
        _ => return WindowsSystemConfigNamespaceProbe::CheckError,
    };
    if !has_system_file {
        return WindowsSystemConfigNamespaceProbe::Missing;
    }
    WindowsSystemConfigNamespaceProbe::Expected
}

//! Compatibility stubs for retired Windows sandbox configuration helpers.

use crate::config::Config;
use codex_config::config_toml::ConfigToml;
use codex_config::types::WindowsSandboxModeToml;
use codex_network_proxy::LocalBindingPolicy;
use codex_protocol::config_types::WindowsSandboxLevel;
use codex_protocol::sandbox::SandboxType;
use std::collections::HashMap;
use std::path::Path;

pub fn log_windows_sandbox_startup(_config: &Config) {}

pub(crate) fn log_windows_sandbox_change(
    _codex_home: &Path,
    _sandbox_type: SandboxType,
    _sandbox_level: WindowsSandboxLevel,
) {
}

pub(crate) fn windows_sandbox_level_for_legacy_checks(
    _sandbox_type: SandboxType,
    _sandbox_level: WindowsSandboxLevel,
) -> WindowsSandboxLevel {
    WindowsSandboxLevel::Disabled
}

pub(crate) fn local_binding_policy_for_sandbox(
    _sandbox_type: SandboxType,
    _platform_os: Option<&str>,
) -> LocalBindingPolicy {
    LocalBindingPolicy::DefaultFalse
}

pub trait WindowsSandboxLevelExt {
    fn from_config(config: &Config) -> WindowsSandboxLevel;
}

impl WindowsSandboxLevelExt for WindowsSandboxLevel {
    fn from_config(_config: &Config) -> WindowsSandboxLevel {
        WindowsSandboxLevel::Disabled
    }
}

pub fn resolve_windows_sandbox_mode(cfg: &ConfigToml) -> Option<WindowsSandboxModeToml> {
    cfg.windows.as_ref().and_then(|w| w.sandbox)
}

pub fn legacy_windows_sandbox_mode_from_entries(
    _entries: &HashMap<String, bool>,
) -> Option<WindowsSandboxModeToml> {
    None
}

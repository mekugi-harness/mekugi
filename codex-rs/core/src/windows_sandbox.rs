//! Compatibility stubs for retired Windows sandbox configuration helpers.

use crate::config::Config;
use codex_config::config_toml::ConfigToml;
use codex_config::types::WindowsSandboxModeToml;
use codex_protocol::config_types::WindowsSandboxLevel;

pub(crate) fn windows_sandbox_level_for_legacy_checks() -> WindowsSandboxLevel {
    WindowsSandboxLevel::Disabled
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

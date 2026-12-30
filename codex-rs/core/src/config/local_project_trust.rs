//! Read-only project trust lookup for local working-directory changes.

use codex_config::ConfigLayerSource;
use codex_config::config_toml::ConfigToml;
use codex_config::config_toml::ProjectConfig;
use codex_config::merge_toml_values;
use codex_exec_server::LOCAL_FS;
use codex_git_utils::resolve_root_git_project_for_trust;
use codex_protocol::config_types::TrustLevel;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path::normalize_for_path_comparison;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::Config;

/// Read-only snapshot of merged non-project [projects] trust entries for local cd(path) checks.
#[derive(Clone, Debug)]
pub(crate) struct LocalProjectTrust {
    projects: Arc<ConfigToml>,
    initial_cwd: AbsolutePathBuf,
    initial_cwd_canonical: Option<PathBuf>,
    initial_trust_level: Option<TrustLevel>,
}

impl LocalProjectTrust {
    pub(crate) fn from_config(config: &Config) -> Self {
        let mut merged_projects = toml::Value::Table(toml::map::Map::new());
        for layer in config
            .config_layer_stack
            .layers_low_to_high()
            .filter(|layer| !matches!(layer.name, ConfigLayerSource::Project { .. }))
        {
            if let Some(layer_projects) = layer.config.get("projects") {
                merge_toml_values(&mut merged_projects, layer_projects);
            }
        }
        let projects: Option<HashMap<String, ProjectConfig>> = if merged_projects
            .as_table()
            .is_some_and(|table| !table.is_empty())
        {
            merged_projects.try_into().ok()
        } else {
            None
        };
        let initial_cwd = config.cwd.clone();
        let initial_cwd_canonical = normalize_for_path_comparison(initial_cwd.as_path()).ok();
        Self {
            projects: Arc::new(ConfigToml {
                projects,
                ..Default::default()
            }),
            initial_cwd,
            initial_cwd_canonical,
            initial_trust_level: config.active_project.trust_level,
        }
    }

    pub(crate) fn started_trusted(&self) -> bool {
        self.initial_trust_level == Some(TrustLevel::Trusted)
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn trust_level_for(&self, cwd: &AbsolutePathBuf) -> Option<TrustLevel> {
        let repo_root = resolve_root_git_project_for_trust(LOCAL_FS.as_ref(), cwd).await;
        if let Some(trust_level) = self
            .projects
            .get_active_project(cwd.as_path(), repo_root.as_deref())
            .and_then(|project| project.trust_level)
        {
            return Some(trust_level);
        }
        self.matches_initial_cwd(cwd)
            .then_some(self.initial_trust_level)
            .flatten()
    }

    fn matches_initial_cwd(&self, cwd: &AbsolutePathBuf) -> bool {
        if cwd == &self.initial_cwd {
            return true;
        }
        let Some(initial_canonical) = &self.initial_cwd_canonical else {
            return false;
        };
        normalize_for_path_comparison(cwd.as_path())
            .ok()
            .is_some_and(|canonical| &canonical == initial_canonical)
    }
}

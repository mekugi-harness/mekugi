//! Immutable, policy-checked skill catalogs captured for one step.

use std::collections::HashSet;

use crate::aliases::SkillCatalogAliases;
use crate::catalog::SkillAuthority;
use crate::catalog::SkillCatalog;
use crate::catalog::SkillCatalogEntry;
use crate::catalog::SkillSourceKind;
use crate::catalog::merge_catalogs;
use codex_extension_api::ExtensionData;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;

/// Fully prepared before tool construction; retained unchanged by all step consumers.
pub(crate) struct SkillsStepState {
    pub(crate) discovery_v2: bool,
    pub(crate) catalog: SkillStepCatalog,
    pub(crate) host_catalog: Option<SkillCatalog>,
    pub(crate) cloud_status: CatalogStatus,
    pub(crate) config: crate::SkillsExtensionConfig,
}

impl SkillsStepState {
    pub(crate) fn pathless_host_skills(&self, step_store: &ExtensionData) -> bool {
        step_store.get::<crate::PathlessHostSkills>().is_some()
    }

    /// Disambiguate only the copy rendered to the model; original package identities stay intact.
    pub(crate) fn apply_host_read_names(&self, catalog: &mut SkillCatalog) {
        let mut taken: HashSet<&str> = self
            .catalog
            .merged
            .entries
            .iter()
            .filter(|entry| entry.is_model_visible())
            .flat_map(|entry| [entry.name.as_str(), listed_name(&entry.name)])
            .collect();
        let mut ambiguous = HashSet::new();
        for entry in catalog
            .entries
            .iter()
            .filter(|entry| entry.is_model_visible())
        {
            if !taken.insert(entry.name.as_str()) {
                ambiguous.insert(entry.name.clone());
            }
        }
        drop(taken);
        for entry in &mut catalog.entries {
            if entry.authority.kind == SkillSourceKind::Host
                && (ambiguous.contains(&entry.name) || entry.reserved_read_name())
            {
                entry.host_read_name = Some(entry.read_locator());
            }
        }
    }
}

/// Policy-checked, enabled skill routes for one step. Hidden skills remain explicitly readable.
#[derive(Debug)]
pub(crate) struct SkillStepCatalog {
    pub(super) merged: SkillCatalog,
    pub(crate) aliases: SkillCatalogAliases,
    /// None means no Cloud catalog was captured for this step.
    cloud_warnings: Option<Vec<String>>,
    executor_warnings: Vec<String>,
}

impl SkillStepCatalog {
    pub(crate) fn new(
        cloud: Option<SkillCatalog>,
        executor: SkillCatalog,
        discovery_v2: bool,
        aliases: SkillCatalogAliases,
    ) -> Self {
        let cloud_skill_count = cloud.as_ref().map(|catalog| catalog.entries.len());
        let executor_skill_count = executor.entries.len();
        let cloud_warnings = cloud.as_ref().map(|catalog| catalog.warnings.clone());
        let executor_warnings = executor.warnings.clone();
        let mut catalog = if discovery_v2 {
            merge_catalogs(cloud, executor)
        } else {
            let mut catalog = cloud.unwrap_or_default();
            catalog.is_partial |= executor.is_partial;
            catalog.entries.extend(executor.entries);
            catalog.warnings.extend(executor.warnings);
            catalog
        };
        catalog.entries.retain_mut(|entry| {
            if !entry.enabled {
                return false;
            }
            entry.sources.retain(|source| source.enabled);
            true
        });
        tracing::debug!(
            discovery_v2,
            ?cloud_skill_count,
            executor_skill_count,
            enabled_skill_count = catalog.entries.len(),
            warning_count = catalog.warnings.len(),
            "prepared step skill catalog"
        );
        Self {
            merged: catalog,
            aliases,
            cloud_warnings,
            executor_warnings,
        }
    }

    pub(crate) fn entries_for(
        &self,
        authority: SkillToolAuthoritySelector,
    ) -> impl Iterator<Item = &SkillCatalogEntry> + Clone {
        self.merged
            .entries
            .iter()
            .filter(move |entry| authority.matches(&entry.authority))
    }

    pub(crate) fn warnings_for(&self, authority: SkillToolAuthoritySelector) -> &[String] {
        match authority {
            SkillToolAuthoritySelector::Cloud => self.cloud_warnings.as_deref().unwrap_or_default(),
            SkillToolAuthoritySelector::Executor => &self.executor_warnings,
        }
    }

    /// Selects one authority from the prepared catalog without consulting thread state.
    pub(crate) fn select_from_catalog(
        &self,
        authority: SkillToolAuthoritySelector,
    ) -> SkillCatalog {
        SkillCatalog {
            is_partial: self.merged.is_partial,
            entries: self.entries_for(authority).cloned().collect(),
            warnings: self.warnings_for(authority).to_vec(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum SkillToolAuthoritySelector {
    Cloud,
    Executor,
}

impl From<SkillToolAuthoritySelector> for SkillSourceKind {
    fn from(selector: SkillToolAuthoritySelector) -> Self {
        match selector {
            SkillToolAuthoritySelector::Cloud => Self::Cloud,
            SkillToolAuthoritySelector::Executor => Self::Executor,
        }
    }
}

impl SkillToolAuthoritySelector {
    pub(crate) fn matches(self, authority: &SkillAuthority) -> bool {
        authority.kind == SkillSourceKind::from(self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CatalogStatus {
    Unavailable,
    Disabled,
    Enabled,
}

pub(crate) fn listed_name(name: &str) -> &str {
    codex_utils_string::take_bytes_at_char_boundary(name, crate::render::MAX_SKILL_NAME_BYTES)
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, schemars::JsonSchema, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum SkillToolAuthority {
    Cloud,
    Executor { id: String },
}

impl SkillToolAuthority {
    pub(crate) fn from_authority(authority: &crate::catalog::SkillAuthority) -> Option<Self> {
        match &authority.kind {
            SkillSourceKind::Cloud if authority.id == codex_mcp::CODEX_APPS_MCP_SERVER_NAME => {
                Some(Self::Cloud)
            }
            SkillSourceKind::Executor => Some(Self::Executor {
                id: authority.id.clone(),
            }),
            SkillSourceKind::Host | SkillSourceKind::Cloud | SkillSourceKind::Custom(_) => None,
        }
    }
}

mod aliases;
pub mod catalog;
mod catalog_delta;
mod catalog_observability;
mod catalog_prompt;
mod catalog_state;
mod config;
mod extension;
mod fragments;
mod host_aliases;
mod host_outcome;
mod host_prompt;
mod host_roots;
mod host_service;
mod host_snapshot;
mod invocation;
mod loader;
mod managed;
mod preparation;
pub mod provider;
mod render;
mod render_observability;
mod required;
mod selection;
mod sources;
mod state;
mod step_state;
mod telemetry;
mod tools;
mod warnings;
mod world_state;
mod world_state_catalogs;

use codex_exec_server::ExecutorFileSystem;
use codex_exec_server::FileSystemSandboxContext;
use codex_extension_api::ExtensionFuture;
use std::sync::Arc;

pub use catalog::merge_catalogs;
pub use config::SkillsExtensionConfig;
pub use extension::install;
pub use extension::install_with_providers;
pub use fragments::SELECTED_SKILL_PROMPT_KIND;
pub use fragments::SelectedSkillContext;
pub use fragments::selected_skill_identity;
pub use host_outcome::SkillLoadOutcome;
pub use host_prompt::HostSkillPrompts;
pub use host_prompt::InjectedHostSkillPrompts;
pub use host_service::HostSkillsLoadInput;
pub use host_service::HostSkillsRequest;
pub use host_service::HostSkillsService;
pub use host_snapshot::HostSkillsSnapshot;
pub use invocation::InvocationType;
pub use invocation::SkillInvocation;
pub use invocation::SkillInvocationLocation;
pub use invocation::detect_implicit_skill_invocation;
pub use managed::ManagedSkills;
pub use managed::TrustedManagedSkillsWorkspace;
pub use provider::ExecutorSkillProvider;
pub use provider::FrozenCloudSkillProvider;
pub use provider::HostSkillProvider;
pub use provider::SkillProvider;
pub use required::EnvironmentSkillRequirements;
pub use required::validate_required_skills;
pub use sources::SkillProviderSource;
pub use sources::SkillProviders;
pub use state::SkillsThreadState;
pub use telemetry::record_plugin_turn_usage;

/// The finalized tool router exposes skills.read on this step and name-only rows are requested.
pub struct PathlessHostSkills;

/// Turn-local rendering input. Host descriptions never describe another authority.
pub struct GroupedSkills {
    pub layout: codex_config::SkillCatalogLayout,
    pub host_descriptions: std::collections::HashMap<(String, Option<String>), String>,
}

/// Sandboxed host skill reads captured for one model step.
pub struct HostSkillsRead {
    pub file_system: Arc<dyn ExecutorFileSystem>,
    pub sandbox: FileSystemSandboxContext,
    pub on_invocation: Box<dyn Fn(SkillInvocation) -> ExtensionFuture<'static, ()> + Send + Sync>,
}

/// Selected environments whose discovery can use a turn-scoped filesystem grant.
pub struct TurnSkillFilesystemGrants {
    pub environment_ids: std::collections::HashSet<String>,
}

/// Recognizes persisted explicit skill prompts without exposing their fragment implementation.
pub fn is_skill_prompt_fragment(text: &str) -> bool {
    <fragments::SkillInstructions as codex_extension_api::ContextualUserFragment>::matches_text(
        text,
    )
}

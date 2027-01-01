use super::PreviousSectionState;
use super::SectionTransition;
use super::WorldStateHash;
use super::WorldStateSection;
use super::WorldStateUpdate;
use crate::context::ContextualUserFragment;
use codex_config::Sourced;
#[cfg(test)]
use codex_core_config::managed_developer_instructions_validation::MAX_MANAGED_DEVELOPER_INSTRUCTIONS_TOKENS;
pub(crate) use codex_core_config::managed_developer_instructions_validation::ManagedDeveloperInstructions;
use codex_core_config::managed_developer_instructions_validation::REMOVAL_NOTICE;
use codex_core_config::managed_developer_instructions_validation::REPLACEMENT_NOTICE;
#[cfg(test)]
use codex_core_config::managed_developer_instructions_validation::validate_managed_developer_instructions;
#[cfg(test)]
use codex_utils_string::approx_bytes_for_tokens;
use serde::Deserialize;
use serde::Serialize;
#[cfg(test)]
use std::io;

/// The managed policy currently visible in retained model history.
#[derive(Clone, Debug)]
pub(crate) struct ManagedDeveloperInstructionsState {
    instructions: Option<ManagedDeveloperInstructions>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ManagedDeveloperInstructionsSnapshot {
    instructions: Option<WorldStateHash>,
}

impl ManagedDeveloperInstructionsState {
    pub(crate) fn new(requirement: Option<&Sourced<String>>) -> Self {
        Self {
            instructions: requirement
                .filter(|requirement| !requirement.value.is_empty())
                .map(|requirement| ManagedDeveloperInstructions {
                    instructions: requirement.value.clone(),
                }),
        }
    }
}

impl WorldStateSection for ManagedDeveloperInstructionsState {
    const ID: &'static str = "managed_developer_instructions";
    type Snapshot = ManagedDeveloperInstructionsSnapshot;

    fn matches_legacy_fragment(role: &str, text: &str) -> bool {
        role == "developer" && ManagedDeveloperInstructions::matches_text(text)
    }

    fn has_retained_fragment_matcher() -> bool {
        true
    }

    fn matches_retained_fragment(role: &str, text: &str) -> bool {
        Self::matches_legacy_fragment(role, text)
    }

    fn render_diff(
        &self,
        previous: PreviousSectionState<'_, Self::Snapshot>,
    ) -> SectionTransition<Self::Snapshot> {
        let current = ManagedDeveloperInstructionsSnapshot {
            instructions: self
                .instructions
                .as_ref()
                .map(WorldStateHash::from_fragment),
        };
        if matches!(previous, PreviousSectionState::Known(previous) if previous == &current) {
            return (None, Vec::new());
        }
        let previous_had_instructions = match previous {
            PreviousSectionState::Absent => false,
            PreviousSectionState::Unknown => true,
            PreviousSectionState::Known(previous) => previous.instructions.is_some(),
        };
        let fragment = match (&self.instructions, previous_had_instructions) {
            (Some(instructions), false) => instructions.clone(),
            (Some(instructions), true) => ManagedDeveloperInstructions {
                instructions: format!("{REPLACEMENT_NOTICE}\n\n{}", instructions.instructions),
            },
            (None, true) => ManagedDeveloperInstructions {
                instructions: REMOVAL_NOTICE.to_string(),
            },
            (None, false) => return (Some(current), Vec::new()),
        };
        (
            Some(current),
            vec![WorldStateUpdate::fragment(fragment).standalone()],
        )
    }
}

#[cfg(test)]
#[path = "managed_developer_instructions_tests.rs"]
mod tests;

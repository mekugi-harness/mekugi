use super::PreviousSectionState;
use super::SectionTransition;
use super::WorldStateSection;
use super::WorldStateUpdate;
use crate::context::DeveloperInstructions;
use crate::mekugi_guidance::TRANSCRIPT_AUTHORING;

/// Recover the built-in guide when resuming a context without it.
pub(crate) struct TranscriptAuthoringState;

impl WorldStateSection for TranscriptAuthoringState {
    const ID: &'static str = "transcript_authoring";
    type Snapshot = bool;

    fn has_retained_fragment_matcher() -> bool {
        true
    }

    fn matches_legacy_fragment(role: &str, text: &str) -> bool {
        Self::matches_retained_fragment(role, text)
    }

    fn matches_retained_fragment(role: &str, text: &str) -> bool {
        // Check the actual text, not just the checkpoint, so a reset or a
        // newly shipped revision of the guide cannot leave Main unguided.
        role == "developer" && text == TRANSCRIPT_AUTHORING
    }

    fn render_diff(
        &self,
        previous: PreviousSectionState<'_, Self::Snapshot>,
    ) -> SectionTransition<Self::Snapshot> {
        match previous {
            PreviousSectionState::Known(true) => (None, Vec::new()),
            // Older builds already emitted the guide without a checkpoint.
            PreviousSectionState::Unknown | PreviousSectionState::Known(false) => {
                (Some(true), Vec::new())
            }
            PreviousSectionState::Absent => (
                Some(true),
                vec![WorldStateUpdate::fragment(DeveloperInstructions::new(
                    TRANSCRIPT_AUTHORING,
                ))],
            ),
        }
    }
}

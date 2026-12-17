use std::path::PathBuf;

use super::PreviousSectionState;
use super::SectionTransition;
use super::WorldStateSection;
use super::WorldStateUpdate;
use crate::context::DeveloperInstructions;
use crate::mekugi_guidance::TRANSCRIPT_AUTHORING;

/// Main's guide carries the path that the runtime uses for this session.
pub(crate) struct TranscriptAuthoringState(String);

impl TranscriptAuthoringState {
    pub(crate) fn new(path: Option<PathBuf>) -> Self {
        let location = path
            .and_then(|path| std::path::absolute(path).ok())
            .and_then(|path| serde_json::to_string(&path).ok())
            .map_or_else(
                || "No task ledger path is available for this session. Do not guess one.".to_string(),
                |path| format!("Use existing filesystem/shell tools on the resolved task ledger path:\n\n    {path}\n\nUse that literal path without expanding environment variables."),
            );
        Self(TRANSCRIPT_AUTHORING.replacen("{{TASK_LEDGER_LOCATION}}", &location, 1))
    }
}

impl WorldStateSection for TranscriptAuthoringState {
    const ID: &'static str = "transcript_authoring";
    type Snapshot = bool;
    const NEEDS_LATEST_FRAGMENT: bool = true;

    fn has_retained_fragment_matcher() -> bool {
        true
    }

    fn matches_legacy_fragment(role: &str, text: &str) -> bool {
        Self::matches_retained_fragment(role, text)
    }

    fn matches_retained_fragment(role: &str, text: &str) -> bool {
        role == "developer" && text.starts_with("## Mekugi transcript authoring (Main)\n")
    }

    fn render_retained_diff(
        &self,
        previous: PreviousSectionState<'_, Self::Snapshot>,
        retained: Option<&str>,
    ) -> SectionTransition<Self::Snapshot> {
        if retained == Some(self.0.as_str()) {
            let checkpoint =
                (!matches!(previous, PreviousSectionState::Known(true))).then_some(true);
            return (checkpoint, Vec::new());
        }
        self.render_diff(previous)
    }

    fn render_diff(
        &self,
        _previous: PreviousSectionState<'_, Self::Snapshot>,
    ) -> SectionTransition<Self::Snapshot> {
        // A stale guide (including one with an unresolved path) does not
        // satisfy a newly opened or resumed session's current context.
        (
            Some(true),
            vec![WorldStateUpdate::fragment(DeveloperInstructions::new(
                self.0.clone(),
            ))],
        )
    }
}

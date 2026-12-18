use super::PreviousSectionState;
use super::SectionTransition;
use super::WorldStateSection;
use super::WorldStateUpdate;
use crate::context::DeveloperInstructions;
use codex_change_history::task_ledger::TaskLedger;

pub(crate) struct TaskLedgerState(String);

impl TaskLedgerState {
    pub(crate) fn new(ledger: &TaskLedger) -> Option<Self> {
        let path = serde_json::to_string(&ledger.base_path()).ok()?;
        Some(Self(
            include_str!("../../mekugi_guidance/task_ledger.md").replacen(
                "{{TASK_LEDGER_PATH}}",
                &path,
                1,
            ),
        ))
    }
}

impl WorldStateSection for TaskLedgerState {
    const ID: &'static str = "task_ledger_declaration";
    const NEEDS_LATEST_FRAGMENT: bool = true;
    type Snapshot = bool;

    fn has_retained_fragment_matcher() -> bool {
        true
    }

    fn matches_legacy_fragment(role: &str, text: &str) -> bool {
        Self::matches_retained_fragment(role, text)
    }

    fn matches_retained_fragment(role: &str, text: &str) -> bool {
        role == "developer" && text.starts_with("## Mekugi task ledger (Main)\n")
    }

    fn render_retained_diff(
        &self,
        previous: PreviousSectionState<'_, Self::Snapshot>,
        retained: Option<&str>,
    ) -> SectionTransition<Self::Snapshot> {
        if retained == Some(self.0.as_str()) {
            return (
                (!matches!(previous, PreviousSectionState::Known(true))).then_some(true),
                Vec::new(),
            );
        }
        self.render_diff(previous)
    }

    fn render_diff(
        &self,
        _previous: PreviousSectionState<'_, Self::Snapshot>,
    ) -> SectionTransition<Self::Snapshot> {
        (
            Some(true),
            vec![WorldStateUpdate::fragment(DeveloperInstructions::new(
                self.0.clone(),
            ))],
        )
    }
}

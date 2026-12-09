//! Report the frozen critical path over the same interval as the turn profile.

use super::TurnProfileState;
use super::duration_to_u64_ms;
use crate::turn_timing::IncompleteReason;
use crate::turn_timing::TurnCriticalPath;
use crate::turn_timing::TurnCriticalPathDurations;
use std::time::Instant;

pub(super) fn completed_critical_path(state: &TurnProfileState, end: Instant) -> TurnCriticalPath {
    if !state.capture_enabled {
        return TurnCriticalPath::Disabled;
    }
    let (Some(path), Some(start)) = (&state.path, state.started_at) else {
        let mut reasons = state.incomplete_reasons.clone();
        if state.started_at.is_none() && !reasons.contains(&IncompleteReason::MissingTurnStart) {
            reasons.push(IncompleteReason::MissingTurnStart);
        }
        if reasons.is_empty() {
            reasons.push(IncompleteReason::Unclassified);
        }
        return TurnCriticalPath::Incomplete(reasons);
    };
    let totals = path.durations(start, end);
    TurnCriticalPath::Complete(TurnCriticalPathDurations {
        duration_ms: duration_to_u64_ms(end.saturating_duration_since(start)),
        inference_ms: duration_to_u64_ms(totals.sampling.saturating_add(totals.compaction)),
        sampling_ms: duration_to_u64_ms(totals.sampling),
        compaction_ms: duration_to_u64_ms(totals.compaction),
        auto_review_ms: duration_to_u64_ms(totals.auto_review),
        auto_review_overhead_ms: totals.auto_review_overhead.map(duration_to_u64_ms),
        user_wait_ms: duration_to_u64_ms(totals.user_wait),
        tools_ms: duration_to_u64_ms(totals.tools),
        overhead_ms: duration_to_u64_ms(totals.overhead),
        unknown_ms: duration_to_u64_ms(totals.unknown),
    })
}

//! One native app-server launch owns these counters. No history replay or host reflection.
use codex_protocol::feature_use::{FeatureUseCounts, FeatureUseEvent, FeatureUseFact};
use std::collections::{BTreeMap, HashSet};
use std::mem::{Discriminant, discriminant};

#[derive(Default)]
pub(crate) struct FeatureUse {
    counts: BTreeMap<String, FeatureUseCounts>,
    pending: BTreeMap<String, FeatureUseCounts>,
    receipts: HashSet<(String, String, Discriminant<FeatureUseEvent>)>,
}

impl FeatureUse {
    pub(crate) fn record(&mut self, recipient: String, fact: FeatureUseFact) {
        // A late abort can repeat a committed reset with a canceled disposition.
        // Self-reset completion and failure share one terminal receipt; BTW's
        // independent dispatch/rejection/failure facts still keep separate keys.
        let kind = match &fact.event {
            FeatureUseEvent::SelfResetCompleted | FeatureUseEvent::SelfResetFailed => {
                discriminant(&FeatureUseEvent::SelfResetCompleted)
            }
            event => discriminant(event),
        };
        if !self
            .receipts
            .insert((fact.thread_id.clone(), fact.operation, kind))
        {
            return;
        }
        // One admission decision for both views. Draining a turn never resets launch totals.
        Self::apply(
            self.pending.entry(recipient).or_default(),
            fact.event.clone(),
        );
        Self::apply(self.counts.entry(fact.thread_id).or_default(), fact.event);
    }

    pub(crate) fn take_pending(&mut self, thread: &str) -> FeatureUseCounts {
        self.pending.remove(thread).unwrap_or_default()
    }

    fn apply(counts: &mut FeatureUseCounts, event: FeatureUseEvent) {
        match event {
            FeatureUseEvent::OutputDeduplicated { bytes, tokens } => {
                counts.output_deduplication_bytes += bytes;
                counts.output_deduplication_tokens += tokens;
            }
            FeatureUseEvent::Invocations { counts: delta } => {
                for (key, n) in delta {
                    *counts.invocations.entry(key).or_default() += n;
                }
            }
            FeatureUseEvent::ResetCompleted => counts.compactions += 1,
            FeatureUseEvent::SelfResetRequested { preload } => {
                counts.self_compactions += 1;
                counts.compaction_preloads += u64::from(preload);
            }
            FeatureUseEvent::SelfResetCompleted => counts.self_compactions_completed += 1,
            FeatureUseEvent::SelfResetFailed => counts.self_compaction_failures += 1,
            FeatureUseEvent::ChildAdmitted { preload, sources } => {
                counts.spawns += 1;
                counts.spawn_preloads += u64::from(preload);
                counts.spawn_sources += u64::from(sources);
                counts.assignment_sources += u64::from(sources);
            }
            FeatureUseEvent::PreloadRejected => counts.preload_rejections += 1,
            FeatureUseEvent::FinalDelivered { changes } => {
                counts.finals += 1;
                counts.completion_changes += u64::from(changes);
            }
            FeatureUseEvent::MessageAccepted { sources, btw } => {
                counts.messages += 1;
                counts.message_sources += u64::from(sources);
                counts.side_questions += u64::from(btw);
            }
            FeatureUseEvent::SideQuestionRejected => counts.side_question_rejections += 1,
            FeatureUseEvent::SideQuestionFailed => counts.side_question_failures += 1,
            FeatureUseEvent::WaitStarted { all, progress } => {
                counts.waits += 1;
                counts.all_waits += u64::from(all);
                counts.progress_waits += u64::from(progress);
            }
            FeatureUseEvent::ProgressDelivered => counts.progress_yields += 1,
            FeatureUseEvent::AssignmentDelivered { sources } => {
                counts.followups += 1;
                counts.followup_sources += u64::from(sources);
                counts.assignment_sources += u64::from(sources);
            }
            FeatureUseEvent::ReloadSourcesFailed { count } => {
                counts.reload_source_failures += count;
            }
            FeatureUseEvent::FigureHelpUsed {
                index,
                by_type,
                unknown,
            } => {
                counts.figure_help_calls += index + by_type + unknown;
                counts.figure_help_index += index;
                counts.figure_help_by_type += by_type;
                counts.figure_help_unknown += unknown;
            }
            FeatureUseEvent::FigureObserved {
                valid,
                rejected,
                retained,
                omitted,
                receipts_omitted,
                reports,
            } => {
                counts.figure_calls += valid + rejected;
                counts.figure_valid += valid;
                counts.figure_rejected += rejected;
                counts.figure_retained += retained;
                counts.figure_omitted += omitted;
                counts.figure_receipts_omitted += receipts_omitted;
                counts.figure_reports += reports;
            }
            FeatureUseEvent::AsyncQuestionsObserved {
                questions,
                preview_text_options,
                preview_figure_options,
            } => {
                counts.async_question_requests += 1;
                counts.async_questions += questions;
                counts.async_preview_text_options += preview_text_options;
                counts.async_preview_figure_requests += u64::from(preview_figure_options > 0);
                counts.async_preview_figure_options += preview_figure_options;
            }
            FeatureUseEvent::AsyncPreviewFigureRejected => {
                counts.async_preview_figure_rejected_requests += 1;
            }
        }
    }

    pub(crate) fn read(&self, threads: Vec<String>) -> BTreeMap<String, FeatureUseCounts> {
        threads
            .into_iter()
            .map(|thread| {
                let counts = self.counts.get(&thread).cloned().unwrap_or_default();
                (thread, counts)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_facts_count_once_for_the_initiating_actor() {
        let mut features = FeatureUse::default();
        let events = [
            FeatureUseEvent::ResetCompleted,
            FeatureUseEvent::SelfResetRequested { preload: true },
            FeatureUseEvent::SelfResetCompleted,
            FeatureUseEvent::SelfResetFailed,
            FeatureUseEvent::ChildAdmitted {
                preload: true,
                sources: true,
            },
            FeatureUseEvent::PreloadRejected,
            FeatureUseEvent::FinalDelivered { changes: true },
            FeatureUseEvent::MessageAccepted {
                sources: true,
                btw: true,
            },
            FeatureUseEvent::SideQuestionRejected,
            FeatureUseEvent::SideQuestionFailed,
            FeatureUseEvent::WaitStarted {
                all: true,
                progress: true,
            },
            FeatureUseEvent::ProgressDelivered,
            FeatureUseEvent::AssignmentDelivered { sources: true },
            FeatureUseEvent::OutputDeduplicated {
                bytes: 512,
                tokens: 128,
            },
            FeatureUseEvent::ReloadSourcesFailed { count: 2 },
            FeatureUseEvent::FigureHelpUsed {
                index: 1,
                by_type: 2,
                unknown: 1,
            },
            FeatureUseEvent::FigureObserved {
                valid: 18,
                rejected: 1,
                retained: 16,
                omitted: 2,
                receipts_omitted: 3,
                reports: 1,
            },
            FeatureUseEvent::AsyncQuestionsObserved {
                questions: 2,
                preview_text_options: 1,
                preview_figure_options: 3,
            },
            FeatureUseEvent::AsyncPreviewFigureRejected,
            FeatureUseEvent::Invocations {
                counts: [("helper.mcat".into(), 2)].into(),
            },
        ];
        for (operation, event) in events.into_iter().enumerate() {
            let fact = FeatureUseFact {
                thread_id: "actor".into(),
                operation: operation.to_string(),
                event,
            };
            features.record("recipient".into(), fact.clone());
            features.record("recipient".into(), fact);
        }
        // Abort cleanup cannot turn an already committed completion into failure.
        features.record(
            "recipient".into(),
            FeatureUseFact {
                thread_id: "actor".into(),
                operation: "2".into(),
                event: FeatureUseEvent::SelfResetFailed,
            },
        );
        let expected = FeatureUseCounts {
            invocations: [("helper.mcat".into(), 2)].into(),
            output_deduplication_bytes: 512,
            output_deduplication_tokens: 128,
            compactions: 1,
            self_compactions: 1,
            compaction_preloads: 1,
            spawns: 1,
            spawn_preloads: 1,
            preload_rejections: 1,
            finals: 1,
            completion_changes: 1,
            messages: 1,
            side_questions: 1,
            side_question_rejections: 1,
            side_question_failures: 1,
            waits: 1,
            all_waits: 1,
            progress_waits: 1,
            progress_yields: 1,
            assignment_sources: 2,
            message_sources: 1,
            self_compactions_completed: 1,
            self_compaction_failures: 1,
            reload_source_failures: 2,
            followups: 1,
            spawn_sources: 1,
            followup_sources: 1,
            figure_help_calls: 4,
            figure_help_index: 1,
            figure_help_by_type: 2,
            figure_help_unknown: 1,
            figure_calls: 19,
            figure_valid: 18,
            figure_rejected: 1,
            figure_retained: 16,
            figure_omitted: 2,
            figure_receipts_omitted: 3,
            figure_reports: 1,
            async_question_requests: 1,
            async_questions: 2,
            async_preview_text_options: 1,
            async_preview_figure_requests: 1,
            async_preview_figure_options: 3,
            async_preview_figure_rejected_requests: 1,
        };
        assert_eq!(features.take_pending("recipient"), expected);
        assert_eq!(
            features.take_pending("recipient"),
            FeatureUseCounts::default()
        );
        assert_eq!(features.take_pending("actor"), FeatureUseCounts::default());
        for _ in 0..2 {
            let snapshot = features.read(vec!["actor".into(), "recipient".into()]);
            assert_eq!(snapshot["actor"], expected);
            assert_eq!(snapshot["recipient"], FeatureUseCounts::default());
        }
        // A new native launch has no counters to replay from previous sessions.
        assert_eq!(
            FeatureUse::default().read(vec!["actor".into()])["actor"],
            FeatureUseCounts::default()
        );
    }
}

//! Owns synchronous review orchestration, reporting and outcome accounting.
//! The host binds the original action, captures evidence and enforces authorization.
//! Async approvals can return while cancelled attempts finish under the parent's task tracker.

use crate::GuardianReviewAnalyticsResult;
use crate::GuardianReviewError;
use crate::GuardianReviewOutcome;
use crate::GuardianReviewSessionLimits;
use crate::ReviewDeadline;
use crate::ReviewDenials;
use crate::ReviewReport;
use crate::ReviewRequest;
use codex_extension_api::ExtensionFuture;
use codex_extension_api::SynchronousApprovalReviewer;
use codex_protocol::approvals::GuardianReviewReason;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::protocol::CodexErrorInfo;
use codex_protocol::protocol::ErrorEvent;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::GuardianAssessmentEvent;
use codex_protocol::protocol::GuardianAssessmentOutcome;
use codex_protocol::protocol::ReviewDecision;
use codex_protocol::protocol::WarningEvent;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::AtomicI64;
use std::sync::atomic::Ordering;
use tokio_util::sync::CancellationToken;

/// Operations bound to one immutable action and its issuing context.
/// Hosts validate authority, publish supplied events and interrupt only the selected turn;
/// they do not select Guardian outcomes, retry policy or reporting effects.
/// Clones retain the same action and context. A cancelled attempt may keep its host and
/// prepared state alive under the parent's task tracker after approval returns.
pub trait ReviewHost: Clone + Send + Sync + 'static {
    type Prepared: Send + Sync + 'static;
    /// Evidence captured for one completed assessment, never reused by another attempt.
    type Evidence: Send + 'static;
    /// Returns the target's rules, or no evidence when they cannot be resolved.
    fn permissions(&self) -> Option<codex_guardian_context::PermissionContext>;
    /// Captures the turn currently servicing reviews, which may differ from a yielded cell's origin.
    fn servicing_turn(&self) -> impl Future<Output = Option<(String, Arc<ModelInfo>)>> + Send;
    /// Returns the owning turn and optional target item after validating the action.
    fn validate_action(&self) -> Result<(&str, Option<&str>), ReviewDecision>;
    /// Prepares evidence and accounting, with a client event only for supported actions.
    fn prepare(
        &self,
        approval_id: &str,
        reason: GuardianReviewReason,
        deadline: ReviewDeadline,
        cancellation: &CancellationToken,
    ) -> impl Future<Output = Result<(Self::Prepared, ReviewReport), ReviewDecision>> + Send;
    /// Captures fresh authorization evidence and rejects stale approvals for each attempt.
    fn attempt(
        &self,
        prepared: &Self::Prepared,
        deadline: ReviewDeadline,
        cancellation: &CancellationToken,
    ) -> impl Future<
        Output = (
            GuardianReviewOutcome,
            GuardianReviewAnalyticsResult,
            Option<Self::Evidence>,
        ),
    > + Send;
    /// Revalidates the original action and history lifetime before using cached approval.
    fn cached_approval_is_current(
        &self,
        prepared: &Self::Prepared,
    ) -> impl Future<Output = bool> + Send;
    fn emit(&self, event: EventMsg) -> impl Future<Output = ()> + Send;
    fn record_evidence(
        &self,
        prepared: &Self::Prepared,
        evidence: Self::Evidence,
        event: &GuardianAssessmentEvent,
    ) -> impl Future<Output = ()> + Send;
    fn interrupt(
        &self,
        turn_id: &str,
        warning: EventMsg,
        error: ErrorEvent,
    ) -> impl Future<Output = ()> + Send;
}

impl<H: ReviewHost> SynchronousApprovalReviewer for ReviewRequest<'_, H> {
    #[tracing::instrument(
        name = "guardian_review",
        level = "debug",
        skip_all,
        fields(
            review_id = self.approval_id,
            thread_id = %self.thread_id,
            tool_call_id = self.tool_call_id,
        )
    )]
    fn review<'a>(
        &'a self,
        reason: GuardianReviewReason,
        async_approval: Option<ExtensionFuture<'a, ()>>,
    ) -> ExtensionFuture<'a, Option<ReviewDecision>> {
        Box::pin(async move {
            let deadline = ReviewDeadline::from_timeout(self.timeout);
            let (prepared, report) = match self
                .host
                .prepare(self.approval_id, reason, deadline, &self.cancellation)
                .await
            {
                Ok(prepared) => prepared,
                Err(decision) => return Some(decision),
            };
            if let Some(event) = report.started_event() {
                self.host.emit(EventMsg::GuardianAssessment(event)).await;
            }
            let prepared = Arc::new(prepared);
            let cancellation = self.cancellation.child_token();
            let attempts = Arc::new(AtomicI64::new(/*v*/ 0));
            let mut review = Box::pin({
                let host = self.host.clone();
                let prepared = Arc::clone(&prepared);
                let cancellation = cancellation.clone();
                let attempts = Arc::clone(&attempts);
                async move {
                    crate::run_with_retry(
                        GuardianReviewSessionLimits {
                            max_attempts: crate::MAX_REVIEW_ATTEMPTS,
                            deadline,
                        },
                        Some(&cancellation),
                        |deadline| {
                            attempts.fetch_add(/*val*/ 1, Ordering::Relaxed);
                            host.attempt(&prepared, deadline, &cancellation)
                        },
                    )
                    .await
                }
            });
            let (outcome, analytics, evidence) = if let Some(async_approval) = async_approval {
                let validate = async || {
                    if !self.host.cached_approval_is_current(&prepared).await
                        || self.cancellation.is_cancelled()
                    {
                        return Some(GuardianReviewOutcome::Error(GuardianReviewError::Cancelled));
                    }
                    if deadline.is_elapsed() {
                        return Some(GuardianReviewOutcome::Error(GuardianReviewError::Timeout));
                    }
                    // A model switch invalidates only the score. Let the original review finish.
                    self.thread_store
                        .is_current(&self.model)
                        .then_some(GuardianReviewOutcome::CachedApproval)
                };
                let validated_approval = async {
                    async_approval.await;
                    validate().await
                };
                tokio::select! {
                    biased;
                    result = &mut review => result,
                    Some(mut outcome) = validated_approval => {
                        cancellation.cancel();
                        let analytics = if let Some(runtime) = self.thread_store.get::<crate::ReviewerTasks>() {
                            // Keep driving the same attempt: its pool reservation stays held
                            // until it drains, and parent shutdown joins the tracked cleanup.
                            runtime.tasks.spawn(async move { let _ = review.await; });
                            // Final session and usage metadata are not available yet.
                            GuardianReviewAnalyticsResult {
                                attempt_count: attempts.load(Ordering::Relaxed),
                                ..GuardianReviewAnalyticsResult::without_session()
                            }
                        } else {
                            // Inline cleanup can invalidate a previously valid approval.
                            let (_, analytics, _) = review.await;
                            if matches!(outcome, GuardianReviewOutcome::CachedApproval) {
                                outcome = validate().await.unwrap_or(
                                    GuardianReviewOutcome::Error(GuardianReviewError::Cancelled),
                                );
                            }
                            analytics
                        };
                        (outcome, analytics, None)
                    }
                }
            } else {
                review.await
            };
            let completed_at_ms = crate::now_unix_millis();
            let cached_approval = matches!(outcome, GuardianReviewOutcome::CachedApproval);
            let completed = report.complete(
                outcome,
                &self.model,
                self.require_guardian,
                analytics,
                completed_at_ms.try_into().unwrap_or_default(),
            );
            tracing::event!(
                target: "codex_otel.log_only",
                tracing::Level::INFO,
                event.name = "codex.guardian_probe_comparison",
                stage = "sync_guardian",
                thread_id = %self.thread_id,
                turn_id = self.turn_id,
                call_id = self.tool_call_id,
                review_id = self.approval_id,
                model = self.model.slug.as_str(),
                guardian_context_mode = completed.analytics.guardian_context_mode.unwrap_or("not_reported"),
                sync_outcome = if cached_approval { "async_approval" } else if completed.assessment_outcome.is_some() { "completed" } else { "failure" },
                sync_decision = match completed.assessment_outcome {
                    Some(GuardianAssessmentOutcome::Allow) => "allow",
                    Some(GuardianAssessmentOutcome::Deny) => "deny",
                    None => "not_reported",
                },
                failure_reason = ?completed.analytics.failure_reason,
                "Guardian probe comparison"
            );
            if let Some(message) = completed.warning {
                self.host
                    .emit(EventMsg::GuardianWarning(WarningEvent { message }))
                    .await;
            }
            if completed.assessment_outcome.is_some()
                && let Some(evidence) = evidence
                && let Some(event) = &completed.event
            {
                self.host.record_evidence(&prepared, evidence, event).await;
            }
            if let Some(event) = completed.event {
                self.host.emit(EventMsg::GuardianAssessment(event)).await;
            }
            if cached_approval {
                return Some(self.cached_approval().await);
            }
            if let Some((turn_id, model)) = self.host.servicing_turn().await {
                let denials = ReviewDenials::for_thread(self.thread_store);
                if completed.assessment_outcome == Some(GuardianAssessmentOutcome::Deny) {
                    if let Some(message) = denials.record_denial(&turn_id, &model).await {
                        // The denial window returns a warning only once per turn.
                        self.host
                            .interrupt(
                                &turn_id,
                                EventMsg::GuardianWarning(WarningEvent {
                                    message: message.clone(),
                                }),
                                ErrorEvent {
                                    message,
                                    codex_error_info: Some(CodexErrorInfo::TooManyDenials),
                                    rejected_audio_file_ids: Vec::new(),
                                    misalignment: None,
                                },
                            )
                            .await;
                    }
                } else {
                    denials.record_non_denial(&turn_id).await;
                }
            }
            completed.decision
        })
    }
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;

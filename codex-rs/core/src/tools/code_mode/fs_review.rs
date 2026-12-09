use std::sync::Arc;

use codex_guardian_reviewer::GuardianApprovalRequestSource;
use codex_protocol::config_types::ApprovalsReviewer;
use codex_protocol::protocol::AskForApproval;
use codex_protocol::protocol::ReviewDecision;
use tokio_util::sync::CancellationToken;

use crate::guardian::GuardianApprovalRequest;
use crate::guardian::GuardianReviewOptions;
use crate::guardian::new_guardian_review_id;
use crate::guardian::spawn_approval_decision;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::tools::sandboxing::ApprovalRequestReasons;

/// Authorizes only removal of the directory held by the issuing executor.
#[tracing::instrument(level = "debug", skip_all)]
pub(super) async fn approve_external_tree(
    session: &Arc<Session>,
    step: &Arc<StepContext>,
    call_id: &str,
    canonical_path: &str,
    cancellation: &CancellationToken,
) -> Result<(), String> {
    let environment = step
        .environments
        .primary()
        .ok_or("directory removal has no executor")?;
    let request = GuardianApprovalRequest::ExternalTreeRemoval {
        id: call_id.to_owned(),
        environment_id: environment.selection.environment_id.clone(),
        canonical_path: canonical_path.to_owned(),
    };
    let review_cancel = cancellation.child_token();
    let _cancel_on_drop = review_cancel.clone().drop_guard();
    let decision = spawn_approval_decision(
        Arc::clone(session),
        step,
        new_guardian_review_id(),
        request,
        ApprovalRequestReasons::default(),
        GuardianReviewOptions {
            require_guardian: true,
            require_synchronous_review: true,
            plugin_attribution_override: None,
            approval_request_source: GuardianApprovalRequestSource::MainTurn,
            external_cancel: Some(review_cancel),
        },
    )
    .await
    .map_err(|_| "automatic directory removal review did not complete")?;
    match decision {
        Some(ReviewDecision::Approved) => {}
        Some(ReviewDecision::Denied { rejection, .. }) => return Err(rejection),
        Some(ReviewDecision::Abort) => {
            return Err("directory removal review was cancelled".to_owned());
        }
        Some(ReviewDecision::TimedOut) => {
            return Err("directory removal review timed out".to_owned());
        }
        _ => return Err("directory removal requires explicit automatic approval".to_owned()),
    }
    // This confirms a destructive operation within existing permissions.
    // Granular sandbox escalation and exec-policy rule settings do not apply.
    if step.settings.approval_policy() != AskForApproval::Never
        && step.settings.approvals_reviewer() == ApprovalsReviewer::User
    {
        let path = serde_json::Value::String(canonical_path.to_owned());
        match session
            .request_file_change_approval(
                &step.turn,
                call_id,
                format!("Recursively remove {path} and its contents?"),
                cancellation,
            )
            .await
        {
            ReviewDecision::Approved => {}
            ReviewDecision::Denied { rejection, .. } => return Err(rejection),
            _ => return Err("directory removal was not approved by the user".to_owned()),
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "fs_review_tests.rs"]
mod tests;

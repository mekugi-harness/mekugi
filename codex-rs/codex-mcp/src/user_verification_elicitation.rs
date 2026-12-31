//! Routes device verification directly to the app, outside automated approval policy.

use super::*;

pub(super) async fn route(
    _router: ElicitationRequestRouter,
    _events: Option<Sender<Event>>,
    _authority: Option<ElicitationAuthority>,
    _server_key: McpServerKey,
    _request: ElicitationRequest,
) -> Result<ElicitationResponse> {
    Ok(ElicitationResponse {
        action: ElicitationAction::Cancel,
        content: None,
        meta: Some(codex_rmcp_client::UserVerificationReason::ApprovalUnavailable.into_meta()),
    })
}

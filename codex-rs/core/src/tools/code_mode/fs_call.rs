//! Run the cell's filesystem callback on its originating turn executor.

use std::sync::Arc;

use codex_file_system::AgentFsRequest;
use codex_file_system::AgentFsResult;
use serde_json::Value;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::fs_review::approve_external_tree;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::tools::handlers::resolve_tool_environment;

#[tracing::instrument(skip_all)]
pub(super) async fn execute(
    session: Arc<Session>,
    step: Arc<StepContext>,
    call_id: String,
    input: Option<Value>,
    cancellation: CancellationToken,
) -> Result<Value, String> {
    let op = serde_json::from_value(input.unwrap_or(Value::Null))
        .map_err(|err| format!("invalid fs call: {err}"))?;
    let environment =
        resolve_tool_environment(&step.environments, None).map_err(|err| err.to_string())?;
    let grants = step
        .turn
        .granted_permissions(&environment.selection.environment_id);
    let request = AgentFsRequest {
        op,
        sandbox: environment.sandbox_context(grants),
        session_id: session.session_id(),
    };
    let filesystem = environment.environment().get_filesystem();
    let operation = async {
        let result = filesystem
            .agent_fs(request)
            .await
            .map_err(|err| err.to_string())?;
        let result = match result {
            AgentFsResult::Review { path, pending } => {
                if let Err(message) =
                    approve_external_tree(&session, &step, &call_id, &path, &cancellation).await
                {
                    return Ok(json!({"error": {"code": "EACCES", "message": message}}));
                }
                pending.await.map_err(|err| err.to_string())?
            }
            other => other,
        };
        match result {
            AgentFsResult::Done { value } => Ok(json!({ "value": value })),
            AgentFsResult::Error(error) => Ok(json!({ "error": error })),
            AgentFsResult::Review { .. } => {
                Err("executor requested another review for an admitted fs call".to_owned())
            }
        }
    };
    tokio::select! {
        biased;
        _ = cancellation.cancelled() => Err("fs call cancelled".to_owned()),
        response = operation => response,
    }
}

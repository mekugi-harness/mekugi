//! Run the cell's filesystem callback on its originating turn executor.

use std::sync::Arc;

use codex_change_history::CapturedEvidence;
use codex_code_mode::CellId;
use codex_file_system::AgentFsRequest;
use codex_file_system::AgentFsResult;
use codex_protocol::items::FileChangeItem;
use codex_protocol::items::TurnItem;
use codex_protocol::protocol::ChangesUpdatedEvent;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::ItemCompletedEvent;
use codex_protocol::protocol::PatchApplyStatus;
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
    cell_id: CellId,
    call_id: String,
    input: Option<Value>,
    cancellation: CancellationToken,
) -> Result<Value, String> {
    let op: codex_file_system::AgentFsOp = serde_json::from_value(input.unwrap_or(Value::Null))
        .map_err(|err| format!("invalid fs call: {err}"))?;
    let is_write = matches!(op, codex_file_system::AgentFsOp::WriteFile { .. });
    let is_rename = matches!(op, codex_file_system::AgentFsOp::Rename { .. });
    let environment =
        resolve_tool_environment(&step.environments, None).map_err(|err| err.to_string())?;
    let grants = step
        .turn
        .granted_permissions(&environment.selection.environment_id);
    let capture = !matches!(op, codex_file_system::AgentFsOp::ReadFile { .. });
    let receipt = capture
        .then(|| environment.cwd().to_abs_path())
        .transpose()
        .map_err(|err| err.to_string())?
        .map(|cwd| {
            crate::change_evidence::Operation::start(
                &session,
                &step,
                call_id.clone(),
                codex_change_history::ChangeSourceKind::AgentFs,
                cwd.into_path_buf(),
            )
        });
    let request = AgentFsRequest {
        capture,
        op,
        sandbox: environment.sandbox_context(grants),
        session_id: session.session_id(),
    };
    let filesystem = environment.environment().get_filesystem();
    if cancellation.is_cancelled() {
        return Err("fs call cancelled".into());
    }
    let result = run(&cancellation, filesystem.agent_fs(request)).await;
    let result = match result {
        Ok(AgentFsResult::Review { path, pending }) => {
            if let Err(message) =
                approve_external_tree(&session, &step, &call_id, &path, &cancellation).await
            {
                return Ok(json!({"error": {"code": "EACCES", "message": message}}));
            }
            if cancellation.is_cancelled() {
                return Err("fs call cancelled".into());
            }
            run(&cancellation, pending).await
        }
        other => other,
    };

    // Cancellation drops the helper, not its filesystem effects. Without a
    // confirmed result, an admitted mutation must not look safe to rewind.
    let (result, evidence) = match result {
        Ok(AgentFsResult::Captured { result, evidence }) => (Ok(*result), Some(evidence)),
        Err(err) => {
            let evidence = CapturedEvidence {
                files: Vec::new(),
                incomplete: Some(format!("Filesystem outcome unconfirmed: {err}")),
                unchanged: Vec::new(),
            };
            (Err(err), Some(evidence))
        }
        other => (other, None),
    };
    let is_ok_done = matches!(result, Ok(AgentFsResult::Done { .. }));
    if let (Some(receipt), Some(evidence)) = (receipt, evidence) {
        let workspace_root = receipt.metadata.workspace_root.clone();
        let unchanged = evidence.unchanged.clone();
        let publication = tokio::task::spawn_blocking(move || receipt.publish(evidence)).await;
        match publication
            .map_err(|err| err.to_string())
            .and_then(|r| r.map_err(|err| err.to_string()))
        {
            Ok(Some(record)) => {
                session
                    .services
                    .code_mode_service
                    .record_fs_record(&cell_id, is_rename, &record);
                if record.files.iter().any(|file| file.coverage.is_complete()) {
                    session
                        .send_event(
                            &step.turn,
                            EventMsg::ItemCompleted(ItemCompletedEvent {
                                thread_id: session.thread_id,
                                turn_id: record.metadata.turn_id,
                                item: TurnItem::FileChange(FileChangeItem {
                                    id: record.metadata.call_id,
                                    // Review reads the original capture by this item ID.
                                    changes: Default::default(),
                                    status: Some(PatchApplyStatus::Completed),
                                    auto_approved: None,
                                    stdout: None,
                                    stderr: None,
                                }),
                                content_token_count: None,
                                started_at_ms: record.started_at_ms,
                                completed_at_ms: crate::turn_timing::now_unix_timestamp_ms(),
                            }),
                        )
                        .await;
                }
                session
                    .send_event(
                        &step.turn,
                        EventMsg::ChangesUpdated(ChangesUpdatedEvent {
                            thread_id: session.thread_id,
                        }),
                    )
                    .await;
            }
            Ok(None) => {
                if is_write && is_ok_done && !unchanged.is_empty() {
                    session.services.code_mode_service.record_fs_unchanged(
                        &cell_id,
                        &unchanged,
                        Some(&workspace_root),
                    );
                }
            }
            Err(message) => {
                session
                    .send_event(
                        &step.turn,
                        EventMsg::Warning(codex_protocol::protocol::WarningEvent {
                            message: format!("Could not save filesystem evidence: {message}"),
                        }),
                    )
                    .await;
            }
        }
    }
    match result? {
        AgentFsResult::Done { value } => Ok(json!({ "value": value })),
        AgentFsResult::Error(error) => Ok(json!({ "error": error })),
        AgentFsResult::Captured { .. } | AgentFsResult::Review { .. } => {
            Err("invalid terminal fs result".into())
        }
    }
}

async fn run(
    cancellation: &CancellationToken,
    execution: impl Future<Output = std::io::Result<AgentFsResult>>,
) -> Result<AgentFsResult, String> {
    cancellation
        .run_until_cancelled(execution)
        .await
        .ok_or_else(|| "fs call cancelled".to_owned())?
        .map_err(|err| err.to_string())
}

//! Run the cell's filesystem callback on its originating turn executor.

use std::path::Path;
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
    let input = input.unwrap_or(Value::Null);
    let environment =
        resolve_tool_environment(&step.environments, None).map_err(|err| err.to_string())?;
    let cwd_uri = environment.cwd().clone();
    let local_cwd = cwd_uri
        .to_abs_path()
        .ok()
        .map(codex_utils_absolute_path::AbsolutePathBuf::into_path_buf);

    // A skipped transform has a receipt but no filesystem operation or saved evidence.
    if input["op"] == "recordUnchanged" {
        let path = input["path"]
            .as_str()
            .ok_or("invalid unchanged fs path")?
            .to_owned();
        let (paths, keys) = tokio::task::spawn_blocking({
            let cwd = local_cwd.clone();
            move || {
                let paths = [path];
                let keys =
                    super::fs_receipt::collect_unchanged_mutated_keys(&paths, cwd.as_deref());
                (paths, keys)
            }
        })
        .await
        .map_err(|err| err.to_string())?;
        if cancellation.is_cancelled() {
            return Err("fs call cancelled".into());
        }
        session.services.code_mode_service.record_fs_unchanged(
            &cell_id,
            &paths,
            local_cwd.as_deref(),
            keys,
        );
        return Ok(json!({ "value": null }));
    }
    let decoding = TextDecoding::of(&input);
    let op: codex_file_system::AgentFsOp =
        serde_json::from_value(input).map_err(|err| format!("invalid fs call: {err}"))?;
    let read_path = match &op {
        codex_file_system::AgentFsOp::ReadFile { path } => Some(path.clone()),
        _ => None,
    };
    let is_write = matches!(op, codex_file_system::AgentFsOp::WriteFile { .. });
    let mutated_paths: Vec<String> = match &op {
        codex_file_system::AgentFsOp::WriteFile { path, .. }
        | codex_file_system::AgentFsOp::Rm { path, .. }
        | codex_file_system::AgentFsOp::Mkdir { path, .. }
        | codex_file_system::AgentFsOp::Chmod { path, .. } => vec![path.clone()],
        codex_file_system::AgentFsOp::Rename { old_path, new_path } => {
            vec![old_path.clone(), new_path.clone()]
        }
        codex_file_system::AgentFsOp::CopyFile { dest, .. } => vec![dest.clone()],
        codex_file_system::AgentFsOp::ReadFile { .. } => Vec::new(),
    };
    let is_rename = matches!(op, codex_file_system::AgentFsOp::Rename { .. });
    let read_started_at_ms = read_path
        .as_ref()
        .map(|_| crate::turn_timing::now_unix_timestamp_ms());
    let grants = step
        .turn
        .granted_permissions(&environment.selection.environment_id);
    let capture = read_path.is_none();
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
    let result = match (result, decoding, &read_path) {
        (Ok(AgentFsResult::MalformedText { .. }), TextDecoding::Strict, Some(path)) => {
            return Ok(json!({ "error": invalid_utf8_error(path) }));
        }
        (Ok(AgentFsResult::MalformedText { lossy }), _, _) => {
            Ok(AgentFsResult::Done { value: Some(lossy) })
        }
        (other, _, _) => other,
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
    if is_ok_done {
        if let Some(path) = read_path {
            let cwd_uri = cwd_uri.clone();
            let local_cwd = local_cwd.clone();
            if let Ok(prepared) = tokio::task::spawn_blocking(move || {
                super::fs_receipt::prepare_fs_read(
                    &path,
                    &cwd_uri,
                    local_cwd.as_deref(),
                    read_started_at_ms,
                )
            })
            .await
            {
                session
                    .services
                    .code_mode_service
                    .record_fs_read(&cell_id, prepared);
            }
        }
        if !mutated_paths.is_empty() {
            let local_cwd = local_cwd.clone();
            if let Ok(keys) = tokio::task::spawn_blocking(move || {
                let mut keys = Vec::new();
                for path in &mutated_paths {
                    keys.extend(super::fs_receipt::normalize_fs_path_keys(
                        Path::new(path),
                        local_cwd.as_deref(),
                    ));
                }
                keys
            })
            .await
            {
                session
                    .services
                    .code_mode_service
                    .record_fs_mutated_paths(&cell_id, keys);
            }
        }
    }
    if let (Some(receipt), Some(evidence)) = (receipt, evidence) {
        let workspace_root = receipt.metadata.workspace_root.clone();
        let unchanged = evidence.unchanged.clone();
        let unchanged_for_keys = (is_write && is_ok_done).then(|| unchanged.clone());
        let root_for_keys = workspace_root.clone();
        let publication = tokio::task::spawn_blocking(move || {
            receipt.publish(evidence).map(|record| match record {
                Some(record) => {
                    let keys = super::fs_receipt::collect_record_mutated_keys(&record);
                    (Some(record), keys)
                }
                None => {
                    let keys = unchanged_for_keys
                        .as_deref()
                        .filter(|paths| !paths.is_empty())
                        .map(|paths| {
                            super::fs_receipt::collect_unchanged_mutated_keys(
                                paths,
                                Some(&root_for_keys),
                            )
                        })
                        .unwrap_or_default();
                    (None, keys)
                }
            })
        })
        .await;
        match publication
            .map_err(|err| err.to_string())
            .and_then(|r| r.map_err(|err| err.to_string()))
        {
            Ok((Some(record), mutated_keys)) => {
                session.services.code_mode_service.record_fs_record(
                    &cell_id,
                    is_rename,
                    &record,
                    mutated_keys,
                );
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
            Ok((None, mutated_keys)) => {
                if is_write && is_ok_done && !unchanged.is_empty() {
                    session.services.code_mode_service.record_fs_unchanged(
                        &cell_id,
                        &unchanged,
                        Some(&workspace_root),
                        mutated_keys,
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
        AgentFsResult::Captured { .. }
        | AgentFsResult::MalformedText { .. }
        | AgentFsResult::Review { .. } => Err("invalid terminal fs result".into()),
    }
}

/// How a code-mode read decodes bytes that are not valid UTF-8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextDecoding {
    /// Replace invalid sequences with U+FFFD, like Node's `readFile(path, "utf8")`.
    Lossy,
    /// Reject them. `utils.replaceFile` reads this way so a successful edit
    /// cannot rewrite unrelated malformed bytes.
    Strict,
}

impl TextDecoding {
    /// Reads the private `strictUtf8` field of a `fs.js` request.
    pub(super) fn of(request: &Value) -> Self {
        if request["op"] == "readFile" && request["strictUtf8"] == true {
            Self::Strict
        } else {
            Self::Lossy
        }
    }
}

/// The error a strict read of `path` reports to JavaScript.
pub(super) fn invalid_utf8_error(path: &str) -> Value {
    json!({
        "code": "ERR_ENCODING_INVALID_ENCODED_DATA",
        "message": format!("replaceFile: {path} is not valid UTF-8"),
        "path": path,
    })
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

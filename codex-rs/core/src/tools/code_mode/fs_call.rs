//! Run the cell's filesystem callback on its originating turn executor.

use std::path::Path;
use std::sync::Arc;

use codex_change_history::CapturedEvidence;
use codex_code_mode::CellId;
use codex_file_system::AgentFsRequest;
use codex_file_system::AgentFsResult;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::LiveActivityEvent;
use codex_protocol::protocol::LiveActivityKind;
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
    journal: Option<Arc<super::fs_journal::Journal>>,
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
    let activity_kind = if matches!(op, codex_file_system::AgentFsOp::ReadFile { .. }) {
        LiveActivityKind::FsRead
    } else {
        LiveActivityKind::FsEdit
    };
    session
        .send_event(
            step.turn.as_ref(),
            EventMsg::LiveActivity(LiveActivityEvent::Started {
                activity_id: call_id.clone(),
                kind: activity_kind,
                commands: Vec::new(),
                label: None,
            }),
        )
        .await;
    let outcome = Box::pin(async {
        let read_path = match &op {
            codex_file_system::AgentFsOp::ReadFile { path, .. } => Some(path.clone()),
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
            capture_store: capture.then(|| session.change_history_dir().to_path_buf()),
            op,
            sandbox: environment.sandbox_context(grants),
            session_id: session.session_id(),
        };
        let filesystem = environment.environment().get_filesystem();
        if cancellation.is_cancelled() {
            return Err("fs call cancelled".into());
        }
        let mut batch = match &journal {
            Some(journal) => Some(journal.admit().await?),
            None => None,
        };
        if cancellation.is_cancelled() {
            return Err("fs call cancelled".into());
        }
        // Once admitted, wait for both endpoints even if V8 stops observing the
        // promise. Reads and approval waits can still be abandoned immediately.
        let result = if let Some(batch) = batch.as_mut() {
            let remote = if environment.environment().is_remote() {
                batch.remote(filesystem.as_ref()).await?
            } else {
                None
            };
            match remote {
                Some(remote) => remote.execute(call_id.clone(), request).await,
                None => filesystem.agent_fs(request).await,
            }
            .map_err(|err| err.to_string())
        } else {
            run(&cancellation, filesystem.agent_fs(request)).await
        };
        let result = match result {
            Ok(AgentFsResult::Interruptible { pending }) => run(&cancellation, pending).await,
            Ok(AgentFsResult::Review { path, pending }) => {
                if let Err(message) =
                    approve_external_tree(&session, &step, &call_id, &path, &cancellation).await
                {
                    return Ok(json!({"error": {"code": "EACCES", "message": message}}));
                }
                if cancellation.is_cancelled() {
                    return Err("fs call cancelled".into());
                }
                pending.await.map_err(|err| err.to_string())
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

        // A lost helper cannot establish that an admitted mutation did nothing.
        let (result, evidence) = match result {
            Ok(AgentFsResult::Captured { result, evidence }) => (Ok(*result), Some(evidence)),
            Err(err) => {
                let evidence = CapturedEvidence::new(
                    Vec::new(),
                    Some(format!("Filesystem outcome unconfirmed: {err}")),
                    Vec::new(),
                );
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
        if let (Some(receipt), Some(evidence), Some(batch), Some(journal)) =
            (receipt, evidence, batch.as_mut(), &journal)
        {
            if !evidence.files.is_empty() || evidence.incomplete.is_some() {
                batch.record(journal, receipt, evidence, is_rename).await;
            } else if is_write && is_ok_done && !evidence.unchanged.is_empty() {
                let root = receipt.metadata.workspace_root;
                let unchanged = evidence.unchanged;
                let (keys, unchanged, root) = tokio::task::spawn_blocking(move || {
                    let keys =
                        super::fs_receipt::collect_unchanged_mutated_keys(&unchanged, Some(&root));
                    (keys, unchanged, root)
                })
                .await
                .map_err(|err| err.to_string())?;
                session.services.code_mode_service.record_fs_unchanged(
                    &cell_id,
                    &unchanged,
                    Some(&root),
                    keys,
                );
            }
        }
        match result? {
            AgentFsResult::Done { value } => Ok(json!({ "value": value })),
            AgentFsResult::Error(error) => Ok(json!({ "error": error })),
            AgentFsResult::Captured { .. }
            | AgentFsResult::Interruptible { .. }
            | AgentFsResult::MalformedText { .. }
            | AgentFsResult::Review { .. } => Err("invalid terminal fs result".into()),
        }
    })
    .await;
    session
        .send_event(
            step.turn.as_ref(),
            EventMsg::LiveActivity(LiveActivityEvent::Completed {
                activity_id: call_id,
            }),
        )
        .await;
    outcome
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

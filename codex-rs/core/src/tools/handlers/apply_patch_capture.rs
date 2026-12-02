//! Native tool-boundary change-evidence capture for `apply_patch`.
//! Consumes the committed `codex_apply_patch::AppliedPatchDelta` (including
//! partial commits before a failing exit) and persists durable evidence to
//! `codex-change-history` without redundant pre/post filesystem reads.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use codex_apply_patch::AppliedPatchDelta;
use codex_apply_patch::AppliedPatchFileChange;
use codex_change_history::ChangeAuthor;
use codex_change_history::ChangeHistoryError;
use codex_change_history::ChangeHistoryStore;
use codex_change_history::ChangeMetadata;
use codex_change_history::ChangeRecord;
use codex_change_history::ChangeSourceKind;
use codex_change_history::CoverageStatus;
use codex_change_history::FileSnapshot;
use codex_change_history::PendingFileChange;
use codex_change_history::classify_change_scope;
use codex_utils_path_uri::PathUri;

use crate::exec_env::change_history_dir;
use crate::tools::runtimes::apply_patch::ApplyPatchRequest;
use crate::tools::sandboxing::ToolCtx;

struct DeltaFileState {
    path: PathUri,
    before: FileSnapshot,
    after: FileSnapshot,
}

/// Persist durable change evidence from an `AppliedPatchDelta` into the
/// session's native change-history store before publishing tool receipts.
pub(crate) fn persist_applied_patch_delta(
    request: &ApplyPatchRequest,
    delta: &AppliedPatchDelta,
    exit_code: Option<i32>,
    tool_ctx: &ToolCtx,
) -> Result<Option<ChangeRecord>, ChangeHistoryError> {
    let store_dir = change_history_dir(tool_ctx.session.session_id());
    let session_tmp = crate::exec_env::session_tmp_path(tool_ctx.session.session_id());
    let workspace_root = path_uri_to_path_buf(&request.action.cwd);
    let is_remote = request.turn_environment.environment().is_remote();
    let thread_id = tool_ctx.session.thread_id().to_string();
    let metadata = ChangeMetadata {
        author: Some(ChangeAuthor::from_thread_id(&thread_id)),
        thread_id,
        session_id: tool_ctx.session.session_id().to_string(),
        turn_id: tool_ctx.step_context.turn.sub_id.clone(),
        call_id: tool_ctx.call_id.clone(),
        source_kind: ChangeSourceKind::ApplyPatch,
        workspace_root,
        created_at: unix_now_secs(),
        exit_code,
        summary: Some("apply_patch".to_string()),
        claim_key: None,
    };
    persist_delta_to_dir_with_locality(&store_dir, Some(&session_tmp), delta, metadata, is_remote)
}

/// Persist an `AppliedPatchDelta` directly to `store_dir`.
#[cfg(test)]
pub(crate) fn persist_delta_to_dir(
    store_dir: &Path,
    delta: &AppliedPatchDelta,
    metadata: ChangeMetadata,
) -> Result<Option<ChangeRecord>, ChangeHistoryError> {
    persist_delta_to_dir_with_locality(store_dir, None, delta, metadata, false)
}

fn persist_delta_to_dir_with_locality(
    store_dir: &Path,
    session_tmp: Option<&Path>,
    delta: &AppliedPatchDelta,
    metadata: ChangeMetadata,
    is_remote: bool,
) -> Result<Option<ChangeRecord>, ChangeHistoryError> {
    let workspace_root = metadata.workspace_root.clone();
    let mut states: BTreeMap<String, DeltaFileState> = BTreeMap::new();
    let mut moved_from_by_dest: HashMap<PathUri, String> = HashMap::new();

    for change in delta.changes() {
        match &change.change {
            AppliedPatchFileChange::Add {
                content,
                overwritten_content,
            } => {
                let before = snapshot_from_opt(overwritten_content.as_deref());
                let after = FileSnapshot::Present(content.as_bytes().to_vec());
                record_delta_state(&mut states, &change.path, before, after);
            }
            AppliedPatchFileChange::Delete { content } => {
                let before = FileSnapshot::Present(content.as_bytes().to_vec());
                record_delta_state(&mut states, &change.path, before, FileSnapshot::Missing);
            }
            AppliedPatchFileChange::Update {
                move_path,
                old_content,
                overwritten_move_content,
                new_content,
            } => {
                let before = FileSnapshot::Present(old_content.as_bytes().to_vec());
                let after = FileSnapshot::Present(new_content.as_bytes().to_vec());
                if let Some(dest) = move_path
                    && dest != &change.path
                {
                    record_delta_state(&mut states, &change.path, before, FileSnapshot::Missing);
                    let dest_before = snapshot_from_opt(overwritten_move_content.as_deref());
                    record_delta_state(&mut states, dest, dest_before, after);
                    let src_rel = display_rel_path(&workspace_root, &change.path);
                    moved_from_by_dest.insert(dest.clone(), src_rel);
                } else {
                    record_delta_state(&mut states, &change.path, before, after);
                }
            }
        }
    }

    let mut base_coverage = CoverageStatus::Complete;
    if !delta.is_exact() {
        base_coverage = base_coverage.merge(CoverageStatus::Partial {
            reason: "apply_patch delta was not exact".to_string(),
        });
    }
    if is_remote {
        base_coverage = base_coverage.merge(CoverageStatus::Partial {
            reason: "remote workspace edit cannot be reverted locally".to_string(),
        });
    }

    let mut pending_files = Vec::new();
    for state in states.into_values() {
        if is_binary_snapshot(&state.before) || is_binary_snapshot(&state.after) {
            continue;
        }
        let moved_from = moved_from_by_dest.get(&state.path).cloned();
        if state.before == state.after && moved_from.is_none() {
            continue;
        }
        let rel_path = display_rel_path(&workspace_root, &state.path);
        let abs_path = path_uri_to_path_buf(&state.path);
        let scope = classify_change_scope(&abs_path, &workspace_root, session_tmp);
        pending_files.push(PendingFileChange {
            rel_path,
            abs_path,
            moved_from,
            before: state.before,
            after: state.after,
            coverage: base_coverage.clone(),
            scope,
        });
    }

    if pending_files.is_empty() {
        return Ok(None);
    }

    let store = ChangeHistoryStore::open(store_dir)?;
    let record = store.record_change(metadata, pending_files)?;
    Ok(Some(record))
}

fn snapshot_from_opt(content: Option<&str>) -> FileSnapshot {
    match content {
        Some(text) => FileSnapshot::Present(text.as_bytes().to_vec()),
        None => FileSnapshot::Missing,
    }
}

fn record_delta_state(
    states: &mut BTreeMap<String, DeltaFileState>,
    path: &PathUri,
    initial_before: FileSnapshot,
    next_after: FileSnapshot,
) {
    states
        .entry(path.to_string())
        .and_modify(|state| state.after = next_after.clone())
        .or_insert_with(|| DeltaFileState {
            path: path.clone(),
            before: initial_before,
            after: next_after,
        });
}

fn is_binary_snapshot(snapshot: &FileSnapshot) -> bool {
    matches!(snapshot, FileSnapshot::Present(bytes) if FileSnapshot::is_binary(bytes))
}

fn path_uri_to_path_buf(uri: &PathUri) -> PathBuf {
    uri.to_abs_path()
        .map(|abs| abs.to_path_buf())
        .unwrap_or_else(|_| PathBuf::from(uri.to_string()))
}

fn display_rel_path(workspace_root: &Path, uri: &PathUri) -> String {
    let abs = path_uri_to_path_buf(uri);
    let rel = abs.strip_prefix(workspace_root).unwrap_or(&abs);
    rel.to_string_lossy().replace('\\', "/")
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "apply_patch_capture_tests.rs"]
mod tests;

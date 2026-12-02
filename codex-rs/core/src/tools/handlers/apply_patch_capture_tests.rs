use std::fs;

use codex_apply_patch::ApplyPatchOptions;
use codex_change_history::ChangeHistoryError;
use codex_change_history::ChangeHistoryStore;
use codex_change_history::ChangeMetadata;
use codex_change_history::ChangeSourceKind;
use codex_change_history::CoverageStatus;
use codex_change_history::FileSnapshot;
use codex_change_history::compose_diff;
use codex_exec_server::LOCAL_FS;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::PathUri;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::persist_delta_to_dir;

async fn run_patch(
    ws: &std::path::Path,
    patch: &str,
) -> Result<codex_apply_patch::AppliedPatchDelta, codex_apply_patch::ApplyPatchFailure> {
    let cwd = PathUri::from(AbsolutePathBuf::try_from(ws.to_path_buf()).expect("abs ws"));
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    codex_apply_patch::apply_patch_with_options(
        patch,
        ApplyPatchOptions {
            follow_symlinks: true,
        },
        &cwd,
        &mut stdout,
        &mut stderr,
        LOCAL_FS.as_ref(),
        /*sandbox*/ None,
    )
    .await
}

#[tokio::test]
async fn captures_pre_and_post_bytes_including_partial_writes_on_failure() {
    let dir = TempDir::new().expect("tempdir");
    let ws = dir.path().join("ws");
    let store_dir = dir.path().join("store");
    fs::create_dir_all(&ws).expect("ws");

    let first = ws.join("first.txt");
    fs::write(&first, b"before-1\n").expect("write first");

    // Patch mutates first.txt before failing on missing second.txt (exit_code = 1).
    let patch = "\
*** Begin Patch
*** Update File: first.txt
@@
-before-1
+after-partial-1
*** Update File: second.txt
@@
-missing
+never-written
*** End Patch";
    let failure = run_patch(&ws, patch)
        .await
        .expect_err("second hunk should fail");

    let record = persist_delta_to_dir(
        &store_dir,
        failure.delta(),
        ChangeMetadata {
            thread_id: "thread-1".to_string(),
            session_id: "sess-1".to_string(),
            turn_id: "turn-1".to_string(),
            call_id: "call-partial".to_string(),
            author: None,
            source_kind: ChangeSourceKind::ApplyPatch,
            workspace_root: ws.clone(),
            created_at: 1_700_000_000,
            exit_code: Some(1),
            summary: Some("apply_patch".to_string()),
            claim_key: None,
        },
    )
    .expect("persist partial write")
    .expect("record created");

    assert_eq!(record.id.as_str(), "amber1");
    assert_eq!(record.metadata.exit_code, Some(1));
    assert_eq!(record.files.len(), 1);
    assert_eq!(record.files[0].rel_path, "first.txt");

    let store = ChangeHistoryStore::open_existing(&store_dir).expect("open store");
    assert_eq!(
        store
            .read_file_state(&record.id, &record.files[0].before)
            .expect("before"),
        FileSnapshot::Present(b"before-1\n".to_vec())
    );
    assert_eq!(
        store
            .read_file_state(&record.id, &record.files[0].after)
            .expect("after"),
        FileSnapshot::Present(b"after-partial-1\n".to_vec())
    );

    let diffs = compose_diff(&store, &[record], &[]).expect("diff");
    assert!(diffs[0].unified_diff.contains("-before-1\n"));
    assert!(diffs[0].unified_diff.contains("+after-partial-1\n"));
}

#[tokio::test]
async fn storage_failure_surfaces_explicitly_without_publishing() {
    let dir = TempDir::new().expect("tempdir");
    let ws = dir.path().join("ws");
    fs::create_dir_all(&ws).expect("ws");

    // Point store_dir at a regular file so ChangeHistoryStore::open fails.
    let blocked_store = dir.path().join("not-a-dir");
    fs::write(&blocked_store, b"blocked").expect("write blocker");

    let patch = "\
*** Begin Patch
*** Add File: a.txt
+created
*** End Patch";
    let delta = run_patch(&ws, patch).await.expect("apply add");

    let err = persist_delta_to_dir(
        &blocked_store,
        &delta,
        ChangeMetadata {
            thread_id: "thread-1".to_string(),
            session_id: "sess-1".to_string(),
            turn_id: "turn-1".to_string(),
            call_id: "call-fail".to_string(),
            author: None,
            source_kind: ChangeSourceKind::ApplyPatch,
            workspace_root: ws,
            created_at: 1_700_000_000,
            exit_code: Some(0),
            summary: Some("apply_patch".to_string()),
            claim_key: None,
        },
    )
    .expect_err("storage failure must surface explicitly");
    assert!(matches!(err, ChangeHistoryError::Storage(_)));
}

#[tokio::test]
async fn skips_binary_and_non_regular_files_without_snapshotting() {
    let dir = TempDir::new().expect("tempdir");
    let ws = dir.path().join("ws");
    let store_dir = dir.path().join("store");
    fs::create_dir_all(&ws).expect("ws");

    let patch = "*** Begin Patch\n*** Add File: data.bin\n+\x00\x01after\n*** Add File: note.txt\n+hello\n*** End Patch";
    let delta = run_patch(&ws, patch).await.expect("apply mixed patch");

    let record = persist_delta_to_dir(
        &store_dir,
        &delta,
        ChangeMetadata {
            thread_id: "thread-1".to_string(),
            session_id: "sess-1".to_string(),
            turn_id: "turn-1".to_string(),
            call_id: "call-bin-filter".to_string(),
            author: None,
            source_kind: ChangeSourceKind::ApplyPatch,
            workspace_root: ws,
            created_at: 1_700_000_000,
            exit_code: Some(0),
            summary: Some("apply_patch".to_string()),
            claim_key: None,
        },
    )
    .expect("persist")
    .expect("text change persisted");

    assert_eq!(record.files.len(), 1);
    assert_eq!(record.files[0].rel_path, "note.txt");
}

#[cfg(unix)]
#[tokio::test]
async fn captures_regular_text_edit_through_permitted_symlink() {
    let dir = TempDir::new().expect("tempdir");
    let ws = dir.path().join("ws");
    let store_dir = dir.path().join("store");
    fs::create_dir_all(&ws).expect("ws");

    let target = ws.join("config.local.toml");
    let link = ws.join("config.toml");
    fs::write(&target, b"mode = \"old\"\n").expect("write target");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");

    let patch = "\
*** Begin Patch
*** Update File: config.toml
@@
-mode = \"old\"
+mode = \"new\"
*** End Patch";
    let delta = run_patch(&ws, patch).await.expect("apply symlink patch");

    let record = persist_delta_to_dir(
        &store_dir,
        &delta,
        ChangeMetadata {
            thread_id: "thread-1".to_string(),
            session_id: "sess-1".to_string(),
            turn_id: "turn-1".to_string(),
            call_id: "call-symlink-edit".to_string(),
            author: None,
            source_kind: ChangeSourceKind::ApplyPatch,
            workspace_root: ws,
            created_at: 1_700_000_000,
            exit_code: Some(0),
            summary: Some("apply_patch".to_string()),
            claim_key: None,
        },
    )
    .expect("persist")
    .expect("edit through symlink must be captured");

    assert_eq!(record.files.len(), 1);
    assert_eq!(record.files[0].rel_path, "config.toml");
}

#[tokio::test]
async fn captures_move_and_inexact_delta_coverage() {
    let dir = TempDir::new().expect("tempdir");
    let ws = dir.path().join("ws");
    let store_dir = dir.path().join("store");
    fs::create_dir_all(&ws).expect("ws");

    fs::write(ws.join("old.txt"), b"hello\n").expect("write old");
    let patch = "\
*** Begin Patch
*** Update File: old.txt
*** Move to: new.txt
@@
-hello
+world
*** End Patch";
    let delta = run_patch(&ws, patch).await.expect("apply move");
    assert!(delta.is_exact());

    let record = persist_delta_to_dir(
        &store_dir,
        &delta,
        ChangeMetadata {
            thread_id: "thread-1".to_string(),
            session_id: "sess-1".to_string(),
            turn_id: "turn-1".to_string(),
            call_id: "call-move".to_string(),
            author: None,
            source_kind: ChangeSourceKind::ApplyPatch,
            workspace_root: ws.clone(),
            created_at: 1_700_000_000,
            exit_code: Some(0),
            summary: Some("apply_patch".to_string()),
            claim_key: None,
        },
    )
    .expect("persist move")
    .expect("record created");

    assert_eq!(record.files.len(), 2);
    let moved = record
        .files
        .iter()
        .find(|f| f.rel_path == "new.txt")
        .expect("new.txt entry");
    assert_eq!(moved.moved_from.as_deref(), Some("old.txt"));
    assert_eq!(moved.coverage, CoverageStatus::Complete);

    // Overwriting a non-UTF-8 file via Add produces an inexact delta -> CoverageStatus::Partial.
    fs::write(ws.join("overwritten.txt"), b"\xff\xfe").expect("write non-utf8");
    let inexact_patch = "\
*** Begin Patch
*** Add File: overwritten.txt
+replaced
*** End Patch";
    let inexact_delta = run_patch(&ws, inexact_patch).await.expect("apply inexact");
    assert!(!inexact_delta.is_exact());

    let inexact_record = persist_delta_to_dir(
        &store_dir,
        &inexact_delta,
        ChangeMetadata {
            thread_id: "thread-1".to_string(),
            session_id: "sess-1".to_string(),
            turn_id: "turn-2".to_string(),
            call_id: "call-inexact".to_string(),
            author: None,
            source_kind: ChangeSourceKind::ApplyPatch,
            workspace_root: ws,
            created_at: 1_700_000_001,
            exit_code: Some(0),
            summary: Some("apply_patch".to_string()),
            claim_key: None,
        },
    )
    .expect("persist inexact")
    .expect("inexact record");
    assert!(matches!(
        inexact_record.files[0].coverage,
        CoverageStatus::Partial { .. }
    ));
}

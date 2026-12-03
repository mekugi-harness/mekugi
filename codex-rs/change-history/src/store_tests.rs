use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use crate::{
    ChangeAuthor, ChangeHistoryError, ChangeHistoryStore, ChangeId, ChangeMetadata, ChangeRecord,
    ChangeScope, ChangeSourceKind, CoverageStatus, FileSnapshot, FileState, MutationDirection,
    PendingFileChange, captured_diff_files, compose_diff, compose_summary, expand_id_spec,
    render_history, stream_name_from_index,
};

struct Fixture {
    dir: TempDir,
    ws: PathBuf,
    store: ChangeHistoryStore,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let ws = dir.path().join("ws");
        fs::create_dir_all(&ws).expect("ws");
        let store = ChangeHistoryStore::open(dir.path().join("store")).expect("open");
        Self { dir, ws, store }
    }

    fn record(
        &self,
        thread_id: &str,
        call_id: &str,
        kind: ChangeSourceKind,
        files: Vec<PendingFileChange>,
    ) -> ChangeRecord {
        self.store
            .record_change(test_metadata(&self.ws, thread_id, call_id, kind), files)
            .expect("record")
    }

    fn mutate(
        &self,
        dir: MutationDirection,
        ids: &[ChangeId],
        filters: &[&str],
    ) -> Result<crate::MutationOutcome, ChangeHistoryError> {
        let filters: Vec<String> = filters.iter().map(|s| (*s).to_string()).collect();
        self.store
            .mutate_workspace(dir, ids, &filters, "t1", "sess-1")
    }
}

fn test_metadata(
    workspace: &Path,
    thread_id: &str,
    call_id: &str,
    source_kind: ChangeSourceKind,
) -> ChangeMetadata {
    ChangeMetadata {
        thread_id: thread_id.to_string(),
        session_id: "sess-1".to_string(),
        turn_id: "turn-1".to_string(),
        call_id: call_id.to_string(),
        author: None,
        source_kind,
        workspace_root: workspace.to_path_buf(),
        created_at: 1_700_000_000,
        exit_code: Some(0),
        summary: None,
        claim_key: None,
    }
}

fn snap(bytes: Option<&[u8]>) -> FileSnapshot {
    bytes.map_or(FileSnapshot::Missing, |b| FileSnapshot::Present(b.to_vec()))
}

fn pending(ws: &Path, rel: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> PendingFileChange {
    PendingFileChange {
        rel_path: rel.to_string(),
        abs_path: ws.join(rel),
        moved_from: None,
        before: snap(before),
        after: snap(after),
        coverage: CoverageStatus::Complete,
        scope: ChangeScope::Workspace,
    }
}

fn pending_at(
    rel: &str,
    abs_path: PathBuf,
    before: Option<&[u8]>,
    after: Option<&[u8]>,
) -> PendingFileChange {
    PendingFileChange {
        rel_path: rel.to_string(),
        abs_path,
        moved_from: None,
        before: snap(before),
        after: snap(after),
        coverage: CoverageStatus::Complete,
        scope: ChangeScope::Workspace,
    }
}

#[test]
fn warm_totals_distinguish_coverage_and_reject_missing_or_corrupt_evidence() {
    let fixture = Fixture::new();
    let mut record = fixture.record(
        "root",
        "edit",
        ChangeSourceKind::ShellWrite,
        vec![pending(&fixture.ws, "config", Some(b"old"), Some(b"new"))],
    );
    let cache = crate::LineCountCache::default();
    let caller = |r: &ChangeRecord| {
        cache
            .query(&fixture.store)
            .caller_totals(std::slice::from_ref(r))
    };
    let workspace = |r: &ChangeRecord| {
        cache
            .query(&fixture.store)
            .workspace_totals(std::slice::from_ref(r))
    };
    assert_eq!(caller(&record).unwrap(), (1, 1, 1));
    assert!(!workspace(&record).unwrap().incomplete);
    {
        let mut wrong_len = record.clone();
        let FileState::Present { byte_len, .. } = &mut wrong_len.files[0].after else {
            panic!("expected blob")
        };
        *byte_len += 1;
        let mut query = cache.query(&fixture.store);
        query
            .workspace_totals(std::slice::from_ref(&record))
            .unwrap();
        assert!(matches!(
            query.caller_totals(std::slice::from_ref(&wrong_len)),
            Err(ChangeHistoryError::CorruptEvidence { detail, .. }) if detail.contains("length mismatch")
        ));
    }
    record.files[0].coverage = CoverageStatus::Partial {
        reason: "unobserved write".into(),
    };
    assert_eq!(caller(&record).unwrap(), (1, 0, 0));
    assert!(workspace(&record).unwrap().incomplete);
    record.files[0].coverage = CoverageStatus::Complete;
    let FileState::Present { blob_hash, .. } = &record.files[0].after else {
        panic!("expected blob")
    };
    let path = fixture.store.blob_path(blob_hash);
    // Replace the inode with corrupt bytes of the same length.
    let replacement = path.with_extension("replacement");
    fs::write(&replacement, b"bad").unwrap();
    fs::rename(replacement, &path).unwrap();
    assert!(matches!(
        caller(&record),
        Err(ChangeHistoryError::CorruptEvidence { .. })
    ));
    fs::remove_file(path).unwrap();
    assert!(matches!(
        workspace(&record),
        Err(ChangeHistoryError::MissingEvidence { .. })
    ));
}

#[test]
fn workspace_totals_follow_a_reverted_edit_through_a_rename_and_across_callers() {
    let fixture = Fixture::new();
    let first = fixture.record(
        "root",
        "edit",
        ChangeSourceKind::ShellWrite,
        vec![pending(
            &fixture.ws,
            "old",
            Some(b"red\n"),
            Some(b"blue\nmore\n"),
        )],
    );
    let mut renamed = pending(&fixture.ws, "new", Some(b"blue\nmore\n"), Some(b"red\n"));
    renamed.moved_from = Some("old".into());
    let second = fixture.record(
        "child",
        "rename",
        ChangeSourceKind::ShellWrite,
        vec![renamed],
    );
    let cache = crate::LineCountCache::default();
    let mut query = cache.query(&fixture.store);
    assert_eq!(
        query.caller_totals(std::slice::from_ref(&first)).unwrap(),
        (1, 2, 1)
    );
    assert_eq!(
        query.caller_totals(std::slice::from_ref(&second)).unwrap(),
        (1, 1, 2)
    );
    let counts = query.workspace_totals(&[first, second]).unwrap();
    assert_eq!(
        (
            counts.files,
            counts.additions,
            counts.deletions,
            counts.incomplete
        ),
        (1, 0, 0, false)
    );
}

#[test]
fn endpoint_review_follows_move_and_path_reuse_without_loading_intermediate_contents() {
    let fixture = Fixture::new();
    let large = "bulk intermediate\n".repeat(1 << 17);
    let edit = fixture.record(
        "root",
        "edit",
        ChangeSourceKind::ShellWrite,
        vec![pending(
            &fixture.ws,
            "a",
            Some(b"old\n"),
            Some(large.as_bytes()),
        )],
    );
    let mut moved = pending(&fixture.ws, "b", Some(large.as_bytes()), Some(b"new\n"));
    moved.moved_from = Some("a".into());
    let rename = fixture.record("child", "rename", ChangeSourceKind::ShellWrite, vec![moved]);
    let reuse = fixture.record(
        "root",
        "recreate",
        ChangeSourceKind::ShellWrite,
        vec![pending(
            &fixture.ws,
            "a",
            None,
            Some(b"unrelated new file\n"),
        )],
    );
    let FileState::Present { blob_hash, .. } = &edit.files[0].after else {
        panic!("expected intermediate blob")
    };
    std::fs::remove_file(fixture.store.root().join("blobs").join(blob_hash)).unwrap();
    let patches = crate::compose_endpoint_diff(
        &fixture.store,
        &[edit.clone(), rename.clone(), reuse.clone()],
    )
    .unwrap();
    assert_eq!(patches.len(), 2);
    assert_eq!(patches[0].stats.change_ids, [edit.id, rename.id]);
    assert_eq!(patches[0].stats.moved_from.as_deref(), Some("a"));
    assert_eq!(patches[0].stats.rel_path, "b");
    assert!(patches[0].unified_diff.contains("-old\n+new\n"));
    assert_eq!(patches[1].stats.change_ids, [reuse.id]);
    assert_eq!(patches[1].stats.status, 'A');
}
#[test]
fn patch_move_pairs_follow_original_source_independent_of_lexical_order() {
    let fixture = Fixture::new();
    let before = Some(b"retained text\n".as_slice());
    let after = Some(b"edited text\n".as_slice());
    let mut destination = pending(&fixture.ws, "a", None, after);
    destination.moved_from = Some("z".into());
    let source = pending(&fixture.ws, "z", before, None);
    let mut record = fixture.record(
        "agent",
        "patch",
        ChangeSourceKind::ApplyPatch,
        vec![destination, source],
    );
    let counts = crate::LineCountCache::default()
        .query(&fixture.store)
        .workspace_totals(std::slice::from_ref(&record))
        .unwrap();
    assert_eq!(
        (counts.files, counts.additions, counts.deletions),
        (1, 1, 1)
    );
    crate::normalize_review_moves(&mut record);
    let patches = crate::compose_endpoint_diff(&fixture.store, &[record]).unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].stats.status, 'R');
    assert_eq!(patches[0].stats.moved_from.as_deref(), Some("z"));
    assert!(
        patches[0]
            .unified_diff
            .contains("-retained text\n+edited text")
    );
}

#[test]
fn identity_parsing_and_range_expansion() {
    for (idx, name) in [(0, "a"), (1, "b"), (25, "z"), (26, "aa")] {
        assert_eq!(stream_name_from_index(idx), name);
    }
    let id = ChangeId::new("a", 1).expect("valid id");
    assert_eq!(id.as_str(), "amber1");
    assert_eq!(ChangeId::from_str("amber1").expect("parse"), id);

    for (spec, want) in [
        ("amber1..3", vec!["amber1", "amber2", "amber3"]),
        ("apple2..apple4", vec!["apple2", "apple3", "apple4"]),
    ] {
        let got: Vec<_> = expand_id_spec(spec)
            .expect(spec)
            .into_iter()
            .map(|id| id.as_str().to_string())
            .collect();
        assert_eq!(got, want);
    }
    for bad in ["amber1..apple2", "amber3..1"] {
        assert!(expand_id_spec(bad).is_err(), "{bad}");
    }
    for bad in ["amber0", "unknown1"] {
        assert!(ChangeId::from_str(bad).is_err(), "{bad}");
    }
}

#[test]
fn monotonic_ids_per_thread_and_claim_deduplication() {
    let f = Fixture::new();
    let r1 = f.record(
        "thread-a",
        "call-1",
        ChangeSourceKind::ApplyPatch,
        vec![pending(&f.ws, "a.txt", None, Some(b"hello\n"))],
    );
    assert_eq!(r1.id.as_str(), "amber1");

    // Duplicate recording for the same (thread, call_id) must not double-count.
    let dup = f.record(
        "thread-a",
        "call-1",
        ChangeSourceKind::ShellWrite,
        vec![pending(&f.ws, "a.txt", None, Some(b"hello\n"))],
    );
    assert_eq!(dup.id, r1.id);
    assert_eq!(f.store.list_entries().expect("list").len(), 1);

    // Second thread gets its own stream (`apple1`).
    let r2 = f.record(
        "thread-b",
        "call-2",
        ChangeSourceKind::ApplyPatch,
        vec![pending(&f.ws, "b.txt", None, Some(b"world\n"))],
    );
    assert_eq!(r2.id.as_str(), "apple1");
}

#[test]
fn missing_or_corrupt_blob_fails_explicitly() {
    let f = Fixture::new();
    let rec = f.record(
        "thread-a",
        "call-1",
        ChangeSourceKind::ApplyPatch,
        vec![pending(&f.ws, "a.txt", None, Some(b"original\n"))],
    );
    let FileState::Present { blob_hash, .. } = &rec.files[0].after else {
        panic!("expected present state");
    };
    let blob_path = f.store.root().join("blobs").join(blob_hash);

    fs::write(&blob_path, b"tampered\n").expect("corrupt");
    assert!(matches!(
        compose_diff(&f.store, std::slice::from_ref(&rec), &[]).expect_err("corrupt"),
        ChangeHistoryError::CorruptEvidence { .. }
    ));

    fs::remove_file(&blob_path).expect("remove");
    assert!(matches!(
        compose_diff(&f.store, std::slice::from_ref(&rec), &[]).expect_err("missing"),
        ChangeHistoryError::MissingEvidence { .. }
    ));
}

#[test]
fn composed_diff_and_summary_across_multiple_records() {
    let f = Fixture::new();
    let r1 = f.record(
        "t1",
        "c1",
        ChangeSourceKind::ApplyPatch,
        vec![pending(
            &f.ws,
            "f.txt",
            Some(b"line1\nline2\n"),
            Some(b"line1\nline2-v2\n"),
        )],
    );
    let r2 = f.record(
        "t1",
        "c2",
        ChangeSourceKind::ApplyPatch,
        vec![pending(
            &f.ws,
            "f.txt",
            Some(b"line1\nline2-v2\n"),
            Some(b"line1\nline2-v3\nline3\n"),
        )],
    );

    let summary = compose_summary(&f.store, &[r1.clone(), r2.clone()], &[]).expect("summary");
    assert_eq!(summary.files.len(), 1);
    assert_eq!(summary.files[0].status, 'M');
    assert_eq!((summary.total_additions, summary.total_deletions), (2, 1));

    let diffs = compose_diff(&f.store, &[r1, r2], &[]).expect("diff");
    for expected in ["-line2\n", "+line2-v3\n", "+line3\n"] {
        assert!(diffs[0].unified_diff.contains(expected), "{expected}");
    }
}

#[test]
fn path_scoped_revert_preserves_unrelated_edits_and_fails_on_drift_without_markers() {
    let f = Fixture::new();
    let (a_path, b_path) = (f.ws.join("a.txt"), f.ws.join("b.txt"));
    let (b_before, b_after) = (b"one\ntwo\n", b"one\ntwo-edited\n");
    let rec = f.record(
        "t1",
        "c1",
        ChangeSourceKind::ApplyPatch,
        vec![
            pending(
                &f.ws,
                "a.txt",
                Some(b"alpha\nbeta\ngamma\ndelta\n"),
                Some(b"alpha-edited\nbeta\ngamma\ndelta\n"),
            ),
            pending(&f.ws, "b.txt", Some(b_before), Some(b_after)),
        ],
    );

    fs::write(&a_path, b"alpha-edited\nbeta\ngamma\ndelta-unrelated\n").expect("write a");
    fs::write(&b_path, b_after).expect("write b");

    let outcome = f
        .mutate(
            MutationDirection::Revert,
            std::slice::from_ref(&rec.id),
            &["a.txt"],
        )
        .expect("revert");
    assert_eq!(outcome.affected_paths, vec!["a.txt"]);
    assert_eq!(
        fs::read_to_string(&a_path).expect("read a"),
        "alpha\nbeta\ngamma\ndelta-unrelated\n"
    );
    assert_eq!(fs::read(&b_path).expect("read b"), b_after);

    f.mutate(
        MutationDirection::Apply,
        std::slice::from_ref(&rec.id),
        &["a.txt"],
    )
    .expect("reapply");
    assert_eq!(
        fs::read_to_string(&a_path).expect("read a"),
        "alpha-edited\nbeta\ngamma\ndelta-unrelated\n"
    );

    let drifted = "alpha-CONFLICTING\nbeta\ngamma\ndelta-unrelated\n";
    fs::write(&a_path, drifted).expect("write drifted");
    let err = f
        .mutate(
            MutationDirection::Revert,
            std::slice::from_ref(&rec.id),
            &["a.txt"],
        )
        .expect_err("drift");
    assert!(matches!(err, ChangeHistoryError::DriftConflict { .. }));
    let on_disk = fs::read_to_string(&a_path).expect("read after failed revert");
    assert_eq!(on_disk, drifted);
    assert!(!on_disk.contains("<<<<<<<"));
}

#[test]
fn revert_and_apply_handle_creation_deletion_and_deletion_restoration() {
    let f = Fixture::new();
    let (created_path, deleted_path) = (f.ws.join("new.txt"), f.ws.join("old.txt"));
    let rec = f.record(
        "t1",
        "c1",
        ChangeSourceKind::ApplyPatch,
        vec![
            pending(&f.ws, "new.txt", None, Some(b"created\n")),
            pending(&f.ws, "old.txt", Some(b"deleted\n"), None),
        ],
    );
    fs::write(&created_path, b"created\n").expect("write created");
    assert!(!deleted_path.exists());

    f.mutate(
        MutationDirection::Revert,
        std::slice::from_ref(&rec.id),
        &[],
    )
    .expect("revert");
    assert!(!created_path.exists());
    assert_eq!(
        fs::read_to_string(&deleted_path).expect("restored"),
        "deleted\n"
    );

    f.mutate(MutationDirection::Apply, std::slice::from_ref(&rec.id), &[])
        .expect("apply");
    assert_eq!(
        fs::read_to_string(&created_path).expect("recreated"),
        "created\n"
    );
    assert!(!deleted_path.exists());
}

#[test]
fn persist_before_publish_leaves_index_clean_on_storage_failure() {
    let f = Fixture::new();
    let blobs = f.dir.path().join("store/blobs");
    fs::remove_dir_all(&blobs).expect("remove blobs dir");
    fs::write(&blobs, b"not a directory").expect("block blobs");

    let err = f
        .store
        .record_change(
            test_metadata(&f.ws, "t1", "c1", ChangeSourceKind::ApplyPatch),
            vec![pending(&f.ws, "a.txt", None, Some(b"hello\n"))],
        )
        .expect_err("storage failure");
    assert!(matches!(err, ChangeHistoryError::Storage(_)));
    assert!(f.store.list_entries().expect("list").is_empty());
}

#[test]
fn mutate_rejects_discontinuous_non_contiguous_selection() {
    let f = Fixture::new();
    let file = f.ws.join("a.txt");
    let r1 = f.record(
        "t1",
        "c1",
        ChangeSourceKind::ApplyPatch,
        vec![pending(&f.ws, "a.txt", Some(b"v0\n"), Some(b"v1\n"))],
    );
    let _r2 = f.record(
        "t1",
        "c2",
        ChangeSourceKind::ApplyPatch,
        vec![pending(&f.ws, "a.txt", Some(b"v1\n"), Some(b"v2\n"))],
    );
    let r3 = f.record(
        "t1",
        "c3",
        ChangeSourceKind::ApplyPatch,
        vec![pending(&f.ws, "a.txt", Some(b"v2\n"), Some(b"v3\n"))],
    );
    fs::write(&file, b"v3\n").expect("write live v3");

    let err = f
        .mutate(MutationDirection::Revert, &[r1.id, r3.id], &[])
        .expect_err("non-contiguous");
    assert!(
        matches!(err, ChangeHistoryError::DriftConflict { .. }),
        "got {err:?}"
    );
    assert_eq!(fs::read(&file).expect("read"), b"v3\n");
}

#[test]
fn same_rel_path_different_abs_paths_do_not_collide() {
    let f = Fixture::new();
    let (a_dir, b_dir) = (f.ws.join("pkg/a"), f.ws.join("pkg/b"));
    fs::create_dir_all(&a_dir).expect("mkdir a");
    fs::create_dir_all(&b_dir).expect("mkdir b");
    let (a_readme, b_readme) = (a_dir.join("README.md"), b_dir.join("README.md"));

    let r1 = f.record(
        "t1",
        "c1",
        ChangeSourceKind::ShellWrite,
        vec![pending_at(
            "README.md",
            a_readme.clone(),
            Some(b"a-old\n"),
            Some(b"a-new\n"),
        )],
    );
    let r2 = f.record(
        "t1",
        "c2",
        ChangeSourceKind::ShellWrite,
        vec![pending_at(
            "README.md",
            b_readme.clone(),
            Some(b"b-old\n"),
            Some(b"b-new\n"),
        )],
    );

    assert_eq!(
        compose_diff(&f.store, &[r1.clone(), r2.clone()], &[])
            .expect("diff")
            .len(),
        2
    );
    fs::write(&a_readme, b"a-new\n").expect("write a");
    fs::write(&b_readme, b"b-new\n").expect("write b");

    f.mutate(MutationDirection::Revert, &[r1.id, r2.id], &[])
        .expect("revert both");
    assert_eq!(fs::read(&a_readme).expect("read a"), b"a-old\n");
    assert_eq!(fs::read(&b_readme).expect("read b"), b"b-old\n");
}

#[test]
fn revert_rename_filtered_by_destination_restores_source() {
    let f = Fixture::new();
    let (old_path, new_path) = (f.ws.join("old.txt"), f.ws.join("new.txt"));
    let mut dst = pending(&f.ws, "new.txt", None, Some(b"renamed\n"));
    dst.moved_from = Some("old.txt".to_string());
    let rec = f.record(
        "t1",
        "c1",
        ChangeSourceKind::ApplyPatch,
        vec![pending(&f.ws, "old.txt", Some(b"original\n"), None), dst],
    );
    fs::write(&new_path, b"renamed\n").expect("write new");
    assert!(!old_path.exists());

    f.mutate(MutationDirection::Revert, &[rec.id], &["new.txt"])
        .expect("revert rename");
    assert!(!new_path.exists());
    assert_eq!(fs::read(&old_path).expect("restored"), b"original\n");
}

#[test]
fn rename_revert_filter_does_not_leak_across_working_directories() {
    let f = Fixture::new();
    let (pkg_a, pkg_b) = (f.ws.join("pkg/a"), f.ws.join("pkg/b"));
    fs::create_dir_all(&pkg_a).expect("mkdir pkg/a");
    fs::create_dir_all(&pkg_b).expect("mkdir pkg/b");
    let (a_old, a_new, b_old) = (
        pkg_a.join("old.txt"),
        pkg_a.join("new.txt"),
        pkg_b.join("old.txt"),
    );

    let mut dst = pending_at("new.txt", a_new.clone(), None, Some(b"a-renamed\n"));
    dst.moved_from = Some("old.txt".to_string());
    let rec_a = f
        .store
        .record_change(
            test_metadata(&pkg_a, "t1", "c1", ChangeSourceKind::ApplyPatch),
            vec![
                pending_at("old.txt", a_old.clone(), Some(b"a-orig\n"), None),
                dst,
            ],
        )
        .expect("record rename in pkg/a");
    let rec_b = f
        .store
        .record_change(
            test_metadata(&pkg_b, "t1", "c2", ChangeSourceKind::ShellWrite),
            vec![pending_at(
                "old.txt",
                b_old.clone(),
                Some(b"b-before\n"),
                Some(b"b-after\n"),
            )],
        )
        .expect("record edit in pkg/b");

    fs::write(&a_new, b"a-renamed\n").expect("write a_new");
    fs::write(&b_old, b"b-after\n").expect("write b_old");

    f.mutate(
        MutationDirection::Revert,
        &[rec_a.id, rec_b.id],
        &["new.txt"],
    )
    .expect("revert");
    assert!(!a_new.exists());
    assert_eq!(fs::read(&a_old).expect("read a_old"), b"a-orig\n");
    assert_eq!(fs::read(&b_old).expect("read b_old"), b"b-after\n");
}

#[cfg(unix)]
#[test]
fn revert_refuses_to_follow_replacement_symlink() {
    let f = Fixture::new();
    let (config, shared) = (f.ws.join("config"), f.ws.join("shared-config"));
    let rec = f.record(
        "t1",
        "c1",
        ChangeSourceKind::ApplyPatch,
        vec![pending(&f.ws, "config", Some(b"old\n"), Some(b"new\n"))],
    );
    fs::write(&shared, b"new\n").expect("write shared");
    std::os::unix::fs::symlink(&shared, &config).expect("symlink");

    let err = f
        .mutate(MutationDirection::Revert, &[rec.id], &[])
        .expect_err("symlink");
    assert!(matches!(err, ChangeHistoryError::DriftConflict { .. }));
    assert_eq!(fs::read(&shared).expect("read shared"), b"new\n");
}

#[test]
fn user_shell_source_kind_is_authored_and_roundtrips() {
    assert!(ChangeSourceKind::UserShell.is_authored());
    assert_eq!(ChangeSourceKind::UserShell.label(), "user_shell");
    let json = serde_json::to_string(&ChangeSourceKind::UserShell).expect("serialize");
    assert_eq!(json, "\"user_shell\"");
    assert_eq!(
        serde_json::from_str::<ChangeSourceKind>(&json).expect("deserialize"),
        ChangeSourceKind::UserShell
    );

    let f = Fixture::new();
    let rec = f.record(
        "t-user",
        "call-user",
        ChangeSourceKind::UserShell,
        vec![pending(&f.ws, "note.txt", None, Some(b"from user shell\n"))],
    );

    let entries = f.store.list_entries().expect("list");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].source_kind, ChangeSourceKind::UserShell);
    assert!(entries[0].source_kind.is_authored());

    let loaded = f.store.get_record(&rec.id).expect("get record");
    assert_eq!(loaded.metadata.source_kind, ChangeSourceKind::UserShell);
    let history = render_history(&[loaded], &[]);
    assert!(history.contains("[user_shell]"), "{history}");
}

#[test]
fn compose_diff_and_summary_drop_net_noop_reverted_files() {
    let f = Fixture::new();
    let r1 = f.record(
        "t1",
        "c1",
        ChangeSourceKind::ApplyPatch,
        vec![
            pending(
                &f.ws,
                "keep.rs",
                Some(b"fn a() {}\n"),
                Some(b"fn a() { 1 }\n"),
            ),
            pending(
                &f.ws,
                "reverted.rs",
                Some(b"fn b() {}\n"),
                Some(b"fn b() { 2 }\n"),
            ),
            pending(&f.ws, "temp.rs", None, Some(b"// tmp\n")),
        ],
    );
    let r2 = f.record(
        "t1",
        "c2",
        ChangeSourceKind::VcsDiagnostic,
        vec![
            pending(
                &f.ws,
                "reverted.rs",
                Some(b"fn b() { 2 }\n"),
                Some(b"fn b() {}\n"),
            ),
            pending(&f.ws, "temp.rs", Some(b"// tmp\n"), None),
        ],
    );

    let summary = compose_summary(&f.store, &[r1.clone(), r2.clone()], &[]).expect("summary");
    assert_eq!(summary.files.len(), 1);
    assert_eq!(summary.files[0].rel_path, "keep.rs");
    assert!(summary.files[0].coverage_notes.is_empty());

    let diffs = compose_diff(&f.store, &[r1, r2], &[]).expect("diff");
    assert_eq!(diffs.len(), 1);
    assert_eq!(diffs[0].stats.rel_path, "keep.rs");
}

#[test]
fn compose_diff_and_summary_flag_discontinuous_baseline_from_external_write() {
    let f = Fixture::new();
    let r1 = f.record(
        "t1",
        "c1",
        ChangeSourceKind::ApplyPatch,
        vec![pending(&f.ws, "a.rs", Some(b"v0\n"), Some(b"v1\n"))],
    );
    // Unobserved external write mutated a.rs (v1 -> v1-ext) before r2 restores v0.
    let r2 = f.record(
        "t1",
        "c2",
        ChangeSourceKind::ApplyPatch,
        vec![pending(&f.ws, "a.rs", Some(b"v1-ext\n"), Some(b"v0\n"))],
    );

    let summary = compose_summary(&f.store, &[r1.clone(), r2.clone()], &[]).expect("summary");
    assert_eq!(summary.files.len(), 1);
    assert!(
        summary.files[0]
            .coverage_notes
            .iter()
            .any(|n| n.contains("discontinuous baseline"))
    );

    let diffs = compose_diff(&f.store, &[r1, r2], &[]).expect("diff");
    assert_eq!(diffs.len(), 1);
    assert!(diffs[0].unified_diff.contains("discontinuous baseline"));
}

#[test]
fn mutate_skips_net_noop_added_then_deleted_files() {
    let f = Fixture::new();
    let r1 = f.record(
        "t1",
        "c1",
        ChangeSourceKind::ApplyPatch,
        vec![
            pending(&f.ws, "keep.rs", Some(b"old\n"), Some(b"new\n")),
            pending(&f.ws, "temp.rs", None, Some(b"scratch\n")),
        ],
    );
    let r2 = f.record(
        "t1",
        "c2",
        ChangeSourceKind::ApplyPatch,
        vec![pending(&f.ws, "temp.rs", Some(b"scratch\n"), None)],
    );

    fs::write(f.ws.join("keep.rs"), b"new\n").expect("write keep");
    fs::write(f.ws.join("temp.rs"), b"recreated-later\n").expect("write temp");

    let noop = f
        .mutate(
            MutationDirection::Revert,
            &[r1.id.clone(), r2.id.clone()],
            &["temp.rs"],
        )
        .expect("net-zero");
    assert!(noop.affected_paths.is_empty());

    let outcome = f
        .mutate(MutationDirection::Revert, &[r1.id, r2.id], &[])
        .expect("revert range");
    assert_eq!(outcome.affected_paths, vec!["keep.rs"]);
    assert_eq!(fs::read(f.ws.join("keep.rs")).expect("read keep"), b"old\n");
    assert_eq!(
        fs::read(f.ws.join("temp.rs")).expect("read temp"),
        b"recreated-later\n"
    );
}

#[test]
fn unattributed_author_allocates_shell_stream_and_ephemeral_only_index_flag() {
    let f = Fixture::new();
    let stmp = f.dir.path().join("session-tmp");
    fs::create_dir_all(&stmp).unwrap();

    let mut meta = test_metadata(
        &f.ws,
        "calling-thread",
        "call-u1",
        ChangeSourceKind::UserShell,
    );
    meta.author = Some(ChangeAuthor::Unattributed);
    let mut change = pending_at(
        "scratch.txt",
        stmp.join("scratch.txt"),
        None,
        Some(b"tmp\n"),
    );
    change.scope = ChangeScope::Ephemeral;
    let rec1 = f.store.record_change(meta, vec![change]).unwrap();

    assert_eq!(rec1.id.as_str(), "shell1");
    assert!(rec1.id.is_unattributed() && rec1.metadata.is_unattributed());
    assert_eq!(rec1.metadata.thread_id, "calling-thread");
    assert_eq!(
        expand_id_spec("shell1..2")
            .unwrap()
            .iter()
            .map(ChangeId::as_str)
            .collect::<Vec<_>>(),
        vec!["shell1", "shell2"]
    );

    let entries = f.store.list_entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].thread_id, "calling-thread");
    assert!(entries[0].is_unattributed() && entries[0].ephemeral_only);
}

#[test]
fn retained_worktree_diagnostic_classifier_preserves_mixed_and_delegate_edits() {
    let f = Fixture::new();
    let make = |source_kind, summary: Option<&str>| ChangeRecord {
        path_effects: Vec::new(),
        schema_version: 1,
        id: ChangeId::new("amber", 1).expect("id"),
        sequence: 1,
        recorded_at_ms: Some(0),
        metadata: ChangeMetadata {
            summary: summary.map(str::to_string),
            ..test_metadata(&f.ws, "t1", "c1", source_kind)
        },
        files: vec![],
    };
    for script in [
        "git worktree add .worktrees/task -b task",
        "git -C '/Client Project' worktree remove --force .worktrees/task && git branch -D task",
        "git -C '/Research & Development; (QA)|<draft>' worktree add .worktrees/task",
        r#"git -C "/Research && Notes; \"Draft\"" worktree remove .worktrees/task"#,
        "git worktree add --detach '.worktrees/QA task'",
        r"git worktree add --detach .worktrees/QA\ task",
        r"git -C ~/Research\ \&\ Development\ \[QA\] worktree prune",
        "cd ~/repo\ngit worktree prune # remove stale entries",
    ] {
        assert!(
            make(ChangeSourceKind::ShellWrite, Some(script)).is_retained_vcs_diagnostic(),
            "{script}"
        );
    }
    for script in [
        "git -C '/Client Project' worktree add .worktrees/task -b task && echo hi > real.txt",
        "git -C '/Research & Development' worktree add .worktrees/task; touch keep.txt",
        r"git worktree add --detach .worktrees/QA\ task && touch keep.txt",
        "git worktree add --detach .worktrees/QA*",
        "git worktree add .worktrees/task | git status",
        "git worktree add .worktrees/task &",
        "git worktree add .worktrees/task || git status",
        "git -C \"$(touch keep.txt)\" worktree add .worktrees/task",
        r#"python3 -c 'open(".worktrees/task/a.rs", "w").write("ok")'"#,
    ] {
        assert!(
            !make(ChangeSourceKind::ShellWrite, Some(script)).is_retained_vcs_diagnostic(),
            "{script}"
        );
    }
    assert!(
        make(
            ChangeSourceKind::UserShell,
            Some("git worktree add .worktrees/task -b task")
        )
        .metadata
        .is_retained_vcs_diagnostic()
    );
    assert!(
        !make(
            ChangeSourceKind::VcsDiagnostic,
            Some("git worktree add .worktrees/task -b task")
        )
        .metadata
        .is_retained_vcs_diagnostic()
    );
    assert!(
        !make(
            ChangeSourceKind::ApplyPatch,
            Some("git worktree add .worktrees/task -b task")
        )
        .metadata
        .is_retained_vcs_diagnostic()
    );
}

#[test]
fn binary_prefix_handles_nul_invalid_utf8_and_split_multibyte_boundary() {
    assert!(FileSnapshot::is_binary_prefix(
        b"\x7fELF\x02\x01\x01\x00",
        false
    ));
    assert!(FileSnapshot::is_binary_prefix(b"SQLite format 3\0", true));
    assert!(FileSnapshot::is_binary_prefix(&[0xff, 0xfe, 0xfd], false));
    assert!(!FileSnapshot::is_binary_prefix(b"plain utf8 text\n", true));
    assert!(!FileSnapshot::is_binary_prefix(b"", true));

    let mut truncated = vec![b'a'; FileSnapshot::BINARY_SNIFF_LEN - 2];
    truncated.extend_from_slice(&[0xE2, 0x82]);
    assert!(!FileSnapshot::is_binary_prefix(&truncated, false));
    assert!(FileSnapshot::is_binary_prefix(&truncated, true));
}

#[test]
fn retained_binary_files_are_excluded_from_diff_summary_stats_and_history() {
    let f = Fixture::new();
    let binary_only = f.record(
        "t1",
        "c1",
        ChangeSourceKind::ShellWrite,
        vec![pending(
            &f.ws,
            "logs.sqlite-shm",
            None,
            Some(b"\x00\x01\x02binary"),
        )],
    );
    let mixed = f.record(
        "t1",
        "c2",
        ChangeSourceKind::ShellWrite,
        vec![
            pending(&f.ws, "app.bin", None, Some(b"\x7fELF\x02\x01\x01\x00")),
            pending(&f.ws, "notes.txt", None, Some(b"hello\n")),
        ],
    );

    assert_eq!(captured_diff_files(&binary_only).count(), 0);
    assert_eq!(captured_diff_files(&mixed).count(), 1);

    let records = vec![binary_only, mixed];
    let diffs = compose_diff(&f.store, &records, &[]).expect("compose_diff");
    assert_eq!(diffs.len(), 1);
    assert_eq!(diffs[0].stats.rel_path, "notes.txt");
    assert!(!diffs[0].stats.is_binary);

    let summary = compose_summary(&f.store, &records, &[]).expect("compose_summary");
    assert_eq!(summary.files.len(), 1);
    assert_eq!(summary.files[0].rel_path, "notes.txt");
    assert_eq!(summary.total_additions, 1);

    let history = render_history(&records, &[]);
    assert!(
        history.contains("notes.txt")
            && !history.contains("logs.sqlite-shm")
            && !history.contains("app.bin"),
        "{history}"
    );

    let (bin_path, text_path) = (f.ws.join("app.bin"), f.ws.join("notes.txt"));
    fs::write(&bin_path, b"\x7fELF\x02\x01\x01\x00").expect("write bin");
    fs::write(&text_path, b"hello\n").expect("write text");
    let outcome = f
        .mutate(MutationDirection::Revert, &[records[1].id.clone()], &[])
        .expect("revert");
    assert!(!bin_path.exists() && !text_path.exists());
    assert_eq!(outcome.affected_paths.len(), 2);
}

#[test]
fn mutate_workspace_records_uses_filtered_evidence_without_reloading() {
    let f = Fixture::new();
    assert!(matches!(
        f.store
            .mutate_workspace_records(MutationDirection::Revert, &[], &[], "t1", "sess"),
        Err(ChangeHistoryError::EmptySelection)
    ));

    let mut mixed = f.record(
        "t1",
        "mixed",
        ChangeSourceKind::ShellWrite,
        vec![
            pending(&f.ws, "app.bin", None, Some(b"\x7fELF\x02\x01\x01\x00")),
            pending(&f.ws, "notes.txt", None, Some(b"hello\n")),
        ],
    );
    let (bin_path, text_path) = (f.ws.join("app.bin"), f.ws.join("notes.txt"));
    fs::write(&bin_path, b"\x7fELF\xff\xff\xff\xff").expect("write drifted bin");
    fs::write(&text_path, b"hello\n").expect("write text");

    mixed.files.retain(|file| !file.is_binary());
    let outcome = f
        .store
        .mutate_workspace_records(MutationDirection::Revert, &[mixed], &[], "t1", "sess")
        .expect("revert filtered");
    assert!(!text_path.exists());
    assert_eq!(
        fs::read(&bin_path).expect("drifted bin"),
        b"\x7fELF\xff\xff\xff\xff"
    );
    assert_eq!(outcome.affected_paths, vec!["notes.txt"]);
}

#[cfg(test)]
mod bug_properties {
    use super::*;
    use crate::ChangeScope;
    use crate::classify_change_scope;
    use crate::expand_id_spec;
    use crate::normalize_abs_path;
    use crate::stream_name_from_index;
    use pretty_assertions::assert_eq;
    use std::path::PathBuf;

    struct SplitMix64(u64);
    impl SplitMix64 {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
        fn usize(&mut self, max: usize) -> usize {
            (self.next_u64() as usize) % max
        }
    }

    /// Property test for 40be45866d, d8162f5d51, 42160a176f: pure git worktree commands
    /// (including quoted paths with spaces and global git flags) are always classified as
    /// retained VCS diagnostics, whereas mixed commands with file writes never are.
    #[test]
    fn prop_vcs_diagnostic_worktree_with_quoted_paths() {
        let mut rng = SplitMix64(0xd816_2f5d_5100_0001);
        let ops = ["add", "remove", "move", "repair", "prune", "lock", "unlock"];
        let paths = [
            "'/tmp/my worktree'",
            "\"/tmp/space dir/wt\"",
            ".worktrees/feature-1",
            "'../other dir/wt 2'",
        ];

        for case in 0..256 {
            let op = ops[rng.usize(ops.len())];
            let p = paths[rng.usize(paths.len())];
            let prefix = if rng.usize(2) == 0 {
                "git -C '/repo dir' "
            } else {
                "git "
            };
            let pure_script = format!("{prefix}worktree {op} {p}");
            let pure_meta = ChangeMetadata {
                thread_id: "thr-1".to_string(),
                session_id: "sess-1".to_string(),
                author: None,
                turn_id: "turn-1".to_string(),
                call_id: "call-1".to_string(),
                source_kind: ChangeSourceKind::ShellWrite,
                workspace_root: PathBuf::from("/repo"),
                created_at: 1_700_000_000,
                exit_code: Some(0),
                summary: Some(pure_script.clone()),
                claim_key: None,
            };
            assert!(
                pure_meta.is_retained_vcs_diagnostic(),
                "case {case}: expected VCS diagnostic for {pure_script:?}"
            );

            let mixed_script = format!("{pure_script} && echo hi > src/app.rs");
            let mixed_meta = ChangeMetadata {
                summary: Some(mixed_script.clone()),
                ..pure_meta
            };
            assert!(
                !mixed_meta.is_retained_vcs_diagnostic(),
                "case {case}: mixed script with write wrongly classified as VCS diagnostic: {mixed_script:?}"
            );
        }
    }

    /// Property test for cd16b03357 & bbdaeca10b: FileSnapshot::is_binary and decode_text agree
    /// on NUL bytes and invalid UTF-8 across arbitrary byte buffers.
    #[test]
    fn prop_binary_detection_and_decode_text_consistency() {
        let mut rng = SplitMix64(0xcd16_b033_5700_0001);
        for case in 0..256 {
            let len = rng.usize(512) + 1;
            let mut bytes = Vec::with_capacity(len);
            let mode = rng.usize(3);
            match mode {
                0 => {
                    for _ in 0..len {
                        let c = (b'a' + (rng.usize(26) as u8)) as char;
                        bytes.push(c as u8);
                    }
                    assert!(
                        !FileSnapshot::is_binary(&bytes),
                        "case {case}: valid ASCII flagged binary"
                    );
                    assert_eq!(
                        FileSnapshot::decode_text(&bytes),
                        Some(std::str::from_utf8(&bytes).unwrap()),
                        "case {case}: decode_text failed on valid ASCII"
                    );
                }
                1 => {
                    bytes.resize(len, b'x');
                    let pos = rng.usize(len);
                    bytes[pos] = 0;
                    assert!(
                        FileSnapshot::is_binary(&bytes),
                        "case {case}: NUL byte at {pos} not flagged binary"
                    );
                    assert!(
                        FileSnapshot::decode_text(&bytes).is_none(),
                        "case {case}: NUL byte decoded as text"
                    );
                }
                _ => {
                    bytes.extend_from_slice(&[0xff, 0xfe, 0x80, 0x81]);
                    assert!(
                        FileSnapshot::is_binary(&bytes),
                        "case {case}: invalid UTF-8 not flagged binary"
                    );
                    assert!(
                        FileSnapshot::decode_text(&bytes).is_none(),
                        "case {case}: invalid UTF-8 decoded as text"
                    );
                }
            }
        }
    }

    /// Property test for 271589d65d, fc18c2c941, d70ce40c4e: classify_change_scope partitions
    /// workspace, session_tmp (ephemeral), and external paths without sibling prefix confusion;
    /// normalize_abs_path is idempotent and eliminates dot segments.
    #[test]
    fn prop_scope_classification_and_path_normalization() {
        let mut rng = SplitMix64(0xfc18_c2c9_4100_0001);
        let segs = ["alpha", "beta", "src", "pkg", "nested", "mod"];

        for case in 0..256 {
            let ws_name = segs[rng.usize(segs.len())];
            let ws = PathBuf::from(format!("/nonexistent_ws/{ws_name}"));
            let stmp = PathBuf::from(format!("/nonexistent_ws/{ws_name}_tmp"));
            let file = format!("{}/f_{case}.rs", segs[rng.usize(segs.len())]);

            assert_eq!(
                classify_change_scope(&ws.join(&file), &ws, Some(&stmp)),
                ChangeScope::Workspace
            );
            assert_eq!(
                classify_change_scope(&stmp.join(&file), &ws, Some(&stmp)),
                ChangeScope::Ephemeral
            );
            let sibling = PathBuf::from(format!("/nonexistent_ws/{ws_name}2/{file}"));
            assert_eq!(
                classify_change_scope(&sibling, &ws, Some(&stmp)),
                ChangeScope::External
            );

            let messy = PathBuf::from(format!("/a/./b/../{ws_name}/./{file}"));
            let norm = normalize_abs_path(&messy);
            assert_eq!(
                normalize_abs_path(&norm),
                norm,
                "case {case}: normalize_abs_path not idempotent"
            );
            assert_eq!(norm, PathBuf::from(format!("/a/{ws_name}/{file}")));
        }
    }

    /// Property test for 54ac317ab7: stream_name_from_index is injective across indices and
    /// expand_id_spec expands valid ranges into exact sequential ChangeIds.
    #[test]
    fn prop_stream_names_injective_and_expand_id_spec_exact() {
        let mut rng = SplitMix64(0x54ac_317a_b700_0001);
        let mut seen = std::collections::HashSet::new();
        for idx in 0..256 {
            let name = stream_name_from_index(idx);
            assert!(
                seen.insert(name.clone()),
                "duplicate stream name {name:?} at index {idx}"
            );
        }
        for case in 0..200 {
            let stream = stream_name_from_index(rng.usize(64));
            let start = (rng.usize(50) + 1) as u64;
            let len = (rng.usize(10) + 1) as u64;
            let end = start + len - 1;
            let first_id = ChangeId::new(&stream, start).expect("valid start id");
            let last_id = ChangeId::new(&stream, end).expect("valid end id");
            let spec = format!("{first_id}..{last_id}");
            let expanded = expand_id_spec(&spec).expect("valid id range");
            assert_eq!(
                expanded.len(),
                len as usize,
                "case {case}: range length mismatch"
            );
            for (offset, id) in expanded.iter().enumerate() {
                let want = ChangeId::new(&stream, start + offset as u64).expect("valid id");
                assert_eq!(id, &want);
            }
        }
    }
}

#[test]
fn classify_change_scope_rejects_parent_dir_traversal_and_escaping_symlink() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = tmp.path().join("workspace");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&ws).expect("create ws");
    fs::create_dir_all(&outside).expect("create outside");
    let outside_file = outside.join("secret.txt");
    fs::write(&outside_file, "secret").expect("write outside");

    // Lexical `..` escape must not be classified as Workspace.
    let escaped_lexical = ws.join("..").join("outside").join("secret.txt");
    assert_ne!(
        crate::classify_change_scope(&escaped_lexical, &ws, None),
        crate::ChangeScope::Workspace
    );

    // Symlink inside workspace pointing outside must not be classified as Workspace.
    #[cfg(unix)]
    {
        let link = ws.join("escape_link");
        std::os::unix::fs::symlink(&outside_file, &link).expect("symlink");
        assert_ne!(
            crate::classify_change_scope(&link, &ws, None),
            crate::ChangeScope::Workspace
        );
    }
}

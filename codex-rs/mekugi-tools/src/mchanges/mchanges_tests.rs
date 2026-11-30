use std::fs;

use codex_change_history::ChangeHistoryStore;
use codex_change_history::ChangeMetadata;
use codex_change_history::ChangeSourceKind;
use codex_change_history::CoverageStatus;
use codex_change_history::FileSnapshot;
use codex_change_history::FileState;
use codex_change_history::PendingFileChange;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::execute as run_mchanges;

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn list_summary_diff_history_and_path_scoped_revert_apply() {
    let dir = TempDir::new().expect("tempdir");
    let ws = dir.path().join("ws");
    let store_dir = dir.path().join("store");
    fs::create_dir_all(&ws).expect("ws");
    let store = ChangeHistoryStore::open(&store_dir).expect("open");

    let a_path = ws.join("a.txt");
    let b_path = ws.join("b.txt");
    let r1 = store
        .record_change(
            ChangeMetadata {
                thread_id: "thread-1".to_string(),
                session_id: "sess-1".to_string(),
                turn_id: "turn-1".to_string(),
                call_id: "call-1".to_string(),
                author: None,
                source_kind: ChangeSourceKind::ApplyPatch,
                workspace_root: ws,
                created_at: 1_700_000_000,
                exit_code: Some(0),
                summary: Some("update a and b".to_string()),
                claim_key: None,
            },
            vec![
                PendingFileChange {
                    rel_path: "a.txt".to_string(),
                    abs_path: a_path.clone(),
                    moved_from: None,
                    before: FileSnapshot::Present(b"line1\nline2\nline3\n".to_vec()),
                    after: FileSnapshot::Present(b"line1-mod\nline2\nline3\n".to_vec()),
                    coverage: CoverageStatus::Complete,
                    scope: codex_change_history::ChangeScope::Workspace,
                },
                PendingFileChange {
                    rel_path: "b.txt".to_string(),
                    abs_path: b_path.clone(),
                    moved_from: None,
                    before: FileSnapshot::Missing,
                    after: FileSnapshot::Present(b"brand-new\n".to_vec()),
                    coverage: CoverageStatus::Complete,
                    scope: codex_change_history::ChangeScope::Workspace,
                },
            ],
        )
        .expect("record r1");
    assert_eq!(r1.id.as_str(), "amber1");

    let store_str = store_dir.to_string_lossy().into_owned();

    // --list
    let list_out = run_mchanges(&args(&["--store", &store_str, "--list"]));
    assert_eq!(list_out.exit_code, 0);
    assert!(list_out.stdout.contains("amber1"));
    assert!(list_out.stdout.contains("apply_patch"));

    // --summary
    let sum_out = run_mchanges(&args(&["--store", &store_str, "amber1", "--summary"]));
    assert_eq!(sum_out.exit_code, 0);
    assert!(sum_out.stdout.contains("M a.txt"));
    assert!(sum_out.stdout.contains("A b.txt"));

    // --history
    let hist_out = run_mchanges(&args(&["--store", &store_str, "amber1", "--history"]));
    assert_eq!(hist_out.exit_code, 0);
    assert!(hist_out.stdout.contains("call=call-1"));

    // Default composed diff scoped to a.txt
    let diff_out = run_mchanges(&args(&["--store", &store_str, "amber1", "a.txt"]));
    assert_eq!(diff_out.exit_code, 0);
    assert!(diff_out.stdout.contains("-line1\n"));
    assert!(diff_out.stdout.contains("+line1-mod\n"));
    assert!(!diff_out.stdout.contains("b.txt"));

    // Write live workspace with an unrelated edit on line3 of a.txt.
    fs::write(&a_path, b"line1-mod\nline2\nline3-unrelated\n").expect("write a");
    fs::write(&b_path, b"brand-new\n").expect("write b");

    // Path-scoped revert of b.txt deletes b.txt and leaves a.txt untouched.
    let rev_b = run_mchanges(&args(&[
        "revert", "--store", &store_str, "--thread", "thread-1", "amber1", "b.txt",
    ]));
    assert_eq!(rev_b.exit_code, 0, "stderr: {}", rev_b.stderr);
    assert!(rev_b.stdout.contains("undo: mchanges revert amber2"));
    assert!(!b_path.exists());
    assert_eq!(
        fs::read_to_string(&a_path).expect("read a"),
        "line1-mod\nline2\nline3-unrelated\n"
    );

    // Reapply b.txt restores it.
    let app_b = run_mchanges(&args(&[
        "apply", "--store", &store_str, "--thread", "thread-1", "amber1", "b.txt",
    ]));
    assert_eq!(app_b.exit_code, 0, "stderr: {}", app_b.stderr);
    assert_eq!(fs::read_to_string(&b_path).expect("read b"), "brand-new\n");

    // Corrupt evidence must fail explicitly with exit code 1 rather than empty diff.
    let blob_hash = match &r1.files[0].after {
        FileState::Present { blob_hash, .. } => blob_hash.clone(),
        FileState::Missing => panic!("expected blob"),
    };
    fs::remove_file(store_dir.join("blobs").join(blob_hash)).expect("delete blob");
    let corrupt_out = run_mchanges(&args(&["--store", &store_str, "amber1"]));
    assert_eq!(corrupt_out.exit_code, 1);
    assert!(corrupt_out.stderr.contains("missing change evidence"));
}

#[test]
fn range_summary_omits_reverted_files_and_flags_external_write_gaps() {
    let dir = TempDir::new().expect("tempdir");
    let ws = dir.path().join("ws");
    let store_dir = dir.path().join("store");
    fs::create_dir_all(&ws).expect("ws");
    let store = ChangeHistoryStore::open(&store_dir).expect("open");

    let meta = |call: &str, kind: ChangeSourceKind| ChangeMetadata {
        thread_id: "thread-1".to_string(),
        session_id: "sess-1".to_string(),
        turn_id: format!("turn-{call}"),
        call_id: call.to_string(),
        author: None,
        source_kind: kind,
        workspace_root: ws.clone(),
        created_at: 1_700_000_000,
        exit_code: Some(0),
        summary: None,
        claim_key: None,
    };
    let file = |rel: &str, before: &[u8], after: &[u8]| PendingFileChange {
        rel_path: rel.to_string(),
        abs_path: ws.join(rel),
        moved_from: None,
        before: FileSnapshot::Present(before.to_vec()),
        after: FileSnapshot::Present(after.to_vec()),
        coverage: CoverageStatus::Complete,
        scope: codex_change_history::ChangeScope::Workspace,
    };

    store
        .record_change(
            meta("c1", ChangeSourceKind::ApplyPatch),
            vec![
                file("keep.rs", b"old\n", b"new\n"),
                file("restored.rs", b"orig\n", b"dirty\n"),
                file("gap.rs", b"g0\n", b"g1\n"),
            ],
        )
        .expect("amber1");
    store
        .record_change(
            meta("c2", ChangeSourceKind::VcsDiagnostic),
            vec![file("restored.rs", b"dirty\n", b"orig\n")],
        )
        .expect("amber2");
    store
        .record_change(
            meta("c3", ChangeSourceKind::ApplyPatch),
            vec![file("gap.rs", b"g1-external\n", b"g2\n")],
        )
        .expect("amber3");

    let store_str = store_dir.to_string_lossy().into_owned();
    let list_default = run_mchanges(&args(&["--store", &store_str, "--list"]));
    assert_eq!(list_default.exit_code, 0);
    assert!(!list_default.stdout.contains("amber2"));

    let list_history = run_mchanges(&args(&["--store", &store_str, "--list", "--history"]));
    assert_eq!(list_history.exit_code, 0);
    assert!(list_history.stdout.contains("amber2\tvcs_diagnostic"));

    let sum = run_mchanges(&args(&[
        "--store",
        &store_str,
        "amber1..amber3",
        "--summary",
    ]));
    assert_eq!(sum.exit_code, 0, "stderr: {}", sum.stderr);
    assert!(sum.stdout.contains("M keep.rs"));
    assert!(!sum.stdout.contains("restored.rs"));
    assert!(
        sum.stdout.contains("M gap.rs") && sum.stdout.contains("amber3: discontinuous baseline")
    );
    assert!(sum.stdout.contains("Total: 2 files"));
}

#[test]
fn mchanges_hides_ephemeral_and_unattributed_from_agent_views_but_allows_explicit_id() {
    let tmp = TempDir::new().expect("tempdir");
    let ws = tmp.path().join("ws");
    let store_dir = tmp.path().join("store");
    fs::create_dir_all(&ws).unwrap();
    let store = ChangeHistoryStore::open(&store_dir).unwrap();

    store
        .record_change(
            ChangeMetadata {
                thread_id: "agent-a".to_string(),
                session_id: "sess-1".to_string(),
                turn_id: "t1".to_string(),
                call_id: "c1".to_string(),
                author: Some(codex_change_history::ChangeAuthor::Agent {
                    thread_id: "agent-a".to_string(),
                }),
                source_kind: ChangeSourceKind::ShellWrite,
                workspace_root: ws.clone(),
                created_at: 1_700_000_000,
                exit_code: Some(0),
                summary: None,
                claim_key: None,
            },
            vec![
                PendingFileChange {
                    rel_path: "app.rs".to_string(),
                    abs_path: ws.join("app.rs"),
                    moved_from: None,
                    before: FileSnapshot::Missing,
                    after: FileSnapshot::Present(b"fn main() {}\n".to_vec()),
                    coverage: CoverageStatus::Complete,
                    scope: codex_change_history::ChangeScope::Workspace,
                },
                PendingFileChange {
                    rel_path: "/tmp/scratch.txt".to_string(),
                    abs_path: std::path::PathBuf::from("/tmp/scratch.txt"),
                    moved_from: None,
                    before: FileSnapshot::Missing,
                    after: FileSnapshot::Present(b"tmp-only\n".to_vec()),
                    coverage: CoverageStatus::Complete,
                    scope: codex_change_history::ChangeScope::Ephemeral,
                },
            ],
        )
        .unwrap();

    store
        .record_change(
            ChangeMetadata {
                thread_id: "agent-a".to_string(),
                session_id: "sess-1".to_string(),
                turn_id: "t2".to_string(),
                call_id: "c2".to_string(),
                author: None,
                source_kind: ChangeSourceKind::ShellWrite,
                workspace_root: ws.clone(),
                created_at: 1_700_000_001,
                exit_code: Some(0),
                summary: None,
                claim_key: None,
            },
            vec![PendingFileChange {
                rel_path: "/tmp/only.txt".to_string(),
                abs_path: std::path::PathBuf::from("/tmp/only.txt"),
                moved_from: None,
                before: FileSnapshot::Missing,
                after: FileSnapshot::Present(b"ephemeral\n".to_vec()),
                coverage: CoverageStatus::Complete,
                scope: codex_change_history::ChangeScope::Ephemeral,
            }],
        )
        .unwrap();

    store
        .record_change(
            ChangeMetadata {
                thread_id: String::new(),
                session_id: "sess-1".to_string(),
                turn_id: "t3".to_string(),
                call_id: "c3".to_string(),
                author: Some(codex_change_history::ChangeAuthor::Unattributed),
                source_kind: ChangeSourceKind::UserShell,
                workspace_root: ws.clone(),
                created_at: 1_700_000_002,
                exit_code: Some(0),
                summary: None,
                claim_key: None,
            },
            vec![PendingFileChange {
                rel_path: "manual.txt".to_string(),
                abs_path: ws.join("manual.txt"),
                moved_from: None,
                before: FileSnapshot::Missing,
                after: FileSnapshot::Present(b"by-user\n".to_vec()),
                coverage: CoverageStatus::Complete,
                scope: codex_change_history::ChangeScope::Workspace,
            }],
        )
        .unwrap();

    let s = store_dir.to_string_lossy().to_string();
    let mine_list = super::execute(&[
        "--list".into(),
        "--mine".into(),
        "--thread".into(),
        "agent-a".into(),
        "--store".into(),
        s.clone(),
    ]);
    assert_eq!(mine_list.exit_code, 0);
    assert!(mine_list.stdout.contains("amber1"), "{}", mine_list.stdout);
    assert!(!mine_list.stdout.contains("amber2"), "{}", mine_list.stdout);
    assert!(!mine_list.stdout.contains("shell1"), "{}", mine_list.stdout);

    let default_diff = super::execute(&[
        "--thread".into(),
        "agent-a".into(),
        "--store".into(),
        s.clone(),
    ]);
    assert_eq!(default_diff.exit_code, 0);
    assert!(
        default_diff.stdout.contains("app.rs"),
        "{}",
        default_diff.stdout
    );
    assert!(
        !default_diff.stdout.contains("tmp-only"),
        "{}",
        default_diff.stdout
    );

    let explicit_tmp = super::execute(&["amber2".into(), "--store".into(), s.clone()]);
    assert_eq!(explicit_tmp.exit_code, 0);
    assert!(
        explicit_tmp.stdout.contains("ephemeral"),
        "{}",
        explicit_tmp.stdout
    );

    let explicit_shell = super::execute(&["shell1".into(), "--store".into(), s]);
    assert_eq!(explicit_shell.exit_code, 0);
    assert!(
        explicit_shell.stdout.contains("by-user"),
        "{}",
        explicit_shell.stdout
    );
}

#[test]
fn mchanges_excludes_retained_binary_files_from_list_summary_diff_and_history() {
    let dir = TempDir::new().unwrap();
    let ws = dir.path().join("ws");
    let store_dir = dir.path().join("store");
    fs::create_dir_all(&ws).unwrap();
    let store = ChangeHistoryStore::open(&store_dir).unwrap();

    store
        .record_change(
            ChangeMetadata {
                thread_id: "agent-a".into(),
                session_id: "sess".into(),
                turn_id: "t1".into(),
                call_id: "c1".into(),
                author: None,
                source_kind: ChangeSourceKind::ShellWrite,
                workspace_root: ws.clone(),
                created_at: 100,
                exit_code: Some(0),
                summary: Some("sqlite".into()),
                claim_key: None,
            },
            vec![PendingFileChange {
                rel_path: "state.sqlite-shm".into(),
                abs_path: ws.join("state.sqlite-shm"),
                moved_from: None,
                before: FileSnapshot::Missing,
                after: FileSnapshot::Present(b"\x00\x01binary".to_vec()),
                coverage: CoverageStatus::Complete,
                scope: codex_change_history::ChangeScope::Workspace,
            }],
        )
        .unwrap();

    store
        .record_change(
            ChangeMetadata {
                thread_id: "agent-a".into(),
                session_id: "sess".into(),
                turn_id: "t2".into(),
                call_id: "c2".into(),
                author: None,
                source_kind: ChangeSourceKind::ShellWrite,
                workspace_root: ws.clone(),
                created_at: 101,
                exit_code: Some(0),
                summary: Some("edit".into()),
                claim_key: None,
            },
            vec![
                PendingFileChange {
                    rel_path: "go/bin/mekugi-app-server".into(),
                    abs_path: ws.join("go/bin/mekugi-app-server"),
                    moved_from: None,
                    before: FileSnapshot::Missing,
                    after: FileSnapshot::Present(b"\x7fELF\x02\x01\x01\x00".to_vec()),
                    coverage: CoverageStatus::Complete,
                    scope: codex_change_history::ChangeScope::Workspace,
                },
                PendingFileChange {
                    rel_path: "config.toml".into(),
                    abs_path: ws.join("config.toml"),
                    moved_from: None,
                    before: FileSnapshot::Missing,
                    after: FileSnapshot::Present(b"key = 1\n".to_vec()),
                    coverage: CoverageStatus::Complete,
                    scope: codex_change_history::ChangeScope::Workspace,
                },
            ],
        )
        .unwrap();

    let s = store_dir.to_string_lossy().to_string();
    for args in [
        vec!["--list".into(), "--store".into(), s.clone()],
        vec!["--summary".into(), "--store".into(), s.clone()],
        vec!["--store".into(), s.clone()],
        vec!["--history".into(), "--store".into(), s],
    ] {
        let out = super::execute(&args);
        assert_eq!(out.exit_code, 0, "args={args:?} stderr={}", out.stderr);
        assert!(
            out.stdout.contains("config.toml"),
            "args={args:?} stdout={}",
            out.stdout
        );
        assert!(
            !out.stdout.contains("state.sqlite-shm"),
            "args={args:?} stdout={}",
            out.stdout
        );
        assert!(
            !out.stdout.contains("mekugi-app-server"),
            "args={args:?} stdout={}",
            out.stdout
        );
        assert!(
            !out.stdout.contains("(binary)"),
            "args={args:?} stdout={}",
            out.stdout
        );
    }
}

#[test]
fn mchanges_filters_retained_vcs_diagnostic_worktree_captures_consistently() {
    let dir = TempDir::new().unwrap();
    let ws = dir.path().join("ws");
    let store_dir = dir.path().join("store");
    fs::create_dir_all(&ws).unwrap();
    let store = ChangeHistoryStore::open(&store_dir).unwrap();

    let file = |rel: &str, after: &[u8]| PendingFileChange {
        rel_path: rel.to_string(),
        abs_path: ws.join(rel),
        moved_from: None,
        before: FileSnapshot::Missing,
        after: FileSnapshot::Present(after.to_vec()),
        coverage: CoverageStatus::Complete,
        scope: codex_change_history::ChangeScope::Workspace,
    };
    let meta = |call: &str,
                thread_id: &str,
                author: Option<codex_change_history::ChangeAuthor>,
                source_kind: ChangeSourceKind,
                summary: Option<&str>| ChangeMetadata {
        thread_id: thread_id.to_string(),
        session_id: "sess".to_string(),
        turn_id: format!("turn-{call}"),
        call_id: call.to_string(),
        author,
        source_kind,
        workspace_root: ws.clone(),
        created_at: 100,
        exit_code: Some(0),
        summary: summary.map(str::to_string),
        claim_key: None,
    };

    let real = store
        .record_change(
            meta(
                "c1",
                "agent-a",
                None,
                ChangeSourceKind::ApplyPatch,
                Some("edit"),
            ),
            vec![file("real.rs", b"fn real() {}\n")],
        )
        .unwrap();
    let retained_wt = store
        .record_change(
            meta(
                "c2",
                "agent-a",
                None,
                ChangeSourceKind::ShellWrite,
                Some("git worktree add .worktrees/task -b task"),
            ),
            vec![file(".worktrees/task/checked.rs", b"fn wt() {}\n")],
        )
        .unwrap();
    let mixed = store
        .record_change(
            meta(
                "c3",
                "agent-a",
                None,
                ChangeSourceKind::ShellWrite,
                Some("git worktree add .worktrees/task2 -b task2 && echo hi > mixed.rs"),
            ),
            vec![file("mixed.rs", b"hi\n")],
        )
        .unwrap();
    let native_vcs = store
        .record_change(
            meta(
                "c4",
                "agent-a",
                None,
                ChangeSourceKind::VcsDiagnostic,
                Some("git checkout -- restored.rs"),
            ),
            vec![file("restored.rs", b"restored\n")],
        )
        .unwrap();
    let user_wt = store
        .record_change(
            meta(
                "c5",
                "",
                Some(codex_change_history::ChangeAuthor::Unattributed),
                ChangeSourceKind::UserShell,
                Some("git worktree remove --force .worktrees/task"),
            ),
            vec![file(".worktrees/task/removed.rs", b"bye\n")],
        )
        .unwrap();

    let s = store_dir.to_string_lossy().to_string();

    // Default --list excludes retained worktree captures and native VcsDiagnostic.
    let list = run_mchanges(&args(&["--store", &s, "--list"]));
    assert_eq!(list.exit_code, 0);
    assert!(list.stdout.contains(real.id.as_str()), "{}", list.stdout);
    assert!(list.stdout.contains(mixed.id.as_str()), "{}", list.stdout);
    assert!(
        !list.stdout.contains(retained_wt.id.as_str()),
        "{}",
        list.stdout
    );
    assert!(
        !list.stdout.contains(native_vcs.id.as_str()),
        "{}",
        list.stdout
    );
    assert!(
        !list.stdout.contains(user_wt.id.as_str()),
        "{}",
        list.stdout
    );

    // Explicit-ID --list without --history matches native VcsDiagnostic by excluding both.
    let list_explicit_wt = run_mchanges(&args(&["--store", &s, "--list", retained_wt.id.as_str()]));
    let list_explicit_vcs = run_mchanges(&args(&["--store", &s, "--list", native_vcs.id.as_str()]));
    assert_eq!(list_explicit_wt.stdout, "No captured changes.\n");
    assert_eq!(list_explicit_vcs.stdout, "No captured changes.\n");

    // --list --history includes both retained worktree and native VcsDiagnostic.
    let list_hist = run_mchanges(&args(&["--store", &s, "--list", "--history"]));
    assert_eq!(list_hist.exit_code, 0);
    for id in [
        &real.id,
        &retained_wt.id,
        &mixed.id,
        &native_vcs.id,
        &user_wt.id,
    ] {
        assert!(
            list_hist.stdout.contains(id.as_str()),
            "{}",
            list_hist.stdout
        );
    }
    let list_hist_explicit = run_mchanges(&args(&[
        "--store",
        &s,
        "--list",
        "--history",
        retained_wt.id.as_str(),
    ]));
    assert!(
        list_hist_explicit.stdout.contains(retained_wt.id.as_str()),
        "{}",
        list_hist_explicit.stdout
    );

    // Default diff and --summary exclude retained worktree captures and keep real/mixed edits.
    for cmd in [args(&["--store", &s]), args(&["--store", &s, "--summary"])] {
        let out = run_mchanges(&cmd);
        assert_eq!(out.exit_code, 0, "cmd={cmd:?} stderr={}", out.stderr);
        assert!(
            out.stdout.contains("real.rs"),
            "cmd={cmd:?} stdout={}",
            out.stdout
        );
        assert!(
            out.stdout.contains("mixed.rs"),
            "cmd={cmd:?} stdout={}",
            out.stdout
        );
        assert!(
            !out.stdout.contains("checked.rs"),
            "cmd={cmd:?} stdout={}",
            out.stdout
        );
        assert!(
            !out.stdout.contains("restored.rs"),
            "cmd={cmd:?} stdout={}",
            out.stdout
        );
        assert!(
            !out.stdout.contains("removed.rs"),
            "cmd={cmd:?} stdout={}",
            out.stdout
        );
    }

    // --history and explicit ID review still show retained worktree captures.
    let hist = run_mchanges(&args(&["--store", &s, "--history"]));
    assert_eq!(hist.exit_code, 0);
    assert!(
        hist.stdout.contains(retained_wt.id.as_str()),
        "{}",
        hist.stdout
    );
    assert!(
        hist.stdout.contains(native_vcs.id.as_str()),
        "{}",
        hist.stdout
    );
    assert!(hist.stdout.contains(user_wt.id.as_str()), "{}", hist.stdout);

    let explicit_summary = run_mchanges(&args(&[
        "--store",
        &s,
        retained_wt.id.as_str(),
        "--summary",
    ]));
    assert_eq!(explicit_summary.exit_code, 0);
    assert!(
        explicit_summary
            .stdout
            .contains(".worktrees/task/checked.rs"),
        "{}",
        explicit_summary.stdout
    );
}

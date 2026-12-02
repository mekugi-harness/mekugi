use std::fs;
use std::path::PathBuf;

use codex_change_history::{
    ChangeAuthor, ChangeHistoryStore, ChangeMetadata, ChangeRecord, ChangeScope, ChangeSourceKind,
    CoverageStatus, FileSnapshot, FileState, PendingFileChange,
};
use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::execute as run_mchanges;

struct Fixture {
    _dir: TempDir,
    ws: PathBuf,
    store_dir: PathBuf,
    store: ChangeHistoryStore,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let ws = dir.path().join("ws");
        let store_dir = dir.path().join("store");
        fs::create_dir_all(&ws).expect("ws");
        let store = ChangeHistoryStore::open(&store_dir).expect("open");
        Self {
            _dir: dir,
            ws,
            store_dir,
            store,
        }
    }

    fn store_arg(&self) -> String {
        self.store_dir.to_string_lossy().into_owned()
    }

    fn run(&self, extra: &[&str]) -> crate::ToolOutput {
        let s = self.store_arg();
        let mut argv: Vec<String> = extra.iter().map(|a| (*a).to_string()).collect();
        argv.push("--store".into());
        argv.push(s);
        run_mchanges(&argv)
    }

    fn file(&self, rel: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> PendingFileChange {
        PendingFileChange {
            rel_path: rel.to_string(),
            abs_path: self.ws.join(rel),
            moved_from: None,
            before: before.map_or(FileSnapshot::Missing, |b| FileSnapshot::Present(b.to_vec())),
            after: after.map_or(FileSnapshot::Missing, |b| FileSnapshot::Present(b.to_vec())),
            coverage: CoverageStatus::Complete,
            scope: ChangeScope::Workspace,
        }
    }

    fn ephemeral(&self, path: &str, after: &[u8]) -> PendingFileChange {
        PendingFileChange {
            rel_path: path.to_string(),
            abs_path: PathBuf::from(path),
            moved_from: None,
            before: FileSnapshot::Missing,
            after: FileSnapshot::Present(after.to_vec()),
            coverage: CoverageStatus::Complete,
            scope: ChangeScope::Ephemeral,
        }
    }

    fn record(
        &self,
        thread_id: &str,
        call_id: &str,
        author: Option<ChangeAuthor>,
        source_kind: ChangeSourceKind,
        summary: Option<&str>,
        files: Vec<PendingFileChange>,
    ) -> ChangeRecord {
        self.store
            .record_change(
                ChangeMetadata {
                    thread_id: thread_id.to_string(),
                    session_id: "sess-1".to_string(),
                    turn_id: format!("turn-{call_id}"),
                    call_id: call_id.to_string(),
                    author,
                    source_kind,
                    workspace_root: self.ws.clone(),
                    created_at: 1_700_000_000,
                    exit_code: Some(0),
                    summary: summary.map(str::to_string),
                    claim_key: None,
                },
                files,
            )
            .expect("record")
    }
}

#[test]
fn list_summary_diff_history_and_path_scoped_revert_apply() {
    let f = Fixture::new();
    let (a_path, b_path) = (f.ws.join("a.txt"), f.ws.join("b.txt"));
    let r1 = f.record(
        "thread-1",
        "call-1",
        None,
        ChangeSourceKind::ApplyPatch,
        Some("update a and b"),
        vec![
            f.file(
                "a.txt",
                Some(b"line1\nline2\nline3\n"),
                Some(b"line1-mod\nline2\nline3\n"),
            ),
            f.file("b.txt", None, Some(b"brand-new\n")),
        ],
    );
    assert_eq!(r1.id.as_str(), "amber1");

    let list_out = f.run(&["--list"]);
    assert_eq!(list_out.exit_code, 0);
    assert!(list_out.stdout.contains("amber1") && list_out.stdout.contains("apply_patch"));

    let sum_out = f.run(&["amber1", "--summary"]);
    assert_eq!(sum_out.exit_code, 0);
    assert!(sum_out.stdout.contains("M a.txt") && sum_out.stdout.contains("A b.txt"));

    let hist_out = f.run(&["amber1", "--history"]);
    assert_eq!(hist_out.exit_code, 0);
    assert!(hist_out.stdout.contains("call=call-1"));

    let diff_out = f.run(&["amber1", "a.txt"]);
    assert_eq!(diff_out.exit_code, 0);
    assert!(diff_out.stdout.contains("-line1\n") && diff_out.stdout.contains("+line1-mod\n"));
    assert!(!diff_out.stdout.contains("b.txt"));

    fs::write(&a_path, b"line1-mod\nline2\nline3-unrelated\n").expect("write a");
    fs::write(&b_path, b"brand-new\n").expect("write b");

    let rev_b = f.run(&["revert", "--thread", "thread-1", "amber1", "b.txt"]);
    assert_eq!(rev_b.exit_code, 0, "stderr: {}", rev_b.stderr);
    assert!(rev_b.stdout.contains("undo: mchanges revert amber2") && !b_path.exists());
    assert_eq!(
        fs::read_to_string(&a_path).expect("read a"),
        "line1-mod\nline2\nline3-unrelated\n"
    );

    let app_b = f.run(&["apply", "--thread", "thread-1", "amber1", "b.txt"]);
    assert_eq!(app_b.exit_code, 0, "stderr: {}", app_b.stderr);
    assert_eq!(fs::read_to_string(&b_path).expect("read b"), "brand-new\n");

    let FileState::Present { blob_hash, .. } = &r1.files[0].after else {
        panic!("expected blob");
    };
    fs::remove_file(f.store_dir.join("blobs").join(blob_hash)).expect("delete blob");
    let corrupt_out = f.run(&["amber1"]);
    assert_eq!(corrupt_out.exit_code, 1);
    assert!(corrupt_out.stderr.contains("missing change evidence"));
}

#[test]
fn range_summary_omits_reverted_files_and_flags_external_write_gaps() {
    let f = Fixture::new();
    f.record(
        "thread-1",
        "c1",
        None,
        ChangeSourceKind::ApplyPatch,
        None,
        vec![
            f.file("keep.rs", Some(b"old\n"), Some(b"new\n")),
            f.file("restored.rs", Some(b"orig\n"), Some(b"dirty\n")),
            f.file("gap.rs", Some(b"g0\n"), Some(b"g1\n")),
        ],
    );
    f.record(
        "thread-1",
        "c2",
        None,
        ChangeSourceKind::VcsDiagnostic,
        None,
        vec![f.file("restored.rs", Some(b"dirty\n"), Some(b"orig\n"))],
    );
    f.record(
        "thread-1",
        "c3",
        None,
        ChangeSourceKind::ApplyPatch,
        None,
        vec![f.file("gap.rs", Some(b"g1-external\n"), Some(b"g2\n"))],
    );

    let list_default = f.run(&["--list"]);
    assert_eq!(list_default.exit_code, 0);
    assert!(!list_default.stdout.contains("amber2"));

    let list_history = f.run(&["--list", "--history"]);
    assert_eq!(list_history.exit_code, 0);
    assert!(list_history.stdout.contains("amber2\tvcs_diagnostic"));

    let sum = f.run(&["amber1..amber3", "--summary"]);
    assert_eq!(sum.exit_code, 0, "stderr: {}", sum.stderr);
    assert!(sum.stdout.contains("M keep.rs") && !sum.stdout.contains("restored.rs"));
    assert!(
        sum.stdout.contains("M gap.rs") && sum.stdout.contains("amber3: discontinuous baseline")
    );
    assert!(sum.stdout.contains("Total: 2 files"));
}

#[test]
fn mchanges_hides_ephemeral_and_unattributed_from_agent_views_but_allows_explicit_id() {
    let f = Fixture::new();
    f.record(
        "agent-a",
        "c1",
        Some(ChangeAuthor::Agent {
            thread_id: "agent-a".into(),
        }),
        ChangeSourceKind::ShellWrite,
        None,
        vec![
            f.file("app.rs", None, Some(b"fn main() {}\n")),
            f.ephemeral("/tmp/scratch.txt", b"tmp-only\n"),
        ],
    );
    f.record(
        "agent-a",
        "c2",
        None,
        ChangeSourceKind::ShellWrite,
        None,
        vec![f.ephemeral("/tmp/only.txt", b"ephemeral\n")],
    );
    f.record(
        "",
        "c3",
        Some(ChangeAuthor::Unattributed),
        ChangeSourceKind::UserShell,
        None,
        vec![f.file("manual.txt", None, Some(b"by-user\n"))],
    );

    let mine_list = f.run(&["--list", "--mine", "--thread", "agent-a"]);
    assert_eq!(mine_list.exit_code, 0);
    assert!(
        mine_list.stdout.contains("amber1")
            && !mine_list.stdout.contains("amber2")
            && !mine_list.stdout.contains("shell1")
    );

    let default_diff = f.run(&["--thread", "agent-a"]);
    assert_eq!(default_diff.exit_code, 0);
    assert!(default_diff.stdout.contains("app.rs") && !default_diff.stdout.contains("tmp-only"));

    let explicit_tmp = f.run(&["amber2"]);
    assert_eq!(explicit_tmp.exit_code, 0);
    assert!(explicit_tmp.stdout.contains("ephemeral"));

    let explicit_shell = f.run(&["shell1"]);
    assert_eq!(explicit_shell.exit_code, 0);
    assert!(explicit_shell.stdout.contains("by-user"));
}

#[test]
fn mchanges_excludes_retained_binary_files_from_list_summary_diff_and_history() {
    let f = Fixture::new();
    f.record(
        "agent-a",
        "c1",
        None,
        ChangeSourceKind::ShellWrite,
        Some("sqlite"),
        vec![f.file("state.sqlite-shm", None, Some(b"\x00\x01binary"))],
    );
    f.record(
        "agent-a",
        "c2",
        None,
        ChangeSourceKind::ShellWrite,
        Some("edit"),
        vec![
            f.file(
                "go/bin/mekugi-app-server",
                None,
                Some(b"\x7fELF\x02\x01\x01\x00"),
            ),
            f.file("config.toml", None, Some(b"key = 1\n")),
        ],
    );

    for cmd in [&["--list"][..], &["--summary"], &[], &["--history"]] {
        let out = f.run(cmd);
        assert_eq!(out.exit_code, 0, "cmd={cmd:?} stderr={}", out.stderr);
        assert!(
            out.stdout.contains("config.toml"),
            "cmd={cmd:?} stdout={}",
            out.stdout
        );
        for forbidden in ["state.sqlite-shm", "mekugi-app-server", "(binary)"] {
            assert!(
                !out.stdout.contains(forbidden),
                "cmd={cmd:?} stdout={}",
                out.stdout
            );
        }
    }
}

#[test]
fn mchanges_filters_retained_vcs_diagnostic_worktree_captures_consistently() {
    let f = Fixture::new();
    let real = f.record(
        "agent-a",
        "c1",
        None,
        ChangeSourceKind::ApplyPatch,
        Some("edit"),
        vec![f.file("real.rs", None, Some(b"fn real() {}\n"))],
    );
    let retained_wt = f.record(
        "agent-a",
        "c2",
        None,
        ChangeSourceKind::ShellWrite,
        Some("git worktree add .worktrees/task -b task"),
        vec![f.file(".worktrees/task/checked.rs", None, Some(b"fn wt() {}\n"))],
    );
    let mixed = f.record(
        "agent-a",
        "c3",
        None,
        ChangeSourceKind::ShellWrite,
        Some("git worktree add .worktrees/task2 -b task2 && echo hi > mixed.rs"),
        vec![f.file("mixed.rs", None, Some(b"hi\n"))],
    );
    let native_vcs = f.record(
        "agent-a",
        "c4",
        None,
        ChangeSourceKind::VcsDiagnostic,
        Some("git checkout -- restored.rs"),
        vec![f.file("restored.rs", None, Some(b"restored\n"))],
    );
    let user_wt = f.record(
        "",
        "c5",
        Some(ChangeAuthor::Unattributed),
        ChangeSourceKind::UserShell,
        Some("git worktree remove --force .worktrees/task"),
        vec![f.file(".worktrees/task/removed.rs", None, Some(b"bye\n"))],
    );

    let list = f.run(&["--list"]);
    assert_eq!(list.exit_code, 0);
    for shown in [&real.id, &mixed.id] {
        assert!(list.stdout.contains(shown.as_str()), "{}", list.stdout);
    }
    for hidden in [&retained_wt.id, &native_vcs.id, &user_wt.id] {
        assert!(!list.stdout.contains(hidden.as_str()), "{}", list.stdout);
    }

    assert_eq!(
        f.run(&["--list", retained_wt.id.as_str()]).stdout,
        "No captured changes.\n"
    );
    assert_eq!(
        f.run(&["--list", native_vcs.id.as_str()]).stdout,
        "No captured changes.\n"
    );

    let list_hist = f.run(&["--list", "--history"]);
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
    assert!(
        f.run(&["--list", "--history", retained_wt.id.as_str()])
            .stdout
            .contains(retained_wt.id.as_str())
    );

    for cmd in [&[][..], &["--summary"]] {
        let out = f.run(cmd);
        assert_eq!(out.exit_code, 0, "cmd={cmd:?} stderr={}", out.stderr);
        assert!(
            out.stdout.contains("real.rs") && out.stdout.contains("mixed.rs"),
            "{}",
            out.stdout
        );
        for hidden in ["checked.rs", "restored.rs", "removed.rs"] {
            assert!(!out.stdout.contains(hidden), "{}", out.stdout);
        }
    }

    let hist = f.run(&["--history"]);
    assert_eq!(hist.exit_code, 0);
    for id in [&retained_wt.id, &native_vcs.id, &user_wt.id] {
        assert!(hist.stdout.contains(id.as_str()), "{}", hist.stdout);
    }
    let explicit_summary = f.run(&[retained_wt.id.as_str(), "--summary"]);
    assert_eq!(explicit_summary.exit_code, 0);
    assert!(
        explicit_summary
            .stdout
            .contains(".worktrees/task/checked.rs")
    );
}

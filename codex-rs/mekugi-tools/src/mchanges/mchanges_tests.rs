use std::fs;
use std::path::PathBuf;

use codex_change_history::{
    ChangeAuthor, ChangeHistoryStore, ChangeMetadata, ChangeRecord, ChangeScope, ChangeSourceKind,
    CoverageStatus, EntryKind, FileChangeKind, FileEvidence, FileSnapshot, FileState,
    PendingFileChange,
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
        ChangeSourceKind::MchangesApply,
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
    assert!(list_out.stdout.contains("amber1") && list_out.stdout.contains("mchanges_apply"));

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
fn mixed_index_keeps_readable_records_and_does_not_reuse_retired_ids() {
    let f = Fixture::new();
    let record = f.record(
        "thread-1",
        "call-1",
        None,
        ChangeSourceKind::MchangesApply,
        None,
        vec![f.file("keep.txt", None, Some(b"keep\n"))],
    );
    let path = f.store_dir.join("index.json");
    let mut index: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let entries = index["entries"].as_array_mut().unwrap();
    for (i, source) in ["shell_write", "user_shell", "apply_patch", "vcs_diagnostic"]
        .into_iter()
        .enumerate()
    {
        let mut retired = entries[0].clone();
        retired["source_kind"] = source.into();
        retired["id"] = format!("amber{}", i + 2).into();
        retired["sequence"] = (i + 2).into();
        entries.push(retired);
    }
    index["next_sequence"] = 6.into();
    index["stream_next"][record.id.stream()] = 6.into();
    fs::write(&path, serde_json::to_vec(&index).unwrap()).unwrap();

    let list = f.run(&["--list"]);
    assert_eq!(list.exit_code, 0, "{}", list.stderr);
    assert_eq!(list.stdout.lines().count(), 1);
    let read = f.run(&["amber1..5"]);
    assert_eq!(read.exit_code, 1);
    assert!(read.stdout.contains("+keep"));
    for id in ["amber2", "amber3", "amber4", "amber5"] {
        assert!(
            read.stderr.contains(&format!("unknown change ID `{id}`")),
            "{}",
            read.stderr
        );
    }
    fs::write(f.ws.join("keep.txt"), b"keep\n").unwrap();
    let undo = f.run(&["revert", "--thread", "thread-1", record.id.as_str()]);
    assert_eq!(undo.exit_code, 0, "{}", undo.stderr);
    assert!(!f.ws.join("keep.txt").exists());
    let entries = f.store.list_entries().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].id.as_str(), "amber6");
    assert_eq!(entries[1].sequence, 6);
}

#[test]
fn reads_keep_valid_ids_and_report_unavailable_ids() {
    let f = Fixture::new();
    for path in ["AGENTS.md", "missing.txt", "corrupt.txt", "later.txt"] {
        f.record(
            "thread-1",
            path,
            None,
            ChangeSourceKind::MchangesApply,
            None,
            vec![f.file(path, Some(b"before\n"), Some(b"after\n"))],
        );
    }
    let records = f.store_dir.join("records");
    fs::remove_file(records.join("amber2.json")).expect("remove record");
    fs::write(records.join("amber3.json"), b"{").expect("corrupt record");

    let unknown = "mchanges: unknown change ID `amber999999`\n";
    for mut args in [
        vec![],
        vec!["--summary"],
        vec!["--list"],
        vec!["--history"],
        vec!["--list", "--history"],
    ] {
        let read = |selection: &[&str]| {
            let mut invocation = args.clone();
            invocation.extend_from_slice(selection);
            invocation.extend(["AGENTS.md", "later.txt"]);
            f.run(&invocation)
        };
        let expected = read(&["amber1", "amber4"]);
        assert_eq!(expected.exit_code, 0, "{args:?}");
        assert!(expected.stdout.contains("AGENTS.md"), "{args:?}");
        assert!(expected.stdout.contains("later.txt"), "{args:?}");
        let mixed = read(&["amber999999", "amber1", "amber4"]);
        assert_eq!(mixed.stdout, expected.stdout, "{args:?}");
        assert_eq!(mixed.stderr, unknown, "{args:?}");
        assert_eq!(mixed.exit_code, 1, "{args:?}");

        let range = read(&["amber1..5"]);
        assert_eq!(range.stdout, expected.stdout, "{args:?}");
        assert_eq!(range.exit_code, 1, "{args:?}");
        let diagnostics: Vec<_> = range.stderr.lines().collect();
        assert_eq!(diagnostics.len(), 3, "{args:?}: {}", range.stderr);
        for expected in [
            "mchanges: missing change evidence for `amber2`:",
            "mchanges: corrupt change evidence for `amber3`:",
            "mchanges: unknown change ID `amber5`",
        ] {
            assert!(
                diagnostics.iter().any(|line| line.starts_with(expected)),
                "{args:?}: {diagnostics:?}"
            );
        }

        args.push("amber999999");
        assert_eq!(
            f.run(&args),
            crate::ToolOutput {
                stdout: String::new(),
                stderr: unknown.to_string(),
                exit_code: 1,
            },
            "{args:?}"
        );
    }
}

#[test]
fn diff_and_summary_keep_readable_files_when_a_blob_is_missing() {
    let f = Fixture::new();
    f.record(
        "thread-1",
        "before",
        None,
        ChangeSourceKind::MchangesApply,
        None,
        vec![f.file("before.txt", None, Some(b"first record\n"))],
    );
    let record = f.record(
        "thread-1",
        "partial",
        None,
        ChangeSourceKind::MchangesApply,
        None,
        vec![
            f.file("missing.txt", None, Some(b"lost contents\n")),
            f.file("readable.txt", None, Some(b"kept contents\n")),
        ],
    );
    let missing = record
        .files
        .iter()
        .find(|f| f.rel_path == "missing.txt")
        .expect("missing file evidence");
    let FileState::Present { blob_hash, .. } = &missing.after else {
        panic!("expected blob");
    };
    fs::remove_file(f.store_dir.join("blobs").join(blob_hash)).expect("delete blob");

    for mut args in [vec![], vec!["--summary"]] {
        args.push("amber1..2");
        let partial = f.run(&args);
        assert_eq!(partial.exit_code, 1, "{args:?}");
        assert_eq!(
            partial.stderr,
            format!("mchanges: missing change evidence for `amber2`: missing blob {blob_hash}\n")
        );

        args.extend(["before.txt", "readable.txt"]);
        let filtered = f.run(&args);
        assert_eq!(filtered.exit_code, 0, "{args:?}");
        assert!(filtered.stderr.is_empty(), "{args:?}");
        assert!(filtered.stdout.contains("before.txt"), "{args:?}");
        assert!(filtered.stdout.contains("readable.txt"), "{args:?}");
        assert_eq!(partial.stdout, filtered.stdout, "{args:?}");
    }
}

#[test]
fn apply_and_revert_reject_a_mixed_selection_without_writes() {
    let f = Fixture::new();
    let path = f.ws.join("AGENTS.md");
    f.record(
        "thread-1",
        "edit",
        None,
        ChangeSourceKind::MchangesApply,
        None,
        vec![f.file("AGENTS.md", Some(b"before\n"), Some(b"after\n"))],
    );
    let entries = f.store.list_entries().expect("entries before");
    for (operation, live) in [
        ("apply", b"before\n".as_slice()),
        ("revert", b"after\n".as_slice()),
    ] {
        fs::write(&path, live).expect("set live file");
        let result = f.run(&[operation, "amber1", "amber999999", "AGENTS.md"]);
        assert_eq!(
            result,
            crate::ToolOutput {
                stdout: String::new(),
                stderr: "mchanges: unknown change ID `amber999999`\n".to_string(),
                exit_code: 1,
            },
            "{operation}"
        );
        assert_eq!(fs::read(&path).expect("live file"), live, "{operation}");
        assert_eq!(
            f.store.list_entries().expect("entries after"),
            entries,
            "{operation}"
        );
    }
}

#[test]
fn range_summary_omits_reverted_files_and_flags_external_write_gaps() {
    let f = Fixture::new();
    f.record(
        "thread-1",
        "c1",
        None,
        ChangeSourceKind::MchangesApply,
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
        ChangeSourceKind::MchangesRevert,
        None,
        vec![f.file("restored.rs", Some(b"dirty\n"), Some(b"orig\n"))],
    );
    f.record(
        "thread-1",
        "c3",
        None,
        ChangeSourceKind::MchangesApply,
        None,
        vec![f.file("gap.rs", Some(b"g1-external\n"), Some(b"g2\n"))],
    );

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
        ChangeSourceKind::MchangesApply,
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
        ChangeSourceKind::MchangesApply,
        None,
        vec![f.ephemeral("/tmp/only.txt", b"ephemeral\n")],
    );
    f.record(
        "",
        "c3",
        Some(ChangeAuthor::Unattributed),
        ChangeSourceKind::MchangesApply,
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
fn mchanges_review_keeps_only_ordinary_files_in_a_mixed_task_capture() {
    let fixture = Fixture::new();
    let mut ledger = fixture.file("codex-session.json", None, Some(b"private task contents\n"));
    ledger.scope = ChangeScope::TaskLedger;
    let record = fixture.record(
        "main",
        "mixed",
        None,
        ChangeSourceKind::AgentFs,
        None,
        vec![
            ledger,
            fixture.file("workspace.txt", None, Some(b"normal edit\n")),
        ],
    );
    let review = fixture.run(&[record.id.as_str()]);
    assert_eq!(review.exit_code, 0, "{}", review.stderr);
    assert!(review.stdout.contains("+normal edit"), "{}", review.stdout);
    assert!(!review.stdout.contains("codex-session.json"));
    assert!(!review.stdout.contains("private task contents"));

    let task = fixture.ws.join("codex-session.json");
    let workspace = fixture.ws.join("workspace.txt");
    fs::write(&task, b"private task contents\n").unwrap();
    fs::write(&workspace, b"normal edit\n").unwrap();
    let refused = fixture.run(&["revert", record.id.as_str()]);
    assert_ne!(refused.exit_code, 0);
    assert!(
        refused
            .stderr
            .contains("task files require task-aware rewind")
    );
    assert_eq!(fs::read(task).unwrap(), b"private task contents\n");
    assert_eq!(fs::read(workspace).unwrap(), b"normal edit\n");
}

#[test]
fn mchanges_excludes_retained_binary_files_from_list_summary_diff_and_history() {
    let f = Fixture::new();
    f.record(
        "agent-a",
        "c1",
        None,
        ChangeSourceKind::MchangesApply,
        Some("sqlite"),
        vec![f.file("state.sqlite-shm", None, Some(b"\x00\x01binary"))],
    );
    f.record(
        "agent-a",
        "c2",
        None,
        ChangeSourceKind::MchangesApply,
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
fn mchanges_reviews_entry_identity_separately_from_text_lines() {
    let f = Fixture::new();
    let blob = |bytes: &[u8], kind| f.store.stage_blob(bytes, kind).unwrap();
    let entry = |path: &str, before: FileState, after: FileState| FileEvidence {
        ui_spec: None,
        rel_path: path.into(),
        abs_path: f.ws.join(path),
        kind: FileChangeKind::from_endpoints(&before, &after),
        moved_from: None,
        before,
        after,
        scope: ChangeScope::Workspace,
        coverage: CoverageStatus::Complete,
    };
    let regular = EntryKind::GitRegular { executable: false };
    let chmod = entry(
        "script",
        blob(b"run\n", regular),
        blob(b"run\n", EntryKind::GitRegular { executable: true }),
    );
    let bin = entry(
        "artifact",
        blob(b"\x00old", regular),
        blob(b"\x00new", regular),
    );
    let link = entry(
        "link",
        FileState::Missing,
        blob(b"script", EntryKind::Symlink),
    );
    let dir = entry(
        "empty",
        FileState::Missing,
        blob(b"", EntryKind::Directory { mode: 0o750 }),
    );
    f.store
        .record_evidence(
            ChangeMetadata {
                thread_id: "worker".into(),
                session_id: "session".into(),
                turn_id: "turn".into(),
                call_id: "format".into(),
                author: None,
                source_kind: ChangeSourceKind::GitShell,
                workspace_root: f.ws.clone(),
                created_at: 1,
                exit_code: Some(1),
                summary: Some("git worktree add .worktrees/work".into()),
            },
            vec![chmod, bin, link, dir],
            None,
            None,
        )
        .unwrap();
    for mode in [vec!["--list"], vec!["--summary"], vec!["--history"], vec![]] {
        let out = f.run(&mode);
        assert_eq!(out.exit_code, 0, "{}", out.stderr);
        for path in ["script", "artifact", "link", "empty"] {
            assert!(out.stdout.contains(path), "{mode:?}: {}", out.stdout);
        }
    }
    let patch = f.run(&["amber1"]).stdout;
    for fragment in [
        "old mode 100644\nnew mode 100755",
        "Binary files a/artifact and b/artifact differ",
        "new entry directory 0750",
        "new file mode 120000",
        "+script",
    ] {
        assert!(patch.contains(fragment), "{patch}");
    }
    assert!(!patch.contains('\0'));
    assert_eq!(
        f.run(&["--summary", "amber1", "script"]).stdout,
        "M script\t(+0/-0)\nTotal: 1 files (+0/-0)\n"
    );
}

#[test]
fn absent_store_is_empty_but_invalid_stores_report_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("history");
    let read = || {
        run_mchanges(&[
            "--list".into(),
            "--store".into(),
            root.display().to_string(),
        ])
    };
    let missing = read();
    assert_eq!(missing.exit_code, 0);
    assert_eq!(missing.stdout, "No captured changes.\n");
    fs::write(&root, b"not a directory").unwrap();
    let invalid = read();
    assert_ne!(invalid.exit_code, 0);
    assert!(invalid.stdout.is_empty());
    assert!(invalid.stderr.contains("not a directory"));
    fs::remove_file(&root).unwrap();
    fs::create_dir(&root).unwrap();
    #[cfg(unix)]
    {
        let index = root.join("index.json");
        std::os::unix::fs::symlink("missing", &index).unwrap();
        assert_ne!(read().exit_code, 0);
        fs::remove_file(index).unwrap();
    }
    fs::create_dir(root.join("index.json")).unwrap();
    let unreadable = read();
    assert_ne!(unreadable.exit_code, 0);
    assert!(unreadable.stdout.is_empty());
    assert!(unreadable.stderr.contains("read index"));
}

#[test]
fn mchanges_export_applies_cleanly_with_git_apply() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let f = Fixture::new();
    let base_repo = f._dir.path().join("base");
    fs::create_dir_all(base_repo.join("sub")).expect("create base repo");
    fs::write(base_repo.join("existing.txt"), b"alpha\nbeta\n").expect("write existing");
    fs::write(base_repo.join("legacy_del.txt"), b"legacy gone\n").expect("write legacy_del");
    fs::write(base_repo.join("typed_del.txt"), b"typed gone\n").expect("write typed_del");
    fs::write(base_repo.join("empty_del.txt"), b"").expect("write empty_del");
    fs::write(base_repo.join("chmod_only.sh"), b"#!/bin/sh\necho ok\n").expect("write chmod");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("existing.txt", base_repo.join("old_link"))
            .expect("create old_link");
    }

    let git = |args: &[&str], stdin: Option<&str>| {
        let mut cmd = Command::new("git");
        cmd.current_dir(&base_repo)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = cmd.spawn().expect("spawn git");
        if let Some(input) = stdin {
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(input.as_bytes())
                .expect("write patch");
        }
        child.wait_with_output().expect("wait git")
    };
    let init = git(&["init", "-q"], None);
    assert!(
        init.status.success(),
        "git init failed: {}",
        String::from_utf8_lossy(&init.stderr)
    );

    let r1 = f.record(
        "thread-1",
        "legacy",
        None,
        ChangeSourceKind::MchangesApply,
        None,
        vec![
            f.file("legacy_new.txt", None, Some(b"hello legacy\n")),
            f.file("empty_new.txt", None, Some(b"")),
            f.file("no_nl.txt", None, Some(b"no trailing newline")),
            f.file(
                "existing.txt",
                Some(b"alpha\nbeta\n"),
                Some(b"alpha\nbeta-1\n"),
            ),
            f.file("legacy_del.txt", Some(b"legacy gone\n"), None),
            f.file("empty_del.txt", Some(b""), None),
        ],
    );

    let blob = |bytes: &[u8], kind| f.store.stage_blob(bytes, kind).unwrap();
    let entry = |path: &str, before: FileState, after: FileState| FileEvidence {
        ui_spec: None,
        rel_path: path.into(),
        abs_path: f.ws.join(path),
        kind: FileChangeKind::from_endpoints(&before, &after),
        moved_from: None,
        before,
        after,
        scope: ChangeScope::Workspace,
        coverage: CoverageStatus::Complete,
    };
    let mut typed_changes = vec![
        entry(
            "nested/typed_new.txt",
            FileState::Missing,
            blob(b"nested\n", EntryKind::Regular { mode: 0o644 }),
        ),
        entry(
            "bin/run.sh",
            FileState::Missing,
            blob(b"#!/bin/sh\nexit 0\n", EntryKind::Regular { mode: 0o755 }),
        ),
        entry(
            "git_new.txt",
            FileState::Missing,
            blob(
                b"from git shell\n",
                EntryKind::GitRegular { executable: false },
            ),
        ),
        entry(
            "typed_del.txt",
            blob(b"typed gone\n", EntryKind::Regular { mode: 0o644 }),
            FileState::Missing,
        ),
        entry(
            "chmod_only.sh",
            blob(
                b"#!/bin/sh\necho ok\n",
                EntryKind::GitRegular { executable: false },
            ),
            blob(
                b"#!/bin/sh\necho ok\n",
                EntryKind::GitRegular { executable: true },
            ),
        ),
    ];
    #[cfg(unix)]
    {
        typed_changes.push(entry(
            "new_link",
            FileState::Missing,
            blob(b"existing.txt", EntryKind::Symlink),
        ));
        typed_changes.push(entry(
            "old_link",
            blob(b"existing.txt", EntryKind::Symlink),
            FileState::Missing,
        ));
    }

    let r2 = f
        .store
        .record_evidence(
            ChangeMetadata {
                thread_id: "thread-1".into(),
                session_id: "sess-1".into(),
                turn_id: "turn-2".into(),
                call_id: "typed".into(),
                author: None,
                source_kind: ChangeSourceKind::AgentFs,
                workspace_root: f.ws.clone(),
                created_at: 1_700_000_001,
                exit_code: Some(0),
                summary: None,
            },
            typed_changes,
            None,
            None,
        )
        .expect("record typed");

    let r3 = f.record(
        "thread-1",
        "compose-edit",
        None,
        ChangeSourceKind::MchangesApply,
        None,
        vec![f.file(
            "existing.txt",
            Some(b"alpha\nbeta-1\n"),
            Some(b"alpha\nbeta-final\n"),
        )],
    );

    let spec = format!("{}..{}", r1.id, r3.id);
    let exported = f.run(&[&spec]);
    assert_eq!(exported.exit_code, 0, "stderr: {}", exported.stderr);
    assert!(exported.stderr.is_empty(), "stderr: {}", exported.stderr);
    let _ = r2;

    let check = git(&["apply", "--check"], Some(&exported.stdout));
    assert!(
        check.status.success(),
        "git apply --check failed:\nstderr: {}\npatch:\n{}",
        String::from_utf8_lossy(&check.stderr),
        exported.stdout
    );
    assert!(
        check.stderr.is_empty(),
        "unexpected git apply --check stderr: {}",
        String::from_utf8_lossy(&check.stderr)
    );

    let apply = git(&["apply"], Some(&exported.stdout));
    assert!(
        apply.status.success(),
        "git apply failed:\nstderr: {}\npatch:\n{}",
        String::from_utf8_lossy(&apply.stderr),
        exported.stdout
    );

    assert_eq!(
        fs::read_to_string(base_repo.join("legacy_new.txt")).expect("legacy_new"),
        "hello legacy\n"
    );
    assert_eq!(
        fs::read_to_string(base_repo.join("empty_new.txt")).expect("empty_new"),
        ""
    );
    assert_eq!(
        fs::read_to_string(base_repo.join("no_nl.txt")).expect("no_nl"),
        "no trailing newline"
    );
    assert_eq!(
        fs::read_to_string(base_repo.join("existing.txt")).expect("existing"),
        "alpha\nbeta-final\n"
    );
    assert_eq!(
        fs::read_to_string(base_repo.join("nested/typed_new.txt")).expect("typed_new"),
        "nested\n"
    );
    assert_eq!(
        fs::read_to_string(base_repo.join("bin/run.sh")).expect("bin/run.sh"),
        "#!/bin/sh\nexit 0\n"
    );
    assert_eq!(
        fs::read_to_string(base_repo.join("git_new.txt")).expect("git_new"),
        "from git shell\n"
    );
    assert!(!base_repo.join("legacy_del.txt").exists());
    assert!(!base_repo.join("typed_del.txt").exists());
    assert!(!base_repo.join("empty_del.txt").exists());
    assert!(!base_repo.join("dev").exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let run_mode = fs::metadata(base_repo.join("bin/run.sh"))
            .expect("stat bin/run.sh")
            .permissions()
            .mode();
        assert_ne!(run_mode & 0o111, 0, "bin/run.sh should be executable");

        let chmod_mode = fs::metadata(base_repo.join("chmod_only.sh"))
            .expect("stat chmod_only.sh")
            .permissions()
            .mode();
        assert_ne!(chmod_mode & 0o111, 0, "chmod_only.sh should be executable");

        assert_eq!(
            fs::read_link(base_repo.join("new_link")).expect("read new_link"),
            PathBuf::from("existing.txt")
        );
        assert!(fs::symlink_metadata(base_repo.join("old_link")).is_err());
    }
}

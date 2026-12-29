use std::io::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use codex_change_history::{
    ChangeHistoryStore, ChangeMetadata, ChangeScope, ChangeSourceKind, CoverageStatus, EntryKind,
    FileChangeKind, FileEvidence, FileState,
};
use codex_code_mode::{
    CellId, CodeModeOutputTruncation, FunctionCallOutputContentItem as CodeModeContentItem,
    RuntimeResponse,
};
use codex_models_manager::model_info::model_info_from_slug;
use codex_protocol::models::{
    FunctionCallOutputBody, FunctionCallOutputContentItem, ResponseInputItem,
};
use pretty_assertions::assert_eq;

use super::*;
use crate::tools::code_mode::handle_runtime_response;
use crate::tools::context::{ToolOutput, ToolPayload};

struct Harness {
    dir: tempfile::TempDir,
    store: ChangeHistoryStore,
    receipts: CellFsReceipts,
    seq: usize,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = ChangeHistoryStore::open(dir.path()).expect("open store");
        Self {
            dir,
            store,
            receipts: CellFsReceipts::default(),
            seq: 0,
        }
    }

    fn blob(&self, entry: EntryKind, bytes: &[u8]) -> FileState {
        let mut w = self.store.blob_writer(entry).expect("blob writer");
        w.write_all(bytes).expect("write blob");
        w.finish().expect("finish blob")
    }

    fn ev(path: &str, before: FileState, after: FileState) -> FileEvidence {
        FileEvidence {
            kind: FileChangeKind::from_endpoints(&before, &after),
            rel_path: path.into(),
            abs_path: PathBuf::from("/workspace").join(path),
            moved_from: None,
            before,
            after,
            coverage: CoverageStatus::Complete,
            scope: ChangeScope::Workspace,
        }
    }

    fn record(&mut self, is_rename: bool, files: Vec<FileEvidence>) -> String {
        self.seq += 1;
        let rec = self
            .store
            .record_evidence(
                ChangeMetadata {
                    thread_id: "t".into(),
                    session_id: "s".into(),
                    turn_id: "u".into(),
                    call_id: format!("c{}", self.seq),
                    author: None,
                    source_kind: ChangeSourceKind::AgentFs,
                    workspace_root: PathBuf::from("/workspace"),
                    created_at: 1,
                    exit_code: None,
                    summary: None,
                },
                files,
                Some(1000),
                None,
            )
            .expect("record evidence");
        self.receipts.record_record(is_rename, &rec);
        rec.id.to_string()
    }

    fn edit(&mut self, path: &str, before: FileState, after: FileState) -> String {
        self.record(false, vec![Self::ev(path, before, after)])
    }
}

#[test]
fn text_diff_summary_counts_ranges_deletions_and_caps() {
    let mut lines: Vec<String> = (1..=450).map(|n| format!("line {n}\n")).collect();
    let before = lines.concat();
    lines[85] = "line 86 edited\n".into();
    lines[413] = "line 414 edited\n".into();
    assert_eq!(
        format_text_diff_summary(&before, &lines.concat()),
        "+2/-2 L86,L414"
    );
    assert_eq!(
        format_text_diff_summary("a\nb\nc\nd\n", "a\nX\nY\nZ\nd\n"),
        "+3/-2 L2-L4"
    );
    assert_eq!(
        format_text_diff_summary("a\nb\n", "a\nb\nc\nd\n"),
        "+2/-0 L3-L4"
    );
    assert_eq!(format_text_diff_summary("a\nb\nc\n", "b\nc\n"), "+0/-1 L1");
    assert_eq!(format_text_diff_summary("a\nb\nc\n", "a\nc\n"), "+0/-1 L2");
    assert_eq!(format_text_diff_summary("a\nb\nc\n", "a\nb\n"), "+0/-1 L2");
    assert_eq!(format_text_diff_summary("a\nb\n", ""), "+0/-2");

    let mut scattered: Vec<String> = (1..=40).map(|n| format!("line {n}\n")).collect();
    let base = scattered.concat();
    for i in [1, 5, 10, 15, 20, 25, 30] {
        scattered[i] = format!("changed {}\n", i + 1);
    }
    assert_eq!(
        format_text_diff_summary(&base, &scattered.concat()),
        "+7/-7 L2,L6,L11,L16,L21,+2"
    );
}

#[test]
fn cell_receipts_compose_multi_file_tree_collapsing_and_net_zero() {
    let mut h = Harness::new();
    let reg = EntryKind::Regular { mode: 0o644 };
    let exe = EntryKind::Regular { mode: 0o755 };
    let dir = EntryKind::Directory { mode: 0o755 };

    let (v0, v1, v2) = (
        h.blob(reg, b"a\nb\nc\nd\n"),
        h.blob(reg, b"a\nB\nc\nd\n"),
        h.blob(reg, b"a\nB\nc\nD\n"),
    );
    let first_id = h.edit("remote_selection.go", v0, v1.clone());
    h.edit("remote_selection.go", v1, v2);

    let (n1, n2, mid) = (
        h.blob(reg, b"one\n"),
        h.blob(reg, b"one\ntwo\n"),
        h.blob(reg, b"temp\n"),
    );
    h.edit("added.txt", FileState::Missing, n1.clone());
    h.edit("added.txt", n1.clone(), n2);
    h.edit("ephemeral.txt", FileState::Missing, n1.clone());
    h.edit("ephemeral.txt", n1.clone(), FileState::Missing);
    h.edit("reverted.txt", n1.clone(), mid.clone());
    h.edit("reverted.txt", mid, n1.clone());
    h.edit("deleted.txt", n1.clone(), FileState::Missing);
    h.record(
        true,
        vec![
            Harness::ev("old.txt", n1.clone(), FileState::Missing),
            Harness::ev("new.txt", FileState::Missing, n1.clone()),
        ],
    );
    let m1 = h.blob(exe, b"one\n");
    h.edit("run.sh", n1, m1);
    let (b0, b1) = (h.blob(reg, b"\x00\x01a"), h.blob(reg, b"\x00\x02b"));
    h.edit("blob.bin", b0, b1);
    h.receipts
        .record_unchanged(&["noop.txt".into(), "remote_selection.go".into()], None);

    let (d, f) = (h.blob(dir, b""), h.blob(reg, b"leaf\n"));
    h.record(
        false,
        vec![
            Harness::ev("dist", d.clone(), FileState::Missing),
            Harness::ev("dist/sub", d.clone(), FileState::Missing),
            Harness::ev("dist/sub/file.js", f, FileState::Missing),
        ],
    );
    h.record(
        false,
        vec![
            Harness::ev("a", FileState::Missing, d.clone()),
            Harness::ev("a/b", FileState::Missing, d.clone()),
            Harness::ev("a/b/c", FileState::Missing, d),
        ],
    );

    let rendered = h.receipts.render(Some(h.dir.path())).expect("receipt");
    assert_eq!(
        rendered,
        [
            "A a/b/c",
            "A added.txt",
            "M blob.bin (binary)",
            "D deleted.txt",
            "D dist",
            "R old.txt -> new.txt",
            "unchanged noop.txt",
            "M remote_selection.go (+2/-2 L2,L4)",
            "unchanged reverted.txt",
            "M run.sh (mode 0755)",
        ]
        .join("\n")
    );
    assert!(!rendered.contains("@@") && !rendered.contains(first_id.as_str()));
}

#[test]
fn handle_runtime_response_orders_fs_receipt_before_script_error() {
    let model_info = model_info_from_slug("gpt-5.2-codex");
    for mode in [
        CodeModeOutputTruncation::Client,
        CodeModeOutputTruncation::Server,
    ] {
        let mut items = vec![CodeModeContentItem::InputText { text: "ok".into() }];
        if mode == CodeModeOutputTruncation::Server {
            items.push(CodeModeContentItem::InputText {
                text: "Script error:\nboom".into(),
            });
        }
        let output = handle_runtime_response(
            &model_info,
            RuntimeResponse::Result {
                cell_id: CellId::new("cell-1".into()),
                content_items: items,
                error_text: Some("boom".into()),
                requested_cwd: None,
                can_recover: false,
                result_buffered_for: Duration::ZERO,
                code_mode_host_duration: Some(Duration::from_millis(10)),
                figure_usage: Default::default(),
            },
            Some(4000),
            mode,
            Duration::from_millis(10),
            /*experimental_show_cell_overhead*/ false,
            None,
            Some("M remote_selection.go (+2/-2 L86,L414)".into()),
        );
        let ResponseInputItem::CustomToolCallOutput { output, .. } = output.to_response_item(
            "call-1",
            &ToolPayload::Custom {
                input: String::new(),
            },
        ) else {
            panic!("expected CustomToolCallOutput");
        };
        let FunctionCallOutputBody::ContentItems(content) = output.body else {
            panic!("expected content items");
        };
        let texts: Vec<&str> = content
            .iter()
            .filter_map(|i| match i {
                FunctionCallOutputContentItem::InputText { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            &texts[1..],
            &[
                "ok",
                "M remote_selection.go (+2/-2 L86,L414)",
                "Script error:\nboom"
            ],
        );
    }
}

#[test]
fn standalone_reads_dedupe_normalize_and_suppress_mutated_or_noop_writes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = dir.path().join("workspace");
    let sub = workspace.join("sub");
    std::fs::create_dir_all(&sub).expect("create sub");
    let a = workspace.join("a.txt");
    let b = sub.join("b.txt");
    let noop = workspace.join("noop.txt");
    let external = dir.path().join("external.txt");
    std::fs::write(&a, "a\n").expect("write a");
    std::fs::write(&b, "b\n").expect("write b");
    std::fs::write(&noop, "same\n").expect("write noop");
    std::fs::write(&external, "ext\n").expect("write ext");

    let cwd_uri = codex_utils_path_uri::PathUri::from_abs_path(
        &codex_utils_absolute_path::AbsolutePathBuf::from_absolute_path(&workspace)
            .expect("abs workspace"),
    );
    let mut receipts = CellFsReceipts::default();

    // Duplicate reads of a.txt (relative, ./, and absolute) collapse to one entry.
    receipts.record_read(prepare_fs_read(
        "a.txt",
        &cwd_uri,
        Some(&workspace),
        Some(100),
    ));
    receipts.record_read(prepare_fs_read(
        "./sub/../a.txt",
        &cwd_uri,
        Some(&workspace),
        Some(110),
    ));
    receipts.record_read(prepare_fs_read(
        &a.to_string_lossy(),
        &cwd_uri,
        Some(&workspace),
        Some(120),
    ));
    // Read sub/b.txt via absolute path, noop.txt via relative path, and external file.
    receipts.record_read(prepare_fs_read(
        &b.to_string_lossy(),
        &cwd_uri,
        Some(&workspace),
        Some(90),
    ));
    receipts.record_read(prepare_fs_read(
        "noop.txt",
        &cwd_uri,
        Some(&workspace),
        Some(130),
    ));
    receipts.record_read(prepare_fs_read(
        &external.to_string_lossy(),
        &cwd_uri,
        Some(&workspace),
        Some(140),
    ));

    // Mutate sub/b.txt via a ChangeRecord and mark noop.txt unchanged.
    let store = ChangeHistoryStore::open(dir.path().join("store")).expect("open store");
    let before = {
        let mut w = store
            .blob_writer(EntryKind::Regular { mode: 0o644 })
            .expect("blob writer");
        w.write_all(b"b\n").expect("write before");
        w.finish().expect("finish before")
    };
    let after = {
        let mut w = store
            .blob_writer(EntryKind::Regular { mode: 0o644 })
            .expect("blob writer");
        w.write_all(b"B\n").expect("write after");
        w.finish().expect("finish after")
    };
    let record = store
        .record_evidence(
            ChangeMetadata {
                thread_id: "thr".into(),
                session_id: "sess".into(),
                turn_id: "turn".into(),
                call_id: "call".into(),
                author: None,
                source_kind: ChangeSourceKind::AgentFs,
                workspace_root: workspace.clone(),
                created_at: 1,
                exit_code: None,
                summary: None,
            },
            vec![FileEvidence {
                abs_path: b,
                rel_path: "sub/b.txt".into(),
                moved_from: None,
                scope: ChangeScope::Workspace,
                kind: FileChangeKind::from_endpoints(&before, &after),
                before,
                after,
                coverage: CoverageStatus::Complete,
            }],
            Some(145),
            None,
        )
        .expect("record evidence");
    receipts.record_mutated_keys(collect_record_mutated_keys(&record));
    receipts.record_record(/*is_rename*/ false, &record);
    let unchanged = vec!["noop.txt".to_owned()];
    receipts.record_mutated_keys(collect_unchanged_mutated_keys(&unchanged, Some(&workspace)));
    receipts.record_unchanged(&unchanged, Some(&workspace));

    let cell_id = CellId::new("cell-42".into());
    let (item, started_at_ms) = receipts
        .take_standalone_read_item(&cell_id)
        .expect("expected standalone read item");
    assert_eq!(started_at_ms, Some(90));
    assert_eq!(item.id, "code-mode-read:cell-42");
    assert_eq!(
        item.command,
        vec![
            "fs.readFile".to_owned(),
            "a.txt".to_owned(),
            external.to_string_lossy().into_owned(),
        ]
    );
    assert_eq!(item.aggregated_output, None);
    assert_eq!(item.exit_code, Some(0));
    assert_eq!(
        item.parsed_cmd,
        vec![
            codex_protocol::parse_command::ParsedCommand::Read {
                cmd: "fs.readFile a.txt".into(),
                name: "a.txt".into(),
                path: PathBuf::from("a.txt"),
            },
            codex_protocol::parse_command::ParsedCommand::Read {
                cmd: format!("fs.readFile {}", external.display()),
                name: "external.txt".into(),
                path: external,
            },
        ]
    );
    assert!(receipts.take_standalone_read_item(&cell_id).is_none());
}

impl Harness {
    fn shell_record(&mut self, files: Vec<FileEvidence>) -> codex_change_history::ChangeRecord {
        self.seq += 1;
        self.store
            .record_evidence(
                ChangeMetadata {
                    thread_id: "t".into(),
                    session_id: "s".into(),
                    turn_id: "u".into(),
                    call_id: format!("sh{}", self.seq),
                    author: None,
                    source_kind: ChangeSourceKind::GitShell,
                    workspace_root: PathBuf::from("/workspace"),
                    created_at: 1,
                    exit_code: Some(0),
                    summary: Some("just fmt".into()),
                },
                files,
                Some(1000),
                None,
            )
            .expect("record shell evidence")
    }
}

#[test]
fn shell_change_tracker_filters_unobserved_composes_and_renders_with_change_ids() {
    let mut h = Harness::new();
    let reg = EntryKind::Regular { mode: 0o644 };
    let v0 = h.blob(reg, b"a\nb\nc\nd\n");
    let v1 = h.blob(reg, b"a\nB\nc\nd\n");
    let v2 = h.blob(reg, b"a\nB\nc\nD\n");
    let noise0 = h.blob(reg, b"x\n");
    let noise1 = h.blob(reg, b"y\n");

    let mut tracker = ShellChangeTracker::default();
    let a_key = PathBuf::from("/workspace/src/a.rs");
    tracker.record_observed_keys(std::slice::from_ref(&a_key));

    let rec1 = h.shell_record(vec![
        Harness::ev("src/a.rs", v0, v1.clone()),
        Harness::ev("benchmarks/noise.py", noise0, noise1),
    ]);
    let rec2 = h.shell_record(vec![Harness::ev("src/a.rs", v1, v2)]);

    tracker.record_shell_record(&rec1);
    tracker.record_shell_record(&rec2);

    let pending = tracker.take_pending();
    assert_eq!(pending.len(), 1);
    let rendered = render_shell_changes(&pending, Some(&h.store)).expect("shell receipt");
    assert_eq!(
        rendered,
        format!(
            "Shell changed (mchanges:{},{}): M src/a.rs (+2/-2 L2,L4)",
            rec1.id, rec2.id
        )
    );
    assert!(tracker.take_pending().is_empty());

    // Recent staleness remains available for replaceText miss hints until marked fresh.
    let hints = tracker.stale_hints_for_keys(std::slice::from_ref(&a_key));
    assert_eq!(hints.len(), 1);
    tracker.mark_fresh(std::slice::from_ref(&a_key));
    assert!(tracker.stale_hints_for_keys(&[a_key]).is_empty());
}

#[test]
fn shell_change_tracker_drops_net_zero_and_clears_pending_on_fresh_read() {
    let mut h = Harness::new();
    let reg = EntryKind::Regular { mode: 0o644 };
    let v0 = h.blob(reg, b"line1\nline2\n");
    let v1 = h.blob(reg, b"line1\nLINE2\n");

    let mut tracker = ShellChangeTracker::default();
    let a_key = PathBuf::from("/workspace/a.rs");
    tracker.record_observed_keys(std::slice::from_ref(&a_key));

    let rec1 = h.shell_record(vec![Harness::ev("a.rs", v0.clone(), v1.clone())]);
    let rec2 = h.shell_record(vec![Harness::ev("a.rs", v1.clone(), v0.clone())]);
    tracker.record_shell_record(&rec1);
    tracker.record_shell_record(&rec2);
    assert!(tracker.take_pending().is_empty());
    assert!(
        tracker
            .stale_hints_for_keys(std::slice::from_ref(&a_key))
            .is_empty()
    );

    let rec3 = h.shell_record(vec![Harness::ev("a.rs", v0, v1)]);
    tracker.record_shell_record(&rec3);
    tracker.mark_fresh(std::slice::from_ref(&a_key));
    assert!(tracker.take_pending().is_empty());
    assert!(tracker.stale_hints_for_keys(&[a_key]).is_empty());
}

#[test]
fn stale_replace_hints_render_compact_unified_diff_and_clip_long_diffs() {
    let mut h = Harness::new();
    let reg = EntryKind::Regular { mode: 0o644 };
    let before_small = h.blob(
        reg,
        b"    let call = ev_custom_tool_call(\n        call_id,\n        \"exec\",\n        \"audio(await tools.recording({}));\",\n    );\n",
    );
    let after_small = h.blob(
        reg,
        b"    let call = ev_custom_tool_call(call_id, \"exec\", \"audio(await tools.recording({}));\");\n",
    );
    let mut tracker = ShellChangeTracker::default();
    let small_key = PathBuf::from("/workspace/scenarios_audio_file_tests.rs");
    tracker.record_observed_keys(std::slice::from_ref(&small_key));
    let rec_small = h.shell_record(vec![Harness::ev(
        "scenarios_audio_file_tests.rs",
        before_small,
        after_small,
    )]);
    tracker.record_shell_record(&rec_small);

    let hints = tracker.stale_hints_for_keys(&[small_key]);
    let rendered = render_stale_replace_hints(&hints, Some(&h.store)).expect("stale hint");
    assert!(rendered.starts_with(&format!(
        "Stale file (mchanges:{}): scenarios_audio_file_tests.rs changed by shell since last read\n@@",
        rec_small.id
    )));
    assert!(rendered.contains("+\u{20}\u{20}\u{20}\u{20}let call = ev_custom_tool_call(call_id, \"exec\", \"audio(await tools.recording({}));\");"));

    let before_long: String = (1..=35).map(|n| format!("old {n}\n")).collect();
    let after_long: String = (1..=35).map(|n| format!("new {n}\n")).collect();
    let long_key = PathBuf::from("/workspace/big.rs");
    tracker.record_observed_keys(std::slice::from_ref(&long_key));
    let rec_long = h.shell_record(vec![Harness::ev(
        "big.rs",
        h.blob(reg, before_long.as_bytes()),
        h.blob(reg, after_long.as_bytes()),
    )]);
    tracker.record_shell_record(&rec_long);

    let long_hints = tracker.stale_hints_for_keys(&[long_key]);
    let long_rendered =
        render_stale_replace_hints(&long_hints, Some(&h.store)).expect("clipped stale hint");
    assert!(long_rendered.contains(&format!("... (run mchanges {} for full diff)", rec_long.id)));
}

#[test]
fn stale_replace_hints_bound_long_lines_and_use_valid_mchanges_cli_args() {
    let mut h = Harness::new();
    let reg = EntryKind::Regular { mode: 0o644 };
    let min_key = PathBuf::from("/workspace/bundle.min.js");
    let mut tracker = ShellChangeTracker::default();
    tracker.record_observed_keys(std::slice::from_ref(&min_key));

    let v0 = h.blob(reg, "a".repeat(600).as_bytes());
    let v1 = h.blob(reg, "b".repeat(600).as_bytes());
    let v2 = h.blob(reg, "c".repeat(600).as_bytes());
    let rec1 = h.shell_record(vec![Harness::ev("bundle.min.js", v0, v1.clone())]);
    let rec2 = h.shell_record(vec![Harness::ev("bundle.min.js", v1, v2.clone())]);
    tracker.record_shell_record(&rec1);
    tracker.record_shell_record(&rec2);

    let hints = tracker.stale_hints_for_keys(std::slice::from_ref(&min_key));
    let rendered = render_stale_replace_hints(&hints, Some(&h.store)).expect("bounded stale hint");
    assert!(rendered.lines().all(|line| line.chars().count() <= 260));
    assert!(rendered.contains(&format!(
        "... (run mchanges {} {} for full diff)",
        rec1.id, rec2.id
    )));

    // Exceeding MAX_DISPLAY_CHANGE_IDS falls back to a valid mchanges --list range command.
    let mut prev = v2;
    let mut last_id = rec2.id.clone();
    for ch in ['d', 'e', 'f', 'g'] {
        let next = h.blob(reg, ch.to_string().repeat(600).as_bytes());
        let rec = h.shell_record(vec![Harness::ev("bundle.min.js", prev, next.clone())]);
        last_id = rec.id.clone();
        tracker.record_shell_record(&rec);
        prev = next;
    }
    let many_hints = tracker.stale_hints_for_keys(&[min_key]);
    let many_rendered =
        render_stale_replace_hints(&many_hints, Some(&h.store)).expect("many stale hint");
    assert!(many_rendered.contains(&format!(
        "... (run mchanges --list {}..{} for all 6 shell edits)",
        rec1.id, last_id
    )));
}

#[test]
fn stale_hints_prioritize_unchanged_targets_over_earlier_context_reads() {
    let mut h = Harness::new();
    let reg = EntryKind::Regular { mode: 0o644 };
    let mut tracker = ShellChangeTracker::default();
    let keys: Vec<PathBuf> = ["a.rs", "b.rs", "c.rs", "z.rs"]
        .iter()
        .map(|name| PathBuf::from(format!("/workspace/{name}")))
        .collect();
    tracker.record_observed_keys(&keys);

    let v0 = h.blob(
        reg, b"old
",
    );
    let v1 = h.blob(
        reg, b"new
",
    );
    let rec = h.shell_record(vec![
        Harness::ev("a.rs", v0.clone(), v1.clone()),
        Harness::ev("b.rs", v0.clone(), v1.clone()),
        Harness::ev("c.rs", v0.clone(), v1.clone()),
        Harness::ev("z.rs", v0, v1),
    ]);
    tracker.record_shell_record(&rec);

    let unchanged_hints = tracker.stale_hints_for_keys(&[keys[3].clone()]);
    let read_hints = tracker.stale_hints_for_keys(&keys[0..3]);
    let merged = merge_stale_hints(unchanged_hints, Vec::new(), Vec::new(), read_hints);
    let rendered = render_stale_replace_hints(&merged, Some(&h.store)).expect("prioritized hints");
    assert!(rendered.contains("z.rs changed by shell since last read"));
    assert!(!rendered.contains("c.rs changed by shell since last read"));
}

#[test]
fn fs_write_ends_shell_interval_so_reversing_shell_edit_is_not_dropped() {
    let mut h = Harness::new();
    let reg = EntryKind::Regular { mode: 0o644 };
    let key = PathBuf::from("/workspace/color.rs");
    let mut tracker = ShellChangeTracker::default();
    tracker.record_observed_keys(std::slice::from_ref(&key));

    let red = h.blob(
        reg, b"red
",
    );
    let green = h.blob(
        reg, b"green
",
    );
    let blue = h.blob(
        reg, b"blue
",
    );

    let rec1 = h.shell_record(vec![Harness::ev("color.rs", red.clone(), green)]);
    tracker.record_shell_record(&rec1);

    // A filesystem write snapshots stale hints for same-cell errors and closes the interval.
    let pre_write = tracker.stale_hints_for_keys(std::slice::from_ref(&key));
    assert_eq!(pre_write.len(), 1);
    tracker.mark_fresh(std::slice::from_ref(&key));

    // A later shell edit restoring the original bytes must NOT collapse to net-zero.
    let rec2 = h.shell_record(vec![Harness::ev("color.rs", blue, red)]);
    tracker.record_shell_record(&rec2);
    assert_eq!(tracker.take_pending().len(), 1);
    assert_eq!(tracker.stale_hints_for_keys(&[key]).len(), 1);
}

#[test]
fn pre_write_pending_and_latest_stale_hint_survive_same_cell_writes() {
    let mut h = Harness::new();
    let reg = EntryKind::Regular { mode: 0o644 };
    let key = PathBuf::from("/workspace/app.rs");
    let mut tracker = ShellChangeTracker::default();
    tracker.record_observed_keys(std::slice::from_ref(&key));

    let v0 = h.blob(
        reg, b"alpha
",
    );
    let v1 = h.blob(
        reg, b"beta
",
    );
    let v2 = h.blob(
        reg, b"gamma
",
    );

    let rec1 = h.shell_record(vec![Harness::ev("app.rs", v0, v1.clone())]);
    tracker.record_shell_record(&rec1);

    let mut cell = CellFsReceipts::default();
    cell.record_pre_write_pending(tracker.take_pending_for_keys(std::slice::from_ref(&key)));
    cell.record_pre_write_stale(tracker.stale_hints_for_keys(std::slice::from_ref(&key)));
    tracker.mark_fresh(std::slice::from_ref(&key));

    // Pending receipt was preserved before mark_fresh cleared tracker state.
    let mut preserved = cell.take_pre_write_pending();
    preserved.extend(tracker.take_pending());
    assert_eq!(preserved.len(), 1);
    assert_eq!(preserved[0].change_ids, vec![rec1.id]);

    // A second shell edit followed by another pre-write snapshot replaces the outdated hint.
    let rec2 = h.shell_record(vec![Harness::ev("app.rs", v1, v2)]);
    tracker.record_shell_record(&rec2);
    cell.record_pre_write_stale(tracker.stale_hints_for_keys(std::slice::from_ref(&key)));
    let stale = cell.take_pre_write_stale();
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0].change_ids, vec![rec2.id.clone()]);

    // Live mutated-key hints take precedence over earlier pre-write hints.
    let live_hints = tracker.stale_hints_for_keys(std::slice::from_ref(&key));
    let merged = merge_stale_hints(Vec::new(), live_hints, stale, Vec::new());
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].change_ids, vec![rec2.id]);
}

#[test]
fn stale_hints_prioritize_read_targets_over_unrelated_live_writes_while_keeping_latest_snapshot() {
    let mut h = Harness::new();
    let reg = EntryKind::Regular { mode: 0o644 };
    let mut tracker = ShellChangeTracker::default();
    let keys: Vec<PathBuf> = ["a.rs", "b.rs", "c.rs", "target.rs"]
        .iter()
        .map(|name| PathBuf::from(format!("/workspace/{name}")))
        .collect();
    tracker.record_observed_keys(&keys);

    let v0 = h.blob(
        reg, b"v0
",
    );
    let v1 = h.blob(
        reg, b"v1
",
    );
    let v2 = h.blob(
        reg, b"v2
",
    );

    let rec1 = h.shell_record(vec![Harness::ev("a.rs", v0.clone(), v1.clone())]);
    tracker.record_shell_record(&rec1);
    let pre_write = tracker.stale_hints_for_keys(&[keys[0].clone()]);
    tracker.mark_fresh(&[keys[0].clone()]);

    let rec2 = h.shell_record(vec![
        Harness::ev("a.rs", v1.clone(), v2),
        Harness::ev("b.rs", v0.clone(), v1.clone()),
        Harness::ev("c.rs", v0.clone(), v1.clone()),
        Harness::ev("target.rs", v0, v1),
    ]);
    tracker.record_shell_record(&rec2);

    let live_mutated = tracker.stale_hints_for_keys(&keys[0..3]);
    let read_hints = tracker.stale_hints_for_keys(&[keys[3].clone()]);
    let merged = merge_stale_hints(Vec::new(), live_mutated, pre_write, read_hints);
    assert_eq!(merged[0].display_path, "target.rs");
    let a_hint = merged
        .iter()
        .find(|hint| hint.display_path == "a.rs")
        .expect("a.rs hint");
    assert_eq!(a_hint.change_ids, vec![rec2.id]);
    let rendered = render_stale_replace_hints(&merged, Some(&h.store)).expect("rendered hints");
    assert!(rendered.contains("target.rs changed by shell since last read"));
}

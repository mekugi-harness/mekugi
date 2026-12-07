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
                result_buffered_for: Duration::ZERO,
                code_mode_host_duration: Some(Duration::from_millis(10)),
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

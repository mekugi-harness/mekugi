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

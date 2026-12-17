use std::path::Path;

use codex_change_history::ChangeMetadata;
use codex_change_history::ChangeScope;
use codex_change_history::ChangeSourceKind;
use codex_change_history::CoverageStatus;
use codex_change_history::EntryKind;
use codex_change_history::FileChangeKind;
use codex_change_history::FileEvidence;
use codex_change_history::FileSnapshot;
use codex_change_history::FileState;

use codex_change_history::PendingFileChange;
use pretty_assertions::assert_eq;

use super::CAPTURE_PAGE_BYTES;
use super::CAPTURE_PATCH_BYTES;
use super::ChangeHistoryStore;
use super::MAX_RESPONSE_BYTES;
use super::ThreadChangesReadParams;
use super::parse_cursor;
// Each standalone request starts with a cold processor cache.
fn read_changes(
    dir: std::path::PathBuf,
    workspace: Option<String>,
    member_scope: Option<String>,
    params: ThreadChangesReadParams,
    cursor: Option<(u64, usize, usize)>,
) -> Result<super::ThreadChangesReadResponse, super::JSONRPCErrorError> {
    super::read_changes(
        &Default::default(),
        dir,
        workspace,
        member_scope,
        params,
        cursor,
    )
}

fn record(store: &ChangeHistoryStore, workspace: &Path, name: &str, files: Vec<(&str, String)>) {
    store
        .record_change(
            ChangeMetadata {
                thread_id: "thread".into(),
                session_id: "session".into(),
                turn_id: "turn".into(),
                call_id: name.into(),
                author: None,
                source_kind: ChangeSourceKind::MchangesApply,
                workspace_root: workspace.to_path_buf(),
                created_at: 0,
                exit_code: Some(0),
                summary: None,
            },
            files
                .into_iter()
                .map(|(path, text)| PendingFileChange {
                    rel_path: path.into(),
                    abs_path: workspace.join(path),
                    moved_from: None,
                    before: FileSnapshot::Missing,
                    after: FileSnapshot::Present(text.into_bytes()),
                    coverage: CoverageStatus::Complete,
                    scope: if Path::new(path).is_absolute() {
                        ChangeScope::External
                    } else {
                        ChangeScope::Workspace
                    },
                })
                .collect(),
        )
        .expect("record captured files");
}

#[test]
fn family_roster_counts_are_scoped_to_each_author_without_patches() {
    let workspace = tempfile::tempdir().expect("temp workspace");
    let dir = workspace.path().join("history");
    let store = ChangeHistoryStore::open(dir.clone()).expect("open history");
    for (thread_id, removed, added) in [("parser", 2, 7), ("tests", 5, 3)] {
        store
            .record_change(
                ChangeMetadata {
                    thread_id: thread_id.into(),
                    session_id: "root".into(),
                    turn_id: "turn".into(),
                    call_id: "edit".into(),
                    author: None,
                    source_kind: ChangeSourceKind::MchangesApply,
                    workspace_root: workspace.path().to_owned(),
                    created_at: 0,
                    exit_code: Some(0),
                    summary: None,
                },
                vec![PendingFileChange {
                    rel_path: thread_id.into(),
                    abs_path: workspace.path().join(thread_id),
                    moved_from: None,
                    before: FileSnapshot::Present("removed\n".repeat(removed).into_bytes()),
                    after: FileSnapshot::Present("added\n".repeat(added).into_bytes()),
                    coverage: CoverageStatus::Complete,
                    scope: ChangeScope::Workspace,
                }],
            )
            .expect("record author capture");
    }
    let params =
        serde_json::from_value(serde_json::json!({"threadId": "root", "callerCountsOnly": true}))
            .expect("family counter request");
    let counts = read_changes(dir, None, None, params, None).expect("read family counts");
    assert_eq!(
        (
            counts.file_count,
            counts.total_additions,
            counts.total_deletions
        ),
        (2, 10, 7)
    );
    assert!(counts.files.is_empty() && counts.changes.is_empty() && counts.file_paths.is_empty());
    assert_eq!(
        serde_json::to_value(counts.callers).expect("encode caller rows"),
        serde_json::json!([
            {"threadId": "parser", "fileCount": 1, "additions": 7, "deletions": 2},
            {"threadId": "tests", "fileCount": 1, "additions": 3, "deletions": 5},
        ])
    );
}

#[test]
fn command_receipts_page_only_requested_captures_without_patch_text() {
    let workspace = tempfile::tempdir().expect("temp workspace");
    let dir = workspace.path().join("history");
    let store = ChangeHistoryStore::open(dir.clone()).expect("open history");
    for (item, path) in [("first", "a"), ("omitted", "b"), ("last", "/external/c")] {
        record(
            &store,
            workspace.path(),
            item,
            vec![(path, "one\ntwo\n".into())],
        );
    }
    let params = ThreadChangesReadParams {
        thread_id: "thread".into(),
        include_external: Some(true),
        include_ephemeral: None,
        caller_thread_id: None,
        item_id: None,
        catalog_only: false,
        paths: None,
        receipt_item_ids: Some(vec!["first".into(), "last".into()]),
        caller_counts_only: false,
        per_capture: false,
        limit: Some(1),
        cursor: None,
    };
    let mut cursor = None;
    for (item, path) in [("last", "/external/c"), ("first", "a")] {
        let page = read_changes(
            dir.clone(),
            None,
            Some("thread".into()),
            params.clone(),
            cursor,
        )
        .expect("read receipts");
        assert_eq!(page.file_count, 2);
        assert_eq!(page.changes.len(), 1);
        assert_eq!(page.files.len(), 1);
        assert_eq!(
            page.files[0].change_ids,
            vec![page.changes[0].change_id.clone()]
        );
        assert!(page.files[0].unified_diff.is_empty());
        assert_eq!(
            (
                page.changes[0].item_id.as_str(),
                page.files[0].path.as_str(),
                page.files[0].additions
            ),
            (item, path, 2),
        );
        cursor = page
            .next_cursor
            .as_deref()
            .map(parse_cursor)
            .transpose()
            .expect("parse cursor");
    }
    assert!(cursor.is_none());
}

#[test]
fn catalog_and_selected_patch_do_not_open_unrelated_blobs() {
    let workspace = tempfile::tempdir().expect("temp workspace");
    let dir = workspace.path().join("history");
    let store = ChangeHistoryStore::open(dir.clone()).expect("open history");
    record(
        &store,
        workspace.path(),
        "update",
        vec![
            ("a.txt", "selected\n".into()),
            ("b.txt", "unrelated\n".into()),
        ],
    );
    let request: ThreadChangesReadParams = serde_json::from_value(serde_json::json!({
        "threadId": "thread", "perCapture": true, "catalogOnly": true, "limit": 1
    }))
    .expect("catalog request");
    let first =
        read_changes(dir.clone(), None, None, request.clone(), None).expect("catalog starts");
    assert_eq!(first.changes[0].paths, ["a.txt"]);
    assert_eq!((first.total_additions, first.total_deletions), (-1, -1));
    let cursor = first
        .next_cursor
        .as_deref()
        .map(parse_cursor)
        .transpose()
        .expect("parse catalog cursor");
    let next =
        read_changes(dir.clone(), None, None, request.clone(), cursor).expect("catalog continues");
    let other = &next.files[0];
    assert_eq!(next.changes[0].paths, ["b.txt"]);
    assert_eq!((other.additions, other.deletions), (-1, -1));
    assert!(other.unified_diff.is_empty());
    let state = other
        .catalog_state
        .as_ref()
        .expect("catalog endpoint identities");
    assert!(state.before.is_none());
    std::fs::remove_file(
        dir.join("blobs")
            .join(state.after.as_ref().expect("added content")),
    )
    .expect("remove unrelated blob");
    assert_eq!(
        read_changes(dir.clone(), None, None, request.clone(), cursor)
            .expect("metadata needs no blobs"),
        next
    );
    let patch = read_changes(
        dir,
        None,
        None,
        ThreadChangesReadParams {
            paths: Some(vec![workspace.path().join("a.txt").display().to_string()]),
            catalog_only: false,
            ..request
        },
        None,
    )
    .expect("selected patch needs no unrelated blobs");
    assert_eq!(patch.file_count, 1);
    assert_eq!(patch.changes[0].paths, ["a.txt"]);
    assert!(patch.files[0].catalog_state.is_none());
    assert!(patch.files[0].unified_diff.contains("+selected"));
    assert_eq!((patch.total_additions, patch.total_deletions), (1, 0));
}

fn agent_fs_metadata(root: &Path, item: &str) -> ChangeMetadata {
    ChangeMetadata {
        thread_id: "thread".into(),
        session_id: "session".into(),
        turn_id: "turn".into(),
        call_id: item.into(),
        author: None,
        source_kind: ChangeSourceKind::AgentFs,
        workspace_root: root.to_owned(),
        created_at: 0,
        exit_code: None,
        summary: None,
    }
}

#[test]
fn task_ledger_is_inspectable_but_absent_from_mixed_workspace_reviews() {
    use serde_json::json;
    let workspace = tempfile::tempdir().unwrap();
    let dir = workspace.path().join("history");
    let store = ChangeHistoryStore::open(&dir).unwrap();
    let file = |path: &str, scope| PendingFileChange {
        rel_path: path.to_string(),
        abs_path: workspace.path().join(path),
        moved_from: None,
        before: FileSnapshot::Missing,
        after: FileSnapshot::Present(path.as_bytes().to_vec()),
        coverage: CoverageStatus::Complete,
        scope,
    };
    store
        .record_change(
            agent_fs_metadata(workspace.path(), "mixed"),
            vec![
                file("code", ChangeScope::Workspace),
                file("task.json", ChangeScope::TaskLedger),
            ],
        )
        .unwrap();
    let read = |params| {
        read_changes(
            dir.clone(),
            None,
            None,
            serde_json::from_value(params).unwrap(),
            None,
        )
        .unwrap()
    };
    for request in [
        json!({"threadId":"thread","includeExternal":true,"includeEphemeral":true}),
        json!({"threadId":"thread","perCapture":true,"catalogOnly":true}),
    ] {
        let response = read(request);
        assert_eq!(response.files.len(), 1);
        assert_eq!(response.files[0].path, "code");
        assert_eq!(response.changes[0].paths, vec!["code".to_string()]);
    }
    assert_eq!(
        read(json!({"threadId":"thread","callerCountsOnly":true})).file_count,
        1
    );
    let receipt = read(json!({"threadId":"thread","receiptItemIds":["mixed"]}));
    assert_eq!(receipt.files.len(), 2);
    let detail = read(
        json!({"threadId":"thread","itemId":"mixed","perCapture":true,"paths":[workspace.path().join("task.json")]}),
    );
    assert_eq!(detail.files.len(), 1);
    assert!(detail.files[0].unified_diff.contains("+task.json"));
}

#[test]
fn saved_entry_captures_keep_mode_binary_and_tree_identity() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let dir = root.join("history");
    let store = ChangeHistoryStore::open(&dir).unwrap();
    let file = |path: &str, before: FileState, after: FileState| FileEvidence {
        ui_spec: None,
        rel_path: path.into(),
        abs_path: root.join(path),
        moved_from: None,
        kind: FileChangeKind::from_endpoints(&before, &after),
        before,
        after,
        coverage: CoverageStatus::Complete,
        scope: ChangeScope::Workspace,
    };
    let bytes = |mode, data: &[u8]| store.stage_blob(data, EntryKind::Regular { mode }).unwrap();
    store
        .record_evidence(
            agent_fs_metadata(root, "chmod"),
            vec![file("tool", bytes(0o644, b"run"), bytes(0o755, b"run"))],
            None,
            None,
        )
        .unwrap();
    store
        .record_evidence(
            agent_fs_metadata(root, "copy"),
            vec![file(
                "archive",
                FileState::Missing,
                bytes(0o644, b"\0bytes"),
            )],
            None,
            None,
        )
        .unwrap();
    let tree = store
        .stage_blob(&b""[..], EntryKind::Directory { mode: 0o755 })
        .unwrap();
    store
        .record_evidence(
            agent_fs_metadata(root, "remove"),
            vec![
                file("build", tree, FileState::Missing),
                file("build/a", bytes(0o644, b"removed\n"), FileState::Missing),
            ],
            None,
            Some("excluded descendant".to_owned()),
        )
        .unwrap();
    let read = |fields: serde_json::Value| {
        let mut params =
            serde_json::json!({"threadId": "thread", "perCapture": true, "limit": 100});
        params
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        read_changes(
            dir.clone(),
            None,
            None,
            serde_json::from_value(params).unwrap(),
            None,
        )
        .unwrap()
    };
    let catalog = read(serde_json::json!({"catalogOnly": true}));
    assert_eq!(catalog.files.len(), 3);
    assert!(catalog.incomplete);
    let chmod = catalog
        .files
        .iter()
        .find(|file| file.path == "tool")
        .unwrap()
        .catalog_state
        .as_ref()
        .unwrap();
    assert_ne!(chmod.before, chmod.after);
    assert!(
        catalog
            .files
            .iter()
            .any(|file| file.path == "archive" && file.is_binary)
    );
    assert!(
        catalog
            .files
            .iter()
            .any(|file| file.path == "build" && !file.coverage_notes.is_empty())
    );
    let receipts = read(serde_json::json!({"receiptItemIds": ["remove"]}));
    assert_eq!(receipts.files.len(), 1);
    assert!(receipts.changes[0].incomplete);
    let detail = read(serde_json::json!({"itemId": "remove", "paths": [root.join("build/a")]}));
    assert_eq!(detail.files.len(), 1);
    assert!(detail.files[0].unified_diff.contains("-removed"));
    assert!(detail.incomplete);
}

#[test]
fn selected_net_review_pages_only_matching_files() {
    let workspace = tempfile::tempdir().expect("temp workspace");
    let dir = workspace.path().join("history");
    let store = ChangeHistoryStore::open(dir.clone()).expect("open history");
    record(
        &store,
        workspace.path(),
        "item",
        vec![
            ("a", "one\n".into()),
            ("b", "two\n".into()),
            ("c", "excluded\n".into()),
        ],
    );
    let params = serde_json::from_value::<ThreadChangesReadParams>(serde_json::json!({
        "threadId": "thread", "paths": [workspace.path().join("a"), workspace.path().join("b")], "limit": 1
    })).expect("scoped net request");
    let first = read_changes(dir.clone(), None, None, params.clone(), None).unwrap();
    assert_eq!(first.file_count, 2);
    assert_eq!(first.changes[0].paths, ["a", "b"]);
    assert_eq!(first.total_additions, 2);
    assert_eq!(first.files[0].path, "a");
    let cursor = parse_cursor(first.next_cursor.as_deref().expect("continuation")).unwrap();
    let last = read_changes(dir, None, None, params, Some(cursor)).unwrap();
    assert_eq!(last.files[0].path, "b");
    assert!(last.next_cursor.is_none());
}

#[test]
fn capture_pages_bound_encoded_payload_and_resume_inside_a_patch() {
    let workspace = tempfile::tempdir().expect("temp workspace");
    let dir = workspace.path().join("history");
    let store = ChangeHistoryStore::open(dir.clone()).expect("open history");
    // Escape-heavy text measures encoded bytes, not just unescaped patch size.
    let escaped = "\u{1}".repeat(380_000);
    let large = "界".repeat(CAPTURE_PATCH_BYTES / 2);
    record(
        &store,
        workspace.path(),
        "first",
        vec![
            ("a", escaped.clone()),
            ("b", escaped),
            ("c", large),
            ("d", "final\n".into()),
        ],
    );
    let mut params = ThreadChangesReadParams {
        thread_id: "thread".into(),
        include_external: None,
        include_ephemeral: None,
        caller_thread_id: None,
        item_id: None,
        catalog_only: false,
        paths: None,
        receipt_item_ids: None,
        caller_counts_only: false,
        per_capture: true,
        limit: None,
        cursor: None,
    };
    let expected =
        read_changes(dir.clone(), None, None, params.clone(), None).expect("unpaged read");
    params.limit = Some(100);
    let mut cursor = None;
    let mut actual: Vec<(String, String)> = Vec::new();
    for page_index in 0..8 {
        let page =
            read_changes(dir.clone(), None, None, params.clone(), cursor).expect("capture page");
        assert!(serde_json::to_vec(&page).expect("encode page").len() < CAPTURE_PAGE_BYTES);
        if page_index == 0 {
            assert_eq!(page.files.len(), 1, "encoded-byte budget ended first page");
            record(
                &store,
                workspace.path(),
                "later",
                vec![("e", "new capture\n".into())],
            );
        }
        for file in page.files {
            if let Some(last) = actual.last_mut().filter(|last| last.0 == file.path) {
                last.1.push_str(&file.unified_diff);
            } else {
                actual.push((file.path, file.unified_diff));
            }
        }
        let Some(next) = page.next_cursor else {
            assert_eq!(
                actual,
                expected
                    .files
                    .into_iter()
                    .map(|file| (file.path, file.unified_diff))
                    .collect::<Vec<_>>()
            );
            return;
        };
        cursor = Some(parse_cursor(&next).expect("valid continuation cursor"));
    }
    panic!("capture pagination never completed");
}

#[test]
fn capture_pages_preserve_origin_paths_and_fill_page_budget_across_chunks() {
    let workspace = tempfile::tempdir().expect("temp workspace");
    let dir = workspace.path().join("history");
    let store = ChangeHistoryStore::open(dir.clone()).expect("open history");
    // ~5 MiB ASCII file spans multiple 512 KiB slices and exceeds one 4 MiB page.
    let big_line = format!("{}\n", "x".repeat(127));
    let big = big_line.repeat(40_960);
    record(
        &store,
        workspace.path(),
        "multi-chunk",
        vec![
            ("a.txt", "before\n".into()),
            ("big.txt", big),
            ("z.txt", "after\n".into()),
        ],
    );
    let mut params = ThreadChangesReadParams {
        thread_id: "thread".into(),
        include_external: None,
        include_ephemeral: None,
        caller_thread_id: None,
        item_id: None,
        catalog_only: false,
        paths: None,
        receipt_item_ids: None,
        caller_counts_only: false,
        per_capture: true,
        limit: None,
        cursor: None,
    };
    let expected =
        read_changes(dir.clone(), None, None, params.clone(), None).expect("unpaged read");
    params.limit = Some(100);

    let mut cursor = None;
    let mut pages = 0usize;
    let mut total_additions = 0i64;
    let mut total_deletions = 0i64;
    let mut actual: Vec<(String, String)> = Vec::new();
    loop {
        let page =
            read_changes(dir.clone(), None, None, params.clone(), cursor).expect("capture page");
        assert!(serde_json::to_vec(&page).expect("encode page").len() < CAPTURE_PAGE_BYTES);
        assert_eq!(page.changes.len(), 1);
        assert_eq!(
            page.changes[0].paths,
            vec!["a.txt", "big.txt", "z.txt"],
            "page {pages} must preserve complete origin.paths"
        );
        if pages == 0 {
            assert_eq!(page.files.len(), 2);
            assert_eq!(page.files[0].path, "a.txt");
            assert_eq!(page.files[1].path, "big.txt");
            assert!(
                page.files[1].unified_diff.len() >= 3 * CAPTURE_PATCH_BYTES,
                "first page should pack multiple 512 KiB slices within the 4 MiB page budget"
            );
        }
        total_additions += page.total_additions;
        total_deletions += page.total_deletions;
        for file in page.files {
            if let Some(last) = actual.last_mut().filter(|last| last.0 == file.path) {
                last.1.push_str(&file.unified_diff);
            } else {
                actual.push((file.path, file.unified_diff));
            }
        }
        pages += 1;
        let Some(next) = page.next_cursor else {
            break;
        };
        cursor = Some(parse_cursor(&next).expect("valid continuation cursor"));
        assert!(pages < 4, "5 MiB capture should complete within 2 pages");
    }
    assert_eq!(pages, 2);
    assert_eq!(total_additions, expected.total_additions);
    assert_eq!(total_deletions, expected.total_deletions);
    assert_eq!(
        actual,
        expected
            .files
            .into_iter()
            .map(|file| (file.path, file.unified_diff))
            .collect::<Vec<_>>()
    );
}

#[test]
fn capture_pages_fallback_when_origin_paths_exceed_page_budget() {
    let workspace = tempfile::tempdir().expect("temp workspace");
    let dir = workspace.path().join("history");
    let store = ChangeHistoryStore::open(dir.clone()).expect("open history");
    // 20,000 files with ~220-byte paths -> >4.4 MiB JSON for origin.paths alone.
    let prefix = "nested/".repeat(28);
    let files: Vec<(String, String)> = (0..20_000)
        .map(|i| (format!("{prefix}file_{i:05}.txt"), "x\n".into()))
        .collect();
    record(
        &store,
        workspace.path(),
        "bulk-paths",
        files
            .iter()
            .map(|(path, body)| (path.as_str(), body.clone()))
            .collect(),
    );
    let params = ThreadChangesReadParams {
        thread_id: "thread".into(),
        include_external: None,
        include_ephemeral: None,
        caller_thread_id: None,
        item_id: None,
        catalog_only: false,
        paths: None,
        receipt_item_ids: None,
        caller_counts_only: false,
        per_capture: true,
        limit: Some(100),
        cursor: None,
    };
    let page = read_changes(dir.clone(), None, None, params.clone(), None)
        .expect("oversized origin.paths should fall back instead of failing");
    assert!(serde_json::to_vec(&page).expect("encode page").len() < CAPTURE_PAGE_BYTES);
    assert_eq!(page.files.len(), 100);
    assert_eq!(page.changes.len(), 1);
    assert_eq!(page.changes[0].paths.len(), 100);
    assert!(page.next_cursor.is_some());
    let next = parse_cursor(page.next_cursor.as_deref().expect("cursor")).expect("valid cursor");
    let page2 = read_changes(dir, None, None, params, Some(next)).expect("second page");
    assert!(serde_json::to_vec(&page2).expect("encode page 2").len() < CAPTURE_PAGE_BYTES);
    assert_eq!(page2.files.len(), 100);
    assert_eq!(page2.changes.len(), 1);
    assert_eq!(page2.changes[0].paths.len(), 100);
    assert_ne!(page.changes[0].paths, page2.changes[0].paths);
}

#[test]
fn capture_pages_paginate_large_rename_with_long_source_path() {
    let workspace = tempfile::tempdir().expect("temp workspace");
    let dir = workspace.path().join("history");
    let store = ChangeHistoryStore::open(dir.clone()).expect("open history");
    let long_source = format!("{}original.txt", "nested_directory_segment/".repeat(100));
    assert!(long_source.len() > 2000);
    let big_line = format!("{}\n", "y".repeat(127));
    let big = big_line.repeat(40_960);
    store
        .record_change(
            ChangeMetadata {
                thread_id: "thread".into(),
                session_id: "session".into(),
                turn_id: "turn".into(),
                call_id: "large-rename".into(),
                author: None,
                source_kind: ChangeSourceKind::MchangesApply,
                workspace_root: workspace.path().to_path_buf(),
                created_at: 0,
                exit_code: Some(0),
                summary: None,
            },
            vec![PendingFileChange {
                rel_path: "a.txt".into(),
                abs_path: workspace.path().join("a.txt"),
                moved_from: Some(long_source.clone()),
                before: FileSnapshot::Present(b"old\n".to_vec()),
                after: FileSnapshot::Present(big.into_bytes()),
                coverage: CoverageStatus::Complete,
                scope: ChangeScope::Workspace,
            }],
        )
        .expect("record large rename");
    let mut params = ThreadChangesReadParams {
        thread_id: "thread".into(),
        include_external: None,
        include_ephemeral: None,
        caller_thread_id: None,
        item_id: None,
        catalog_only: false,
        paths: None,
        receipt_item_ids: None,
        caller_counts_only: false,
        per_capture: true,
        limit: None,
        cursor: None,
    };
    let expected =
        read_changes(dir.clone(), None, None, params.clone(), None).expect("unpaged read");
    params.limit = Some(100);

    let mut cursor = None;
    let mut pages = 0usize;
    let mut combined_diff = String::new();
    loop {
        let page =
            read_changes(dir.clone(), None, None, params.clone(), cursor).expect("rename page");
        assert!(serde_json::to_vec(&page).expect("encode page").len() < CAPTURE_PAGE_BYTES);
        assert_eq!(page.files.len(), 1);
        assert_eq!(page.files[0].path, "a.txt");
        assert_eq!(
            page.files[0].moved_from.as_deref(),
            Some(long_source.as_str())
        );
        combined_diff.push_str(&page.files[0].unified_diff);
        pages += 1;
        let Some(next) = page.next_cursor else {
            break;
        };
        cursor = Some(parse_cursor(&next).expect("valid continuation cursor"));
        assert!(pages < 4);
    }
    assert_eq!(pages, 2);
    assert_eq!(combined_diff, expected.files[0].unified_diff);
}

#[test]
fn composed_review_pages_keep_totals_and_provenance_under_the_connector_limit() {
    let workspace = tempfile::tempdir().expect("temp workspace");
    let dir = workspace.path().join("history");
    let store = ChangeHistoryStore::open(dir.clone()).expect("open history");
    let escaped = "\u{1}".repeat(6 << 20);
    record(
        &store,
        workspace.path(),
        "last-page-command",
        vec![("z", "final\n".into())],
    );
    record(
        &store,
        workspace.path(),
        "first-page-command",
        vec![
            ("a", escaped.clone()),
            ("b", escaped),
            ("too-large", "\u{1}".repeat(11 << 20)),
        ],
    );
    for caller in [None, Some("thread".to_string())] {
        let params = ThreadChangesReadParams {
            thread_id: "thread".into(),
            include_external: None,
            include_ephemeral: None,
            caller_thread_id: caller,
            item_id: None,
            catalog_only: false,
            paths: None,
            receipt_item_ids: None,
            caller_counts_only: false,
            per_capture: false,
            limit: Some(20),
            cursor: None,
        };
        let mut cursor = None;
        for (index, expected_paths) in [vec!["a"], vec!["b"], vec!["too-large", "z"]]
            .into_iter()
            .enumerate()
        {
            let page =
                read_changes(dir.clone(), None, None, params.clone(), cursor).expect("review page");
            assert!(serde_json::to_vec(&page).expect("encode page").len() < MAX_RESPONSE_BYTES);
            assert_eq!(page.file_count, 4);
            assert_eq!((page.total_additions, page.total_deletions), (4, 0));
            assert_eq!(
                page.files
                    .iter()
                    .map(|file| file.path.as_str())
                    .collect::<Vec<_>>(),
                expected_paths
            );
            assert_eq!(
                page.changes
                    .iter()
                    .map(|change| change.item_id.as_str())
                    .collect::<Vec<_>>(),
                if index < 2 {
                    vec!["first-page-command"]
                } else {
                    vec!["last-page-command", "first-page-command"]
                }
            );
            assert_eq!(
                page.files[0].change_ids,
                [page.changes.last().expect("file origin").change_id.as_str()]
            );
            if index < 2 {
                assert!(page.files[0].coverage_notes.is_empty());
                assert!(page.files[0].unified_diff.contains('\u{1}'));
                let next = page.next_cursor.expect("continued review");
                cursor = Some(parse_cursor(&next).expect("valid review continuation"));
            } else {
                assert_eq!(
                    page.files[0].coverage_notes,
                    ["Patch exceeds the Saved Diff display limit."]
                );
                assert!(page.files[0].unified_diff.is_empty());
                assert!(page.files[1].unified_diff.contains("+final"));
                assert_eq!(
                    page.files[1].change_ids,
                    [page.changes[0].change_id.as_str()]
                );
                assert_eq!(page.next_cursor, None);
            }
        }
    }
}

#[test]
fn read_changes_excludes_retained_binary_files_from_counts_and_display() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let workspace = dir.path().join("ws");
    std::fs::create_dir_all(&workspace).expect("ws");
    let store_dir = dir.path().join("store");
    let store = ChangeHistoryStore::open(&store_dir).expect("open store");

    store
        .record_change(
            ChangeMetadata {
                thread_id: "thread-1".to_string(),
                session_id: "sess-1".to_string(),
                turn_id: "turn-1".to_string(),
                call_id: "call-bin-only".to_string(),
                author: None,
                source_kind: ChangeSourceKind::MchangesApply,
                workspace_root: workspace.clone(),
                created_at: 1,
                exit_code: Some(0),
                summary: Some("sqlite3".to_string()),
            },
            vec![PendingFileChange {
                rel_path: ".codex/logs_2.sqlite-shm".to_string(),
                abs_path: workspace.join(".codex/logs_2.sqlite-shm"),
                moved_from: None,
                before: FileSnapshot::Missing,
                after: FileSnapshot::Present(b"\x00\x01shm".to_vec()),
                coverage: CoverageStatus::Complete,
                scope: ChangeScope::Workspace,
            }],
        )
        .expect("record binary-only");

    store
        .record_change(
            ChangeMetadata {
                thread_id: "thread-1".to_string(),
                session_id: "sess-1".to_string(),
                turn_id: "turn-2".to_string(),
                call_id: "call-mixed".to_string(),
                author: None,
                source_kind: ChangeSourceKind::MchangesApply,
                workspace_root: workspace.clone(),
                created_at: 2,
                exit_code: Some(0),
                summary: Some("build".to_string()),
            },
            vec![
                PendingFileChange {
                    rel_path: "bin/app".to_string(),
                    abs_path: workspace.join("bin/app"),
                    moved_from: None,
                    before: FileSnapshot::Missing,
                    after: FileSnapshot::Present(b"\x7fELF\x02\x01\x01\x00".to_vec()),
                    coverage: CoverageStatus::Complete,
                    scope: ChangeScope::Workspace,
                },
                PendingFileChange {
                    rel_path: "src/lib.rs".to_string(),
                    abs_path: workspace.join("src/lib.rs"),
                    moved_from: None,
                    before: FileSnapshot::Missing,
                    after: FileSnapshot::Present(b"pub fn ok() {}\n".to_vec()),
                    coverage: CoverageStatus::Complete,
                    scope: ChangeScope::Workspace,
                },
            ],
        )
        .expect("record mixed");

    for per_capture in [false, true] {
        let resp = read_changes(
            store_dir.clone(),
            Some(workspace.display().to_string()),
            None,
            ThreadChangesReadParams {
                thread_id: "thread-1".to_string(),
                include_external: None,
                include_ephemeral: None,
                caller_thread_id: None,
                item_id: None,
                catalog_only: false,
                paths: None,
                receipt_item_ids: None,
                caller_counts_only: false,
                per_capture,
                limit: Some(50),
                cursor: None,
            },
            None,
        )
        .expect("read_changes");

        assert_eq!(resp.file_count, 1);
        assert_eq!(resp.files.len(), 1);
        assert_eq!(resp.files[0].path, "src/lib.rs");
        assert!(!resp.files[0].is_binary);
        assert_eq!(resp.changes.len(), 1);
        assert_eq!(resp.changes[0].paths, vec!["src/lib.rs"]);
        assert!(!resp.incomplete);
    }
}

#[test]
fn composed_first_page_returns_all_file_paths_beyond_limit() {
    let workspace = tempfile::tempdir().expect("temp workspace");
    let dir = workspace.path().join("history");
    let store = ChangeHistoryStore::open(dir.clone()).expect("open history");
    record(
        &store,
        workspace.path(),
        "c1",
        vec![("a.rs", "one\n".into())],
    );
    record(
        &store,
        workspace.path(),
        "c2",
        vec![("b.rs", "two\n".into())],
    );
    record(
        &store,
        workspace.path(),
        "c3",
        vec![("sub/c.rs", "three\n".into())],
    );
    let params = ThreadChangesReadParams {
        thread_id: "thread".into(),
        include_external: None,
        include_ephemeral: None,
        caller_thread_id: None,
        item_id: None,
        catalog_only: false,
        paths: None,
        receipt_item_ids: None,
        caller_counts_only: false,
        per_capture: false,
        limit: Some(1),
        cursor: None,
    };
    let first = read_changes(
        dir.clone(),
        Some(workspace.path().display().to_string()),
        None,
        params.clone(),
        None,
    )
    .expect("first page");
    assert_eq!(first.file_count, 3);
    assert_eq!(first.files.len(), 1);
    assert_eq!(
        first.file_paths,
        vec![
            workspace.path().join("sub/c.rs").display().to_string(),
            workspace.path().join("b.rs").display().to_string(),
            workspace.path().join("a.rs").display().to_string(),
        ]
    );
    let cursor = first
        .next_cursor
        .as_deref()
        .map(parse_cursor)
        .transpose()
        .expect("parse cursor");
    assert!(cursor.is_some());
    let second = read_changes(
        dir,
        Some(workspace.path().display().to_string()),
        None,
        params,
        cursor,
    )
    .expect("second page");
    assert_eq!(second.files.len(), 1);
    assert!(second.file_paths.is_empty());
}

#[test]
fn retained_ui_spec_follows_its_capture_not_the_current_file() {
    use serde_json::json;

    let ws = tempfile::tempdir().unwrap();
    let dir = ws.path().join("history");
    let path = ws.path().join("report");
    let spec = json!({
        "version": 1, "root": "body", "fallbackText": "Report",
        "elements": {
            "body": {"type": "Text", "props": {"body": "First edit"}, "children": ["graph"]},
            "graph": {"type": "Chart", "props": {"title": "History"}}
        }
    });
    let store = ChangeHistoryStore::open(&dir).unwrap();
    let stage = |content: &[u8]| {
        store
            .stage_blob(content, EntryKind::Regular { mode: 0o644 })
            .unwrap()
    };
    let first = stage(b"captured\n");
    for (call_id, before, after, ui_spec) in [
        (
            "first",
            FileState::Missing,
            first.clone(),
            Some(spec.clone()),
        ),
        ("next", first, stage(b"later\n"), None),
    ] {
        let file = FileEvidence {
            ui_spec,
            rel_path: "report".into(),
            abs_path: path.clone(),
            moved_from: None,
            kind: FileChangeKind::from_endpoints(&before, &after),
            before,
            after,
            coverage: CoverageStatus::Complete,
            scope: ChangeScope::Workspace,
        };
        // An alias in the same capture is not a later edit.
        let alias = FileEvidence {
            ui_spec: None,
            rel_path: "./report".into(),
            abs_path: ws.path().join("./report"),
            ..file.clone()
        };
        store
            .record_evidence(
                agent_fs_metadata(ws.path(), call_id),
                vec![file, alias],
                None,
                None,
            )
            .unwrap();
    }
    drop(store);
    std::fs::write(&path, "unrelated local text").unwrap();
    let read = |options, cursor| {
        read_changes(
            dir.clone(),
            None,
            None,
            serde_json::from_value(options).unwrap(),
            cursor,
        )
        .unwrap()
    };
    for params in [
        json!({"threadId":"thread","perCapture":true,"limit":1}),
        json!({"threadId":"thread","perCapture":true,"catalogOnly":true,"limit":1}),
        json!({"threadId":"thread","receiptItemIds":["first","next"],"limit":1}),
    ] {
        let latest = read(params.clone(), None);
        assert_eq!(latest.files[0].ui_spec, None);
        let cursor = parse_cursor(latest.next_cursor.as_deref().unwrap()).unwrap();
        let earlier = read(params, Some(cursor));
        assert_eq!(earlier.changes[0].item_id, "first");
        assert_eq!(
            serde_json::to_value(&earlier.files[0]).unwrap()["uiSpec"],
            spec
        );
    }
    let detail = read(json!({"threadId":"thread","itemId":"first"}), None);
    assert_eq!(
        serde_json::to_value(&detail.files[0]).unwrap()["uiSpec"],
        spec
    );
    assert!(detail.files[0].unified_diff.contains("+captured"));
    let composed = read(json!({"threadId":"thread"}), None);
    assert_eq!(composed.files[0].ui_spec, None);
    assert!(composed.files[0].unified_diff.contains("+later"));
}

#[test]
fn inline_specs_share_the_capture_page_budget_without_hiding_edits() {
    use serde_json::json;

    let ws = tempfile::tempdir().unwrap();
    let dir = ws.path().join("history");
    let store = ChangeHistoryStore::open(&dir).unwrap();
    let after = store
        .stage_blob(&b"original\n"[..], EntryKind::Regular { mode: 0o644 })
        .unwrap();
    let files = (0..10).map(|index| {
        let path = format!("file{index}");
        // The last attachment is small in memory but exceeds 512 KiB when encoded.
        let body = if index == 9 { "\u{1}".repeat(90_000) } else { "a".repeat(500_000) };
        FileEvidence {
            ui_spec: Some(json!({"version":1,"root":"t","elements":{"t":{"type":"Text","props":{"body":body}}}})),
            abs_path: ws.path().join(&path),
            rel_path: path,
            moved_from: None,
            kind: FileChangeKind::Add,
            before: FileState::Missing,
            after: after.clone(),
            coverage: CoverageStatus::Complete,
            scope: ChangeScope::Workspace,
        }
    }).collect();
    store
        .record_evidence(agent_fs_metadata(ws.path(), "edit"), files, None, None)
        .unwrap();
    let params: ThreadChangesReadParams = serde_json::from_value(json!({
        "threadId": "thread", "perCapture": true, "limit": 100
    }))
    .unwrap();
    let first = read_changes(dir.clone(), None, None, params.clone(), None).unwrap();
    let cursor = parse_cursor(first.next_cursor.as_deref().unwrap()).unwrap();
    let last = read_changes(dir, None, None, params, Some(cursor)).unwrap();
    assert!(last.next_cursor.is_none());
    for page in [&first, &last] {
        assert!(serde_json::to_vec(page).unwrap().len() < CAPTURE_PAGE_BYTES);
    }
    assert_eq!(first.files.len() + last.files.len(), 10);
    for file in first.files.iter().chain(&last.files) {
        assert!(file.unified_diff.contains("+original"));
        assert_eq!(file.ui_spec.is_some(), file.path != "file9");
    }
}

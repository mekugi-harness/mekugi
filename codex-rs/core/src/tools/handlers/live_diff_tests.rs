use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use codex_protocol::protocol::{EventMsg, FileChange};
use pretty_assertions::assert_eq;
use tokio_util::sync::CancellationToken;

use super::{
    ArgumentPreview, BaselineRef, EditKind, MAX_REPLACE_OUTPUT_BYTES, MAX_STREAM_FILE_BYTES,
    PatchPreview, PreviewBaselines, ProjectedEdit, ReplaceCount, ReplaceOp,
};
use crate::session::step_context::StepContext;
use crate::session::tests::make_session_and_context;

#[test]
fn replace_all_renders_anchored_unified_diff_for_multiple_occurrences() {
    let before = "\
line 1
line 2
line 3
line 4
line 5
line 6
use old_pkg::alpha;
line 8
line 9
line 10
line 11
line 12
line 13
line 14
line 15
line 16
line 17
line 18
line 19
use old_pkg::beta;
line 21
line 22
";
    let change = EditKind::Replace(vec![ReplaceOp {
        old: "old_pkg".to_string(),
        new: "new_pkg".to_string(),
        count: ReplaceCount::All,
    }])
    .render(BaselineRef::Text(before));

    let FileChange::Update {
        unified_diff,
        move_path,
    } = change
    else {
        panic!("expected FileChange::Update");
    };
    assert_eq!(move_path, None);
    assert!(
        unified_diff.contains("@@ -2,11 +2,11 @@\n"),
        "expected first anchored hunk with 5 context lines, got:\n{unified_diff}"
    );
    assert!(
        unified_diff.contains("-use old_pkg::alpha;\n+use new_pkg::alpha;\n"),
        "expected first replacement, got:\n{unified_diff}"
    );
    assert!(
        unified_diff.contains("@@ -15,8 +15,8 @@\n"),
        "expected second anchored hunk with 5 context lines, got:\n{unified_diff}"
    );
    assert!(
        unified_diff.contains("-use old_pkg::beta;\n+use new_pkg::beta;\n"),
        "expected second replacement, got:\n{unified_diff}"
    );
}

#[test]
fn replace_limit_replaces_only_first_n_occurrences() {
    let before = "alpha foo\nbeta foo\ngamma foo\n";
    let change = EditKind::Replace(vec![ReplaceOp {
        old: "foo".to_string(),
        new: "bar".to_string(),
        count: ReplaceCount::Limit(2),
    }])
    .render(BaselineRef::Text(before));

    assert_eq!(
        change,
        FileChange::Update {
            unified_diff: "\
@@ -1,3 +1,3 @@
-alpha foo
-beta foo
+alpha bar
+beta bar
 gamma foo
"
            .to_string(),
            move_path: None,
        }
    );
}

#[test]
fn replace_limit_zero_is_a_noop_and_preserves_subsequent_anchored_edits() {
    let before = "one\ntwo\nthree\n";

    let noop = EditKind::Replace(vec![ReplaceOp {
        old: "one".to_string(),
        new: "ONE".to_string(),
        count: ReplaceCount::Limit(0),
    }])
    .render(BaselineRef::Text(before));
    assert_eq!(
        noop,
        FileChange::Update {
            unified_diff: String::new(),
            move_path: None,
        }
    );

    let noop_unanchored = EditKind::Replace(vec![ReplaceOp {
        old: "one".to_string(),
        new: "ONE".to_string(),
        count: ReplaceCount::Limit(0),
    }])
    .render(BaselineRef::Missing);
    assert_eq!(
        noop_unanchored,
        FileChange::Update {
            unified_diff: String::new(),
            move_path: None,
        }
    );

    let combined = EditKind::Replace(vec![
        ReplaceOp {
            old: "missing".to_string(),
            new: "unused".to_string(),
            count: ReplaceCount::Limit(0),
        },
        ReplaceOp {
            old: "two".to_string(),
            new: "TWO".to_string(),
            count: ReplaceCount::Limit(1),
        },
    ])
    .render(BaselineRef::Text(before));
    assert_eq!(
        combined,
        FileChange::Update {
            unified_diff: "@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n".to_string(),
            move_path: None,
        }
    );
}

#[test]
fn replace_unresolved_and_overflow_fall_back_to_unanchored_hunk() {
    let before = "foo\nfoo\n";
    let unresolved = EditKind::Replace(vec![ReplaceOp {
        old: "foo".to_string(),
        new: "bar".to_string(),
        count: ReplaceCount::Unresolved,
    }])
    .render(BaselineRef::Text(before));
    assert_eq!(
        unresolved,
        FileChange::Update {
            unified_diff: "@@\n-foo\n+bar\n".to_string(),
            move_path: None,
        }
    );

    // Expanding a 1-byte token into a large string across many matches must
    // abort at MAX_REPLACE_OUTPUT_BYTES and fall back instead of allocating
    // unbounded output.
    let repeated = "a".repeat(1024);
    let huge_new = "b".repeat((MAX_REPLACE_OUTPUT_BYTES / 512) + 1);
    let overflow = EditKind::Replace(vec![ReplaceOp {
        old: "a".to_string(),
        new: huge_new.clone(),
        count: ReplaceCount::All,
    }])
    .render(BaselineRef::Text(&repeated));
    assert_eq!(
        overflow,
        FileChange::Update {
            unified_diff: format!("@@\n-a\n+{huge_new}\n"),
            move_path: None,
        }
    );

    // Dense short-row files below MAX_STREAM_FILE_BYTES (e.g. 30,000 rows of
    // "0,x\n") exceed MAX_REPLACE_MATCHES and fall back immediately instead of
    // stalling Myers diff on tens of thousands of changed lines.
    let dense_rows = "0,x\n".repeat(super::MAX_REPLACE_MATCHES + 1);
    assert!(dense_rows.len() <= MAX_STREAM_FILE_BYTES);
    let dense = EditKind::Replace(vec![ReplaceOp {
        old: "x".to_string(),
        new: "y".to_string(),
        count: ReplaceCount::All,
    }])
    .render(BaselineRef::Text(&dense_rows));
    assert_eq!(
        dense,
        FileChange::Update {
            unified_diff: "@@\n-x\n+y\n".to_string(),
            move_path: None,
        }
    );
}

#[test]
fn write_distinguishes_missing_text_and_existing_unreadable_baselines() {
    assert_eq!(
        EditKind::Write {
            content: "hello\nworld\n".to_string(),
            append: false,
        }
        .render(BaselineRef::Missing),
        FileChange::Add {
            content: "hello\nworld\n".to_string(),
        }
    );

    assert_eq!(
        EditKind::Write {
            content: "hello\nworld\n".to_string(),
            append: false,
        }
        .render(BaselineRef::ExistingUnreadable),
        FileChange::Update {
            unified_diff: "@@\n+hello\n+world\n".to_string(),
            move_path: None,
        }
    );

    assert_eq!(
        EditKind::Write {
            content: "tail\n".to_string(),
            append: true,
        }
        .render(BaselineRef::ExistingUnreadable),
        FileChange::Update {
            unified_diff: "@@\n+tail\n".to_string(),
            move_path: None,
        }
    );

    assert_eq!(
        EditKind::Write {
            content: String::new(),
            append: false,
        }
        .render(BaselineRef::ExistingUnreadable),
        FileChange::Update {
            unified_diff: String::new(),
            move_path: None,
        }
    );
}

async fn tempdir_step() -> (tempfile::TempDir, Arc<StepContext>, PathBuf) {
    use crate::environment_selection::TurnEnvironmentState;
    use codex_utils_path_uri::PathUri;

    let tmp = tempfile::tempdir().expect("tempdir");
    let (_session, mut turn) = make_session_and_context().await;
    let TurnEnvironmentState::Ready(environment) = &mut turn.initial_environments.environments[0]
    else {
        panic!("ready environment");
    };
    environment.selection.cwd = PathUri::from_host_native_path(tmp.path()).expect("tempdir uri");
    let root = tmp.path().to_path_buf();
    let step = StepContext::for_test(Arc::new(turn));
    (tmp, step, root)
}

#[tokio::test]
async fn preview_baselines_render_oversized_and_binary_writes_as_updates() {
    let (_tmp, step, root) = tempdir_step().await;

    let large_path = root.join("large.txt");
    let binary_path = root.join("binary.dat");
    let non_utf8_path = root.join("latin1.txt");
    let missing_path = root.join("created.txt");

    std::fs::write(&large_path, "x".repeat(MAX_STREAM_FILE_BYTES + 1)).expect("write large file");
    std::fs::write(&binary_path, b"abc\0def").expect("write binary file");
    std::fs::write(&non_utf8_path, [0xff, 0xfe, b'\n']).expect("write non-utf8 file");

    let mut changes = HashMap::new();
    for (path, rel, append) in [
        (&large_path, "large.txt", false),
        (&binary_path, "binary.dat", false),
        (&non_utf8_path, "latin1.txt", true),
        (&missing_path, "created.txt", false),
    ] {
        changes.insert(
            path.clone(),
            ProjectedEdit {
                source: Some((None, PathBuf::from(rel))),
                kind: EditKind::Write {
                    content: "line1\nline2\n".to_string(),
                    append,
                },
            },
        );
    }

    let mut baselines = PreviewBaselines::default();
    let cancel = CancellationToken::new();
    let event = baselines
        .render(
            ArgumentPreview::Patch(PatchPreview {
                call_id: "call-write".to_string(),
                changes,
                complete: false,
            }),
            &step.environments,
            &cancel,
        )
        .await;

    let EventMsg::PatchApplyUpdated(update) = event else {
        panic!("expected PatchApplyUpdated");
    };
    assert_eq!(
        update.changes.get(&large_path),
        Some(&FileChange::Update {
            unified_diff: "@@\n+line1\n+line2\n".to_string(),
            move_path: None,
        })
    );
    assert_eq!(
        update.changes.get(&binary_path),
        Some(&FileChange::Update {
            unified_diff: "@@\n+line1\n+line2\n".to_string(),
            move_path: None,
        })
    );
    assert_eq!(
        update.changes.get(&non_utf8_path),
        Some(&FileChange::Update {
            unified_diff: "@@\n+line1\n+line2\n".to_string(),
            move_path: None,
        })
    );
    assert_eq!(
        update.changes.get(&missing_path),
        Some(&FileChange::Add {
            content: "line1\nline2\n".to_string(),
        })
    );
}

#[tokio::test]
async fn preview_baselines_cancelled_read_does_not_cache_missing() {
    let (_tmp, step, root) = tempdir_step().await;
    let path = root.join("existing.txt");
    std::fs::write(&path, "before\n").expect("write existing file");

    let make_preview = || {
        let mut changes = HashMap::new();
        changes.insert(
            path.clone(),
            ProjectedEdit {
                source: Some((None, PathBuf::from("existing.txt"))),
                kind: EditKind::Write {
                    content: "after\n".to_string(),
                    append: false,
                },
            },
        );
        ArgumentPreview::Patch(PatchPreview {
            call_id: "call-cancel".to_string(),
            changes,
            complete: false,
        })
    };

    let mut baselines = PreviewBaselines::default();
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let first = baselines
        .render(make_preview(), &step.environments, &cancelled)
        .await;
    let EventMsg::PatchApplyUpdated(first) = first else {
        panic!("expected PatchApplyUpdated");
    };
    assert_eq!(
        first.changes.get(&path),
        Some(&FileChange::Add {
            content: "after\n".to_string(),
        })
    );

    let active = CancellationToken::new();
    let second = baselines
        .render(make_preview(), &step.environments, &active)
        .await;
    let EventMsg::PatchApplyUpdated(second) = second else {
        panic!("expected PatchApplyUpdated");
    };
    assert_eq!(
        second.changes.get(&path),
        Some(&FileChange::Update {
            unified_diff: "@@ -1 +1 @@\n-before\n+after\n".to_string(),
            move_path: None,
        })
    );
}

#[test]
fn code_mode_projector_emits_complete_on_nested_edit_end_and_finish() {
    use crate::tools::handlers::unified_exec::CodeModeEditProjector;

    let cwd = PathBuf::from("/workspace");
    let mut projector = CodeModeEditProjector::default();
    let patch_call = r#"await tools.apply_patch("*** Begin Patch\n*** Add File: a.txt\n+hello\n*** End Patch\n");"#;
    let settled = projector
        .consume_diff(&cwd, "call-cm-1".to_string(), patch_call)
        .expect("completed nested apply_patch emits settled preview");
    assert!(settled.complete);
    assert!(settled.changes.contains_key(&cwd.join("a.txt")));

    let trailing_non_edit = "await tools.exec_command({ cmd: \"cargo test\" });\n";
    assert!(
        projector
            .consume_diff(&cwd, "call-cm-1".to_string(), trailing_non_edit)
            .is_none(),
        "non-edit tail after settled edit should not re-emit live preview"
    );
    assert!(
        projector.finish().is_none(),
        "finish after already-complete preview should not duplicate completion"
    );
}

#[test]
fn code_mode_projector_finish_marks_in_flight_preview_complete() {
    use crate::tools::handlers::unified_exec::CodeModeEditProjector;

    let cwd = PathBuf::from("/workspace");
    let mut projector = CodeModeEditProjector::default();
    let partial = r#"await tools.apply_patch("*** Begin Patch\n*** Add File: b.txt\n+line1\n"#;
    let first = projector
        .consume_diff(&cwd, "call-cm-2".to_string(), partial)
        .expect("partial edit emits live preview");
    assert!(!first.complete);

    let finished = projector
        .finish()
        .expect("finish emits completion even without new dirty chunks");
    assert!(finished.complete);
    assert!(finished.changes.contains_key(&cwd.join("b.txt")));
}

#[test]
fn prop_live_diff_five_context_lines_and_counted_replace() {
    let mut state: u64 = 0x32eb_ce0d_c400_0001;
    let mut next_usize = |max: usize| {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) as usize) % max
    };

    // Property test for 2830c437d8 & 32ebce0dc4:
    // 1) An isolated single-line replacement surrounded by >= 5 lines on both sides
    //    always includes at least 5 context lines above and below.
    // 2) ReplaceCount::Limit(k) replaces exactly min(k, occurrences) matching lines.
    for case in 0..128 {
        let before_pad = next_usize(6) + 5;
        let after_pad = next_usize(6) + 5;
        let occurrences = next_usize(5) + 1;
        let limit = next_usize(6) + 1;

        let mut lines = Vec::new();
        for i in 0..before_pad {
            lines.push(format!("ctx_pre_{i}"));
        }
        for occ in 0..occurrences {
            lines.push(format!("target_token_{occ} = old_val;"));
            if occ + 1 < occurrences {
                for j in 0..12 {
                    lines.push(format!("gap_{occ}_{j}"));
                }
            }
        }
        for i in 0..after_pad {
            lines.push(format!("ctx_post_{i}"));
        }
        let before = format!("{}\n", lines.join("\n"));

        let change = EditKind::Replace(vec![ReplaceOp {
            old: "old_val".to_string(),
            new: "new_val".to_string(),
            count: ReplaceCount::Limit(limit),
        }])
        .render(BaselineRef::Text(&before));

        let FileChange::Update { unified_diff, .. } = change else {
            panic!("case {case}: expected FileChange::Update");
        };

        let expected_replacements = limit.min(occurrences);
        let removed_count = unified_diff
            .lines()
            .filter(|l| l.starts_with('-') && !l.starts_with("---"))
            .count();
        let added_count = unified_diff
            .lines()
            .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
            .count();
        assert_eq!(
            removed_count, expected_replacements,
            "case {case} (occ={occurrences}, limit={limit}): removed line count mismatch in:\n{unified_diff}"
        );
        assert_eq!(
            added_count, expected_replacements,
            "case {case} (occ={occurrences}, limit={limit}): added line count mismatch in:\n{unified_diff}"
        );

        // Verify at least 5 leading context lines appear before the first replaced line.
        let mut leading_ctx = 0usize;
        let mut in_first_hunk = false;
        for line in unified_diff.lines() {
            if line.starts_with("@@ ") {
                in_first_hunk = true;
                continue;
            }
            if !in_first_hunk {
                continue;
            }
            if line.starts_with(' ') {
                leading_ctx += 1;
            } else {
                break;
            }
        }
        assert!(
            leading_ctx >= 5,
            "case {case}: expected >= 5 leading context lines, got {leading_ctx} in:\n{unified_diff}"
        );
    }
}

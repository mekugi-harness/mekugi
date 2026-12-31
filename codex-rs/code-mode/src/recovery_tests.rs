use super::*;
use crate::parse_exec_source;
use pretty_assertions::assert_eq;
use std::time::Duration;

fn attempt(recovery: &ExecRecovery, input: &str) -> ExecAttempt {
    match recovery
        .prepare(parse_exec_source(input).unwrap(), "call-1", None)
        .unwrap()
    {
        ExecPlan::Execute(attempt) => attempt,
        ExecPlan::Duplicate(handle) => panic!("unexpected duplicate: {handle}"),
    }
}

fn failure(id: &str) -> RuntimeResponse {
    RuntimeResponse::Result {
        cell_id: CellId::new(id.into()),
        content_items: vec![],
        error_text: Some("SyntaxError: bad".into()),
        requested_cwd: None,
        can_recover: true,
        result_buffered_for: Duration::ZERO,
        code_mode_host_duration: None,
        figure_usage: Default::default(),
    }
}

fn target(recovery: &ExecRecovery, attempt: ExecAttempt, cell: &str) -> String {
    let hint = recovery
        .observe(Some(attempt), &failure(cell), || ())
        .unwrap();
    hint.strip_prefix("\nRecover: ")
        .unwrap()
        .split_once(" then ")
        .unwrap()
        .0
        .to_owned()
}

fn script(bytes: usize) -> String {
    let mut source = "bad\n//".to_string();
    source.push_str(&"x".repeat(bytes - source.len()));
    source
}

#[test]
fn only_matching_edits_consume_and_failed_revisions_inherit_options() {
    let recovery = ExecRecovery::default();
    let source = script(1_600);
    let input = format!("// @exec: {{\"yield_time_ms\":777,\"max_output_tokens\":900}}\n{source}");
    let pragma = target(&recovery, attempt(&recovery, &input), "1");
    for invalid in [
        "@@ 1\n-missing\n+ok",
        "@@ 1\n-bad\n+ok\n@@ 3\n-absent\n+ok",
        "text('not a diff')",
    ] {
        let parsed = parse_exec_source(&format!("{pragma}\n{invalid}")).unwrap();
        assert!(recovery.prepare(parsed, "bad", None).is_err());
    }
    let first = format!("{pragma}\n@@ 1\n-bad\n+still_bad");
    let revised = attempt(&recovery, &first);
    assert_eq!(revised.args.code, source.replace("bad", "still_bad"));
    assert_eq!(
        (revised.args.yield_time_ms, revised.args.max_output_tokens),
        (Some(777), Some(900))
    );
    let next = target(&recovery, revised, "2");
    assert_ne!(next, pragma);
    assert!(
        matches!(recovery.prepare(parse_exec_source(&first).unwrap(), "call-2", None),
        Ok(ExecPlan::Duplicate(handle)) if handle == "call call-1")
    );
    let other = first.replace("still_bad", "other");
    assert!(
        recovery
            .prepare(parse_exec_source(&other).unwrap(), "call-3", None)
            .is_err()
    );
    let retry = next.replace('}', ",\"yield_time_ms\":0}");
    let last = attempt(&recovery, &format!("{retry}\n@@\n-still_bad\n+good"));
    assert_eq!(last.args.code, source.replace("bad", "good"));
    assert_eq!(
        (last.args.yield_time_ms, last.args.max_output_tokens),
        (Some(0), Some(900))
    );
}

#[test]
fn targets_are_session_local_bounded_and_invalidated_on_reset() {
    let left = ExecRecovery::default();
    let right = ExecRecovery::default();
    let source = script(1_500);
    let make = |r: &ExecRecovery, source: &str, cell: &str| {
        let pragma = target(r, attempt(r, source), cell);
        format!("{pragma}\n@@ 1\n-bad\n+good")
    };
    let stale = |r: &ExecRecovery, input: &str| {
        assert!(
            r.prepare(parse_exec_source(input).unwrap(), "retry", None)
                .is_err()
        );
    };
    let first = make(&left, &source, "1");
    let other = make(&right, &source, "1");
    stale(&right, &first);
    stale(&left, &other);
    let second = make(&left, &source, "2");
    for id in ["3", "4", "5"] {
        make(&left, &source, id);
    }
    stale(&left, &first);
    assert_eq!(
        attempt(&left, &second).args.code,
        source.replace("bad", "good")
    );
    let full = make(&left, &script(MAX_RECOVERY_BYTES), "6");
    let latest = make(&left, &source, "7");
    stale(&left, &full);
    let running = attempt(&left, &source);
    left.clear();
    assert!(left.observe(Some(running), &failure("8"), || ()).is_none());
    stale(&left, &latest);
    stale(&left, &second);
    assert_eq!(
        attempt(&right, &other).args.code,
        source.replace("bad", "good")
    );
}

#[test]
fn waiting_in_a_different_workspace_cannot_offer_an_old_source() {
    let recovery = ExecRecovery::default();
    let source = parse_exec_source(&script(1_500)).unwrap();
    let ExecPlan::Execute(attempt) = recovery.prepare_in(source, "first", None, || "a").unwrap()
    else {
        panic!("new script should execute");
    };
    let yielded = RuntimeResponse::Yielded {
        cell_id: CellId::new("1".into()),
        content_items: vec![],
        code_mode_host_duration: None,
        figure_usage: Default::default(),
    };
    assert!(recovery.observe(Some(attempt), &yielded, || "a").is_none());
    assert!(recovery.observe(None, &failure("1"), || "b").is_none());
    assert!(recovery.observe(None, &failure("1"), || "a").is_none());
}

#[test]
fn only_the_four_most_recent_repairs_return_duplicate_handles() {
    let recovery = ExecRecovery::default();
    let source = script(1_500);
    let edits: Vec<_> = (1..=5)
        .map(|i| {
            let pragma = target(&recovery, attempt(&recovery, &source), &i.to_string());
            let edit = format!("{pragma}\n@@ 1\n-bad\n+good");
            attempt(&recovery, &edit);
            edit
        })
        .collect();
    let repeat = |input: &str| recovery.prepare(parse_exec_source(input).unwrap(), "again", None);
    assert!(repeat(&edits[0]).is_err());
    for edit in &edits[1..] {
        assert!(matches!(repeat(edit), Ok(ExecPlan::Duplicate(_))));
    }
}

#[test]
fn competing_repairs_have_one_owner() {
    let recovery = ExecRecovery::default();
    let pragma = target(&recovery, attempt(&recovery, &script(1_500)), "1");
    let input = format!("{pragma}\n@@ 1\n-bad\n+good");
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..8)
            .map(|i| {
                let recovery = &recovery;
                let barrier = &barrier;
                let parsed = parse_exec_source(&input).unwrap();
                scope.spawn(move || {
                    barrier.wait();
                    recovery.prepare(parsed, &i.to_string(), None).unwrap()
                })
            })
            .collect();
        let results: Vec<_> = jobs.into_iter().map(|job| job.join().unwrap()).collect();
        let owners: Vec<_> = results
            .iter()
            .filter_map(|result| match result {
                ExecPlan::Execute(owner) => Some(&owner.call_id),
                ExecPlan::Duplicate(_) => None,
            })
            .collect();
        assert_eq!(owners.len(), 1);
        for result in &results {
            if let ExecPlan::Duplicate(handle) = result {
                assert_eq!(handle, &format!("call {}", owners[0]));
            }
        }
    });
}

#[test]
fn recovery_ids_increment_monotonically_with_rec_prefix() {
    let recovery = ExecRecovery::default();
    let source = script(1_500);
    let parse_num = |pragma: String| -> u64 {
        let id = pragma
            .strip_prefix("// @exec: {\"recover\":\"rec")
            .and_then(|s| s.strip_suffix("\"}"))
            .expect("rec<N> pragma");
        id.parse().expect("numeric recovery id")
    };
    let first = parse_num(target(&recovery, attempt(&recovery, &source), "1"));
    let second = parse_num(target(&recovery, attempt(&recovery, &source), "2"));
    assert!(first >= 1);
    assert!(second > first);
}

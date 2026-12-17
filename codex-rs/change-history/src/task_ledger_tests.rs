use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

fn task() -> Value {
    json!({
        "title": "Validate delivery", "cwd": "/project", "status": "active", "note": "Check gate",
        "constraints": ["no push"], "resume": ["report.md"],
        "lines": [
            {"id":"L1","outcome":"Deliver","source":"brief","status":"done","evidence":"receipt"},
            {"id":"L2","outcome":"Check","source":"brief","status":"active"},
            {"id":"L3","outcome":"Ship","source":"brief","status":"pending"},
            {"id":"L4","outcome":"Publish","source":"brief","status":"blocked","evidence":"awaiting approval"}
        ]
    })
}

#[test]
fn schema_validates_required_fields_and_lifecycle() {
    let parsed = parse(&serde_json::to_vec(&task()).unwrap()).unwrap();
    assert_eq!(parsed.lines.len(), 4);
    assert_eq!(parsed.lines[1].status, Status::Active);
    assert_eq!(parsed.lines[1].evidence, None);
    for (pointer, replacement, expected) in [
        ("/status", json!("done"), "unfinished"),
        ("/status", json!("unknown"), "unknown"),
        ("/cwd", json!("relative"), "absolute"),
        ("/constraints", json!([1]), "constraints"),
        ("/resume", json!(false), "resume"),
        (
            "/lines/1",
            json!(["L2", "Check", "brief", "active", null]),
            "object",
        ),
        ("/lines/1/source", json!(" "), "source"),
        ("/lines/2/status", json!("active"), "one line"),
        ("/lines/2/status", json!("open"), "open"),
        ("/lines/0/evidence", json!(""), "evidence"),
        ("/lines/3/evidence", Value::Null, "evidence"),
    ] {
        let mut bad = task();
        *bad.pointer_mut(pointer).unwrap() = replacement;
        let error = parse(&serde_json::to_vec(&bad).unwrap()).unwrap_err();
        assert!(error.contains(expected), "{pointer}: {error}");
    }
    for (pointer, fields) in [
        ("", &["title", "cwd", "status", "note", "lines"][..]),
        (
            "/lines/0",
            &["id", "outcome", "source", "status", "evidence"][..],
        ),
    ] {
        let mut bad = task();
        bad.pointer_mut(pointer).unwrap()["extra"] = json!("bad");
        assert!(
            parse(&serde_json::to_vec(&bad).unwrap())
                .unwrap_err()
                .contains("extra")
        );
        for &field in fields {
            let mut bad = task();
            bad.pointer_mut(pointer)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert!(
                parse(&serde_json::to_vec(&bad).unwrap())
                    .unwrap_err()
                    .contains(field),
                "{pointer}/{field}"
            );
        }
    }
}

#[test]
fn matches_only_the_current_session_even_after_deletion() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    assert!(matches(dir, &dir.join("codex-demo-12.json"), "demo"));
    assert!(!matches(dir, &dir.join("other/codex-demo-12.json"), "demo"));
    assert!(!matches(
        dir,
        &dir.join("codex-demo.json"),
        "../agent-work/codex-demo"
    ));
    let missing = root.path().join("absent");
    assert!(paths(&missing, "demo").unwrap().is_empty());
    for file in [
        "codex-demox.json",
        "codex-demo-.json",
        "codex-demo-2.json.tmp",
        "codex-demo-a.json",
        "claude-demo.json",
        "codex-demo-2-3.json",
    ] {
        fs::write(root.path().join(file), b"{").unwrap();
    }
    assert_eq!(stop_reason(root.path(), "demo").unwrap(), None);
}

#[test]
fn malformed_suffix_wins_over_unfinished_then_rechecks_live_files() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("codex-demo.json");
    let second = root.path().join("codex-demo-2.json");
    let last = root.path().join("codex-demo-10.json");
    let mut blocked = task();
    blocked["status"] = json!("blocked");
    let blocked = serde_json::to_vec(&blocked).unwrap();
    fs::write(&first, serde_json::to_vec(&task()).unwrap()).unwrap();
    fs::write(&last, b"{").unwrap();
    fs::write(&second, b"[]").unwrap();
    assert_eq!(
        paths(root.path(), "demo").unwrap(),
        vec![first.clone(), second.clone(), last.clone()]
    );
    assert!(
        stop_reason(root.path(), "demo")
            .unwrap()
            .unwrap()
            .contains("demo-2.json")
    );
    fs::write(&second, &blocked).unwrap();
    assert!(
        stop_reason(root.path(), "demo")
            .unwrap()
            .unwrap()
            .contains("Invalid JSON")
    );
    fs::remove_file(&last).unwrap();
    assert!(
        stop_reason(root.path(), "demo")
            .unwrap()
            .unwrap()
            .contains("L2")
    );
    fs::write(first, blocked).unwrap();
    assert_eq!(stop_reason(root.path(), "demo").unwrap(), None);
}

#[test]
fn admitted_state_directory_and_home_are_not_inherited_from_daemon() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().to_string_lossy().into_owned();
    let mut environment = HashMap::from([("HOME".to_owned(), home)]);
    let fallback = Some(root.path().join(".local/state/agent-work"));
    assert_eq!(dir(Some(&environment)), fallback);
    environment.insert("XDG_STATE_HOME".into(), String::new());
    assert_eq!(dir(Some(&environment)), fallback);
    let state = root.path().join("profile-state");
    environment.insert("XDG_STATE_HOME".into(), state.display().to_string());
    assert_eq!(dir(Some(&environment)), Some(state.join("agent-work")));
    assert_eq!(dir(Some(&HashMap::new())), None);
}

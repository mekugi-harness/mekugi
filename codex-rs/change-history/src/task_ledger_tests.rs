use super::TaskLedger;
use super::parse;
use serde_json::json;
use std::collections::HashMap;

#[test]
fn closed_schema_rejects_nonobjects_unknown_fields_and_missing_evidence() {
    let valid = json!({"title":"Task","cwd":"/work","status":"active","note":"Proceed",
        "lines":[{"id":"L1","outcome":"Test","source":"Request","status":"active"}]});
    let decode = |value| parse(&serde_json::to_vec(&value).unwrap());
    assert!(decode(valid.clone()).is_ok());
    assert!(decode(json!(["Task", "/work", "active", "Proceed", [], [], []])).is_err());
    for bad in [
        json!(["L1", "Test", "Request", "active", null]),
        json!({"id":"L1","outcome":"Test","source":"Request","status":"active","extra":true}),
        json!({"id":"L1","outcome":"Test","source":"Request","status":"blocked"}),
        json!({"id":"L1","outcome":"Test","source":"Request","status":"done","evidence":null}),
    ] {
        let mut task = valid.clone();
        task["lines"][0] = bad;
        assert!(decode(task).is_err());
    }
    let mut unknown = valid;
    unknown["unrecognized"] = json!(true);
    assert!(decode(unknown).is_err());
}

#[test]
fn resolution_does_not_create_or_read_files_and_respects_family_home() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let mut environment = HashMap::from([("HOME".into(), path.display().to_string())]);
    let ledger = TaskLedger::resolve(Some(&environment), path, "session").unwrap();
    assert_eq!(
        ledger.base_path(),
        path.join(".local/state/agent-work/codex-session.json")
    );
    assert_eq!(ledger.stop_reason().unwrap(), None);
    environment.insert(
        "XDG_STATE_HOME".into(),
        path.join("profile-state").display().to_string(),
    );
    assert_eq!(
        TaskLedger::resolve(Some(&environment), path, "session")
            .unwrap()
            .base_path(),
        path.join("profile-state/agent-work/codex-session.json")
    );
    assert_eq!(std::fs::read_dir(path).unwrap().count(), 0);
}

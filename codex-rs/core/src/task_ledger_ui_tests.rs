use super::*;
use pretty_assertions::assert_eq;

const VALID: &[u8] = br#"{
    "title":"Reconnect","cwd":"/repo","status":"active","note":"Test offline",
    "lines":[
        {"id":"b","outcome":"Recover","source":"request","status":"done","evidence":"restored"},
        {"id":"a","outcome":"Replay","source":"request","status":"active"},
        {"id":"d","outcome":"Verify","source":"request","status":"blocked","evidence":"offline"},
        {"id":"c","outcome":"Publish","source":"request","status":"pending"}
    ]
}"#;

#[test]
fn ordered_outcomes_and_latest_note_come_from_captured_bytes() {
    let spec = project(Path::new("codex-example.json"), Some(VALID), None);
    let elements = &spec["elements"];
    assert_eq!(
        elements[spec["root"].as_str().unwrap()],
        json!({
            "type":"Card","props":{"title":"Reconnect","subtitle":"Test offline","status":"active","badge":"1 of 4"},
            "children":["lines"]
        })
    );
    assert_eq!(elements["lines"]["children"], json!(["1", "2", "3", "4"]));
    assert_eq!(
        elements["2"],
        json!({
            "type":"CheckItem","props":{"id":"a","index":2,"label":"Replay","status":"active"}
        })
    );
    for (i, status) in ["done", "active", "blocked", "pending"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(elements[(i + 1).to_string()]["props"]["status"], status);
    }
}

#[test]
fn warning_never_presents_an_old_card_as_current() {
    let path = Path::new("/tmp/codex-example-2.json");
    for broken in [b"{".as_slice(), b"{}"] {
        let spec = project(path, Some(broken), Some(VALID));
        let elements = &spec["elements"];
        assert_eq!(elements["history"]["children"], json!(["warning", "task"]));
        assert_eq!(
            elements["warning"]["props"]["title"],
            "codex-example-2.json"
        );
        assert_eq!(
            elements["warning"]["props"]["body"],
            task_ledger::parse(broken).unwrap_err()
        );
        assert_eq!(elements["task"]["props"]["title"], "Previous · Reconnect");
        assert_eq!(project(path, Some(broken), None)["root"], "warning");
    }
    let deletion = project(path, None, Some(VALID));
    assert_eq!(
        deletion["elements"]["removed"]["props"]["subtitle"],
        "codex-example-2.json"
    );
    assert!(deletion["elements"].get("task").is_none());
}

use super::*;
use crate::figure::validate_figure_json;
use pretty_assertions::assert_eq;

fn pr() -> Value {
    json!({"type":"pr","repo":"org/app","title":"Retry","number":42,"url":"https://EXAMPLE.org:443/path/../42","state":"open"})
}

fn freeze(data: &Value) -> Value {
    serde_json::from_str(&validate_figure_json(&data.to_string()).unwrap()).unwrap()
}

#[test]
fn freezes_independent_facts() {
    let mut data = pr();
    let frozen = freeze(&data);
    assert_eq!(frozen["version"], 1);
    assert_eq!(frozen["url"], "https://example.org/42");
    for key in [
        "review",
        "observedAt",
        "checkCounts",
        "checks",
        "all_clear",
        "mergeable",
    ] {
        assert!(frozen.get(key).is_none());
    }
    data["commit"] = json!("ABcd123");
    data["observedAt"] = json!(0);
    data["changes"] = json!({"files":0,"additions":0,"deletions":0,"commits":0});
    data["unresolved"] = json!(2);
    for state in ["draft", "open", "closed", "merged"] {
        data["state"] = json!(state);
        for review in [
            "approved",
            "changes_requested",
            "required",
            "pending",
            "unknown",
        ] {
            data["review"] = json!(review);
            let mut expected = data.clone();
            expected["version"] = json!(1);
            expected["url"] = json!("https://example.org/42");
            expected["commit"] = json!("abcd123");
            assert_eq!(freeze(&data), expected);
        }
    }
}

#[test]
fn exact_check_counts_and_limits() {
    let mut data = pr();
    data["links"] = json!(vec![json!({"label":" CI ","url":"https://EXAMPLE.org"}); 4]);
    data["checks"] = json!([]);
    let mut expected = json!({"total":0,"passed":0,"failed":0,"running":0,"pending":0,"blocked":0,"unknown":0,"skipped":0,"cancelled":0});
    assert_eq!(freeze(&data)["checkCounts"], expected);
    data["checks"] = json!(vec![json!({"label":"Tests","state":"passed"}); 64]);
    expected["total"] = json!(64);
    expected["passed"] = json!(64);
    assert_eq!(freeze(&data)["checkCounts"], expected);
    data["checks"][0]["state"] = json!("failed");
    expected["failed"] = json!(1);
    expected["passed"] = json!(63);
    let frozen = freeze(&data);
    assert_eq!(frozen["checkCounts"], expected);
    assert_eq!(frozen["checks"], data["checks"]);
    assert_eq!(
        frozen["links"][0],
        json!({"label":"CI","url":"https://example.org/"})
    );
    for key in ["checks", "links"] {
        let mut invalid = data.clone();
        invalid[key]
            .as_array_mut()
            .unwrap()
            .push(data[key][0].clone());
        assert!(validate_figure_json(&invalid.to_string()).is_err());
    }
}

#[test]
fn rejects_invalid_fields() {
    for (key, values) in [
        (
            "repo",
            json!([
                "org",
                "/a",
                "x/",
                "a/b/c",
                "org/a b",
                format!("x/{}", "a".repeat(199))
            ]),
        ),
        ("number", json!([0, -1, 1.5, 9007199254740992_u64])),
        ("state", json!(["approved"])),
        ("review", json!(["merged"])),
        (
            "url",
            json!([
                "http://example.org",
                "https://user@example.org",
                "/42",
                "javascript:void(0)"
            ]),
        ),
        ("commit", json!(["123456", "ABC123G", "a".repeat(65)])),
        ("author", json!(["", "a".repeat(101)])),
        ("head", json!(["", "a".repeat(256)])),
        ("base", json!([false, "a".repeat(256)])),
        ("observedAt", json!([-1, 1.2, "now"])),
        ("unresolved", json!([-1, 1.2, 9007199254740992_u64])),
        (
            "changes",
            json!([{},{"files":1,"additions":2},{"files":1,"additions":-1,"deletions":0},{"files":0,"additions":0,"deletions":0,"commits":0.2}]),
        ),
        (
            "checks",
            json!([null,[{"label":"","state":"passed"}],[{"label":"CI","state":"ok"}]]),
        ),
        ("checkCounts", json!([{}])),
        (
            "links",
            json!([[{"label":"CI","url":"http://example.org"}]]),
        ),
    ] {
        for value in values.as_array().unwrap() {
            let mut data = pr();
            data[key] = value.clone();
            assert!(validate_figure_json(&data.to_string()).is_err(), "{data}");
        }
    }
}

#[test]
fn raw_and_frozen_payloads_have_independent_limits() {
    let mut data = pr();
    let limit = super::super::common::MAX_FIGURE_JSON_BYTES;
    let padded = format!("{data}{}", " ".repeat(limit + 1 - data.to_string().len()));
    assert!(validate_figure_json(&padded).is_err());

    data["checks"] = json!(vec![
        json!({"label":"界".repeat(100),"detail":"界".repeat(200),"state":"passed"});
        64
    ]);
    let link = json!({"label":"Logs","url":format!("https://example.org/{}", "x".repeat(1850))});
    // Reach the raw limit with a valid third link, before checkCounts is added.
    data["links"] = json!([link, link, {"label":"Run","url":"https://example.org/"}]);
    let pad = limit - data.to_string().len();
    data["links"][2]["url"] = json!(format!("https://example.org/{}", "z".repeat(pad)));
    let raw = data.to_string();
    assert_eq!(raw.len(), limit);
    assert!(validate_figure_json(&raw).unwrap_err().contains("65536"));
    data["links"][2]["url"] = json!("https://example.org/");
    freeze(&data);
}

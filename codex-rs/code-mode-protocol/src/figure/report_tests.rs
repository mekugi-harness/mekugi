use crate::figure::figure_help;
use crate::figure::validate_figure_json;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;

fn report(blocks: Value) -> String {
    json!({"type":"report","title":"Results","blocks":blocks}).to_string()
}

#[test]
fn embeds_each_help_example_with_inherited_version_and_frozen_facts() {
    for kind in [
        "bar", "table", "trend", "diagram", "cards", "status", "metrics", "ratings", "steps", "pr",
        "timeline",
    ] {
        let help = figure_help(Some(kind));
        let example = help
            .lines()
            .last()
            .unwrap()
            .strip_prefix("figure(")
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        let mut leaf: Value = serde_json::from_str(example).unwrap();
        leaf["version"] = json!(2);
        let mut expected: Value =
            serde_json::from_str(&validate_figure_json(&leaf.to_string()).unwrap()).unwrap();
        for v in [&mut leaf, &mut expected] {
            v.as_object_mut().unwrap().remove("version");
        }
        let text = json!({"type":"text","text":"<b>**literal**</b>"});
        let frozen = validate_figure_json(&report(json!([text, leaf]))).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&frozen).unwrap(),
            json!({"version":2,"type":"report","title":"Results","blocks":[text,expected]})
        );
    }
}

#[test]
fn bounds_blocks_and_rejects_invalid_children() {
    let leaf = json!({"type":"table","title":"Tests","columns":["Suite"],"rows":[["Unit"]]});
    let mut blocks = vec![leaf.clone(); 8];
    blocks.extend(vec![json!({"type":"heading","text":"More"}); 4]);
    assert!(validate_figure_json(&report(json!(blocks))).is_ok());
    for bad in [
        json!([]),
        json!(vec![leaf.clone(); 9]),
        json!([{"type":"report","title":"Nested","blocks":[leaf]}]),
        json!([{"type":"text","text":"X","version":2}]),
        json!([{"type":"text","text":" "}]),
        json!([{"type":"heading","text":"X","html":true}]),
        json!([{"type":"pr","repo":"a/b","url":"https://example.org","number":1,"state":"open"}]),
    ] {
        assert!(validate_figure_json(&report(bad)).is_err());
    }
}

#[test]
fn checks_raw_and_frozen_bytes_independently() {
    let raw = report(json!([{"type":"text","text":"ok"}]));
    assert!(validate_figure_json(&format!("{raw}{}", " ".repeat(65536))).is_err());
    let raw = report(json!(vec![
        json!({"type":"bar","title":"Size","items":vec![json!({"label":"a".repeat(90),"value":5});64]});
        8
    ]));
    assert!(raw.len() < 65536);
    assert_eq!(
        validate_figure_json(&raw).unwrap_err(),
        "figure.payload exceeds 65536 bytes"
    );
}

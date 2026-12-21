use super::*;
use crate::figure::validate_figure_json;
use pretty_assertions::assert_eq;

fn freeze(data: Value) -> Result<Value, String> {
    let raw = validate_figure_json(&data.to_string())?;
    Ok(serde_json::from_str(&raw).unwrap())
}

#[test]
fn status_freezes_all_counts_and_precedence() {
    let mut items = vec![];
    for state in [
        "passed",
        "skipped",
        "unknown",
        "cancelled",
        "pending",
        "running",
        "blocked",
        "failed",
    ] {
        items.push(json!({"label":"Job","state":state}));
        let result = freeze(json!({"type":"status","title":"CI","items":items})).unwrap();
        assert_eq!(result["aggregate"], state);
        assert_eq!(result["version"], 1);
        assert_eq!(result["counts"]["total"], items.len());
    }
    let data = json!({"type":"status","title":"CI","items":[items[2],items[2]],"links":[{"label":" Logs ","url":"https://EXAMPLE.org"}]});
    let result = freeze(data.clone()).unwrap();
    assert_eq!(
        result["counts"],
        json!({"total":2,"unknown":2,"passed":0,"skipped":0,"cancelled":0,"pending":0,"running":0,"blocked":0,"failed":0})
    );
    assert_eq!(
        result["links"][0],
        json!({"label":"Logs","url":"https://example.org/"})
    );
    for (key, value) in [
        ("counts", json!({})),
        ("aggregate", json!("passed")),
        ("layout", json!("inline")),
        ("items", json!(vec![items[0].clone(); 65])),
        ("meta", json!(vec!["x"; 7])),
        ("links", json!(vec![result["links"][0].clone(); 5])),
    ] {
        let mut invalid = data.clone();
        invalid[key] = value;
        assert!(freeze(invalid).is_err());
    }
}

#[test]
fn typed_cells_upgrade_and_preserve_primitive_tables() {
    let table = |cell: Value| json!({"type":"table","title":"Results","columns":["a","b","c","d"],"rows":[[cell,1,false,null]]});
    assert_eq!(freeze(table(json!("x".repeat(513)))).unwrap()["version"], 1);
    let mut data = table(json!({"kind":"value","value":-3,"better":"lower","delta":true}));
    data["rows"].as_array_mut().unwrap().push(json!([{"kind":"badge","label":"new"},{"kind":"link","label":"CI","url":"https://EXAMPLE.org"},{"kind":"status","state":"blocked"},"界".repeat(512)]));
    let result = freeze(data.clone()).unwrap();
    assert_eq!(result["version"], 1);
    assert_eq!(result["rows"][0][0]["interpretation"], "favorable");
    assert_eq!(result["rows"][1][1]["url"], "https://example.org/");
    data["version"] = json!(2);
    assert!(freeze(data).is_err());
    for cell in [
        json!({"kind":"link","label":"CI","url":"http://example.org"}),
        json!({"kind":"status","state":"ok"}),
        json!({"kind":"badge","label":" "}),
        json!({"kind":"value","value":1,"interpretation":"neutral"}),
    ] {
        let mut invalid = table(cell);
        invalid["version"] = json!(1);
        assert!(freeze(invalid).is_err());
    }
    let mut too_long = table(json!({"kind":"badge","label":"new"}));
    too_long["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!(["界".repeat(513), 1, false, null]));
    assert!(freeze(too_long).is_err());
}

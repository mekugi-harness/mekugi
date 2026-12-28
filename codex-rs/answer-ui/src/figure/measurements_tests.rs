use crate::figure::validate_figure_json;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;

fn freeze(data: Value) -> Result<Value, String> {
    Ok(serde_json::from_str(&validate_figure_json(&data.to_string())?).unwrap())
}

#[test]
fn signs_and_missing_scores() {
    let bar=freeze(json!({"type":"bar","title":"Cost","better":"lower","delta":true,"labels":["A","B","C"],"series":[{"name":"Spend","values":[-6.1,0,1]}]})).unwrap();
    assert_eq!(
        bar["series"][0]["interpretations"],
        json!(["favorable", "neutral", "unfavorable"])
    );
    let ratings=freeze(json!({"type":"ratings","title":"Apps","criteria":["A","B"],"items":[{"label":"One","scores":[null,0]}]})).unwrap();
    assert_eq!(ratings["max"], 5);
    assert_eq!(ratings["items"][0]["scores"], json!([null, 0]));
    let metrics=freeze(json!({"type":"metrics","title":"Usage","items":[{"label":"Cost","value":-6.1,"better":"lower","delta":true}]})).unwrap();
    assert_eq!(metrics["items"][0]["interpretation"], "favorable");
}

#[test]
fn rejects_inconsistent_measurements() {
    for data in [
        json!({"type":"metrics","items":[{"label":"A","value":1,"meter":{"max":2}},{"label":"B","value":1,"meter":{"max":3}}]}),
        json!({"type":"metrics","items":[{"label":"A","value":-1,"meter":{"max":2}}]}),
        json!({"type":"bar","labels":["A"],"series":[{"name":"B","values":[1]}],"items":[]}),
        json!({"type":"bar","labels":["A"],"series":[{"name":"B","values":[1,2]}]}),
        json!({"type":"ratings","criteria":["A"],"items":[{"label":"B","scores":[6]}]}),
        json!({"type":"ratings","criteria":["A"],"items":[{"label":"B","scores":[]}]}),
    ] {
        let mut bad = data;
        bad["title"] = "Test".into();
        assert!(freeze(bad).is_err());
    }
}

#[test]
fn grouped_size_and_byte_limits() {
    let series = json!({"name":"Model","values":vec![1;32]});
    let mut bar =
        json!({"type":"bar","title":"Disk","labels":vec!["A";32],"series":vec![series.clone();4]});
    assert!(freeze(bar.clone()).is_ok());
    bar["series"].as_array_mut().unwrap().push(series);
    assert!(freeze(bar).is_err());

    let item = json!({"label":"🟢".repeat(100),"value":1,"display":"広".repeat(100)});
    let mut spec = json!({"type":"bar","title":"Disk","items":vec![item;64]});
    let raw = spec.to_string();
    assert!(validate_figure_json(&format!("{raw}{}", " ".repeat(65537 - raw.len()))).is_err());
    spec["sources"]=json!((0..8).map(|i|json!({"label":"Source","url":format!("https://example.org/{i}/{}","a".repeat(2000))})).collect::<Vec<_>>());
    spec["note"] = json!("広".repeat(500));
    let raw = spec.to_string();
    assert!(raw.len() < 65536);
    assert_eq!(
        validate_figure_json(&raw).unwrap_err(),
        "figure.payload exceeds 65536 bytes"
    );
}

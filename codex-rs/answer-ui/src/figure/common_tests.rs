use super::common::*;
use super::validate_figure_json;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
#[test]
fn lowest_version_and_source_admission() {
    let mut bar = json!({"title":"Time","type":"bar","items":[{"label":"CI","value":0}]});
    let freeze = |v: &Value| {
        validate_figure_json(&v.to_string()).map(|s| serde_json::from_str::<Value>(&s).unwrap())
    };
    assert_eq!(freeze(&bar).unwrap()["version"], 1);
    bar["version"] = 1.into();
    assert_eq!(freeze(&bar).unwrap()["version"], 1);
    bar["version"] = 2.into();
    assert!(freeze(&bar).is_err());
    bar.as_object_mut().unwrap().remove("version");
    let source = json!({"label":" CI ","url":"https://EXAMPLE.com:443/a/../?q=x#y"});
    bar["sources"] = json!([source,{"label":"Other","url":"https://example.com/?q=x#y"}]);
    let frozen = freeze(&bar).unwrap();
    assert_eq!(frozen["version"], 1);
    assert_eq!(
        frozen["sources"],
        json!([{"label":"CI","url":"https://example.com/?q=x#y"}])
    );
    bar["version"] = 2.into();
    assert!(freeze(&bar).is_err());
    bar["version"] = 1.into();
    bar["sources"] = json!(vec![source.clone(); 9]);
    assert!(freeze(&bar).is_err());
    for url in [
        "https://user@example.com",
        "https://@example.com",
        "http://example.com",
        "data:,x",
        "/relative",
        "https://",
        "https://a/\nb",
        &format!("https://a/{}", "界".repeat(300)),
    ] {
        bar["sources"] = json!([{"label":"CI","url":url}]);
        assert!(freeze(&bar).is_err());
    }
    bar["sources"] = json!([source]);
    for field in ["interpretation", "counts", "checkCounts"] {
        let mut bad = bar.clone();
        bad["items"][0][field] = json!(0);
        assert!(freeze(&bad).is_err());
    }
    let mut table = json!({"type":"table","title":"Data","columns":["a"],"rows":[[""]]});
    let padding = MAX_FIGURE_JSON_BYTES - table.to_string().len();
    table["rows"][0][0] = "x".repeat(padding).into();
    assert_eq!(table.to_string().len(), MAX_FIGURE_JSON_BYTES);
    assert!(freeze(&table).is_err());
}
#[test]
fn native_facts_preserve_neutral_and_nonpassing_states() {
    use Interpretation::*;
    for (v, delta, better, expected) in [
        (1., true, Better::Higher, Favorable),
        (-1., true, Better::Higher, Unfavorable),
        (1., true, Better::Lower, Unfavorable),
        (-1., true, Better::Lower, Favorable),
        (0., true, Better::Lower, Neutral),
        (1., false, Better::Higher, Neutral),
        (1., true, Better::Neutral, Neutral),
    ] {
        assert_eq!(interpretation(v, delta, better), expected);
    }
    let counts: Counts = [State::Passed, State::Skipped, State::Cancelled]
        .into_iter()
        .collect();
    assert_eq!(
        json!(counts),
        json!({"total":3,"passed":1,"failed":0,"running":0,"pending":0,"blocked":0,"skipped":1,"cancelled":1,"unknown":0})
    );
    assert_eq!(json!(counts.aggregate()), "cancelled");
    assert_eq!(json!(Counts::default().aggregate()), "unknown");
}

#[test]
fn measurement_freezes_native_interpretation() {
    let m: Measurement =
        serde_json::from_value(json!({"value":-3,"better":"lower","delta":true})).unwrap();
    let frozen = json!(m.freeze());
    assert_eq!(
        frozen,
        json!({"value":-3.0,"better":"lower","delta":true,"interpretation":"favorable"})
    );
    assert!(serde_json::from_value::<Measurement>(frozen).is_err());
}

#[test]
fn disabled_types_and_nested_facts_are_not_authorable() {
    for family in super::FAMILIES.iter().filter(|f| f.normalize.is_none()) {
        assert!(family.pages.is_empty());
        for kind in family.types {
            if matches!(*kind, "table" | "bar" | "trend" | "diagram") {
                continue;
            }
            assert!(super::discovery::page(kind).is_none());
            assert!(
                validate_figure_json(&json!({"type":kind,"version":1,"title":"Test"}).to_string())
                    .is_err()
            );
        }
    }
    let mut v = json!(1);
    for _ in 0..8 {
        v = json!([v]);
    }
    assert!(validate_tree(&v, 0).is_ok());
    assert!(validate_tree(&json!([v]), 0).is_err());
    for blocks in [
        json!([{"type":"report"}]),
        json!([{"type":"bar","version":1}]),
        json!(vec![json!({"type":"text"}); 13]),
        json!(vec![json!({"type":"bar"}); 9]),
    ] {
        assert!(validate_tree(&json!({"blocks":blocks}), 0).is_err());
    }
}

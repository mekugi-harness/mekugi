use crate::figure::validate_figure_json;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;

fn workflow() -> Value {
    json!({"type":"diagram","title":"Flow","nodes":[{"id":"a","label":"Input"},{"id":"b","label":"Output"}],"edges":[{"from":"a","to":"b"}]})
}

fn freeze(data: &Value) -> Value {
    serde_json::from_str(&validate_figure_json(&data.to_string()).unwrap()).unwrap()
}

#[test]
fn lowest_compatible_version_and_parallel_edges() {
    let mut data = workflow();
    assert_eq!(freeze(&data)["version"], 1);
    data["version"] = json!(2);
    assert_eq!(freeze(&data), data);
    data.as_object_mut().unwrap().remove("version");
    data["edges"][0]["style"] = json!("solid");
    data["edges"][0]["label"] = json!("Ready");
    data["edges"]
        .as_array_mut()
        .unwrap()
        .push(json!({"from":"a","to":"b","style":"dashed"}));
    assert_eq!(freeze(&data)["version"], 2);
    data["version"] = json!(2);
    for direction in ["auto", "down", "right"] {
        data["direction"] = json!(direction);
        for role in ["normal", "decision", "outcome"] {
            data["nodes"][0]["role"] = json!(role);
            for tone in ["neutral", "accent", "positive", "warning", "negative"] {
                data["nodes"][1]["tone"] = json!(tone);
                assert_eq!(freeze(&data), data);
            }
        }
    }
}

#[test]
fn invalid_options_and_topology_are_rejected() {
    for (path, key, value) in [
        ("", "direction", json!("left")),
        ("/nodes/0", "role", json!("start")),
        ("/nodes/0", "tone", Value::Null),
        ("/nodes/0", "id", json!("b")),
        ("/edges/0", "style", json!("dotted")),
        ("/edges/0", "from", json!("b")),
        ("/edges/0", "to", json!("missing")),
        ("/edges/0", "extra", json!(true)),
    ] {
        let mut data = workflow();
        data["version"] = json!(2);
        data.pointer_mut(path).unwrap()[key] = value;
        assert!(validate_figure_json(&data.to_string()).is_err(), "{data}");
    }
    let mut data = workflow();
    data["direction"] = json!("down");
    data["version"] = json!(1);
    assert!(validate_figure_json(&data.to_string()).is_err());
    data["version"] = json!(2);
    data["edges"]
        .as_array_mut()
        .unwrap()
        .push(json!({"from":"b","to":"a"}));
    assert!(validate_figure_json(&data.to_string()).is_err());
}

#[test]
fn graph_size_limits() {
    let mut data = workflow();
    data["version"] = json!(2);
    data["edges"] = json!(vec![data["edges"][0].clone(); 48]);
    for i in 2..24 {
        data["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":i.to_string(),"label":"N"}));
    }
    assert_eq!(freeze(&data), data);
    for (field, extra) in [
        ("nodes", json!({"id":"last","label":"Last"})),
        ("edges", data["edges"][0].clone()),
    ] {
        let mut oversized = data.clone();
        oversized[field].as_array_mut().unwrap().push(extra);
        assert!(validate_figure_json(&oversized.to_string()).is_err());
    }
}

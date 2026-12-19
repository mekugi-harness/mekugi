use crate::figure::validate_figure_json;
use serde_json::Value;
use serde_json::json;

fn schedule() -> Value {
    json!({
        "type":"timeline","title":"Build",
        "axis":{"label":"Clock","min":0,"max":128},
        "lanes":[
            {"label":"A","spans":[{"start":0,"end":2},{"start":2,"end":128,"state":"blocked"}]},
            {"label":"B","spans":[{"start":1,"end":4}]}
        ],
        "markers":[{"at":0,"label":"Start"},{"at":128,"label":"Ship","tone":"success"}]
    })
}

fn freeze(v: &Value) -> Result<String, String> {
    validate_figure_json(&v.to_string())
}

#[test]
fn rejects_positional_arrays() {
    for (path, array) in [
        ("/axis", json!(["number", "Clock", 0, 128])),
        ("/lanes/1", json!(["B", [{"start":1,"end":3}]])),
        ("/lanes/1/spans/0", json!([1, 3])),
        ("/markers/1", json!([128, "Ship", "success"])),
    ] {
        let mut data = schedule();
        *data.pointer_mut(path).unwrap() = array;
        assert!(
            freeze(&data).is_err(),
            "accepted positional array at {path}"
        );
    }
}

#[test]
fn concurrent_and_touching() {
    let mut v = schedule();
    v["axis"]["unit"] = json!("epoch_seconds");
    let frozen = freeze(&v).unwrap();
    v["version"] = json!(2);
    v["axis"]["kind"] = json!("number");
    assert_eq!(serde_json::from_str::<Value>(&frozen).unwrap(), v);
    v["axis"]["kind"] = json!("epoch_seconds");
    assert!(freeze(&v).is_err());
    v["axis"].as_object_mut().unwrap().remove("unit");
    assert_eq!(
        serde_json::from_str::<Value>(&freeze(&v).unwrap()).unwrap(),
        v
    );
    for path in [
        "/axis/min",
        "/axis/max",
        "/markers/0/at",
        "/lanes/1/spans/0/start",
        "/lanes/1/spans/0/end",
    ] {
        for n in [-1., 0.5, 3.5, 128.5] {
            let mut bad = v.clone();
            *bad.pointer_mut(path).unwrap() = json!(n);
            assert!(freeze(&bad).is_err());
        }
    }
}

#[test]
fn malformed() {
    for (path, value) in [
        ("/axis/min", json!(128)),
        ("/axis/max", json!(-1)),
        ("/axis/kind", json!("date")),
        ("/markers/0/at", json!(-1)),
        ("/markers/1/at", json!(129)),
        ("/markers/1/tone", json!("bad")),
        ("/lanes/0/spans/0/start", json!(-1)),
        ("/lanes/0/spans/1/end", json!(129)),
        ("/lanes/0/spans/1/start", json!(1)),
        ("/lanes/0/spans/1/start", json!(128)),
        ("/lanes/0/spans/1/state", json!("bad")),
        ("/lanes", Value::Null),
    ] {
        let mut v = schedule();
        v["axis"]["kind"] = json!("number");
        *v.pointer_mut(path).unwrap() = value;
        assert!(freeze(&v).is_err(), "{path}");
    }
    let mut v = schedule();
    v["lanes"][0]["spans"].as_array_mut().unwrap().reverse();
    assert!(freeze(&v).is_err());
}

#[test]
fn count_limits() {
    let mut v = schedule();
    v["lanes"] = json!(vec![v["lanes"][0].clone(); 16]);
    v["markers"] = json!(vec![v["markers"][0].clone(); 16]);
    assert!(freeze(&v).is_ok());
    for field in ["lanes", "markers"] {
        let mut bad = v.clone();
        bad[field].as_array_mut().unwrap().push(v[field][0].clone());
        assert!(freeze(&bad).is_err());
    }
    v["lanes"][0]["spans"] = Value::Array((0..98).map(|n| json!({"start":n,"end":n+1})).collect());
    assert!(freeze(&v).is_ok());
    v["lanes"][0]["spans"]
        .as_array_mut()
        .unwrap()
        .push(json!({"start":98,"end":99}));
    assert!(freeze(&v).is_err());
}

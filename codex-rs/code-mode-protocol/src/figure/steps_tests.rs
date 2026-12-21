use crate::figure::validate_figure_json;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;

fn replay(items: Value) -> Result<Value, String> {
    let data = json!({"type":"steps","title":"Build","items":items,"unit":"runs","note":"Local"});
    let frozen = validate_figure_json(&data.to_string())?;
    assert_eq!(validate_figure_json(&frozen)?, frozen);
    Ok(serde_json::from_str(&frozen).unwrap())
}

#[test]
fn preserves_order_and_literals() {
    let items = json!([
        {"title":"Start","text":"Inspect","tone":"info"},
        {"title":"Try","code":"  echo\t\"雪\" '🌐'\r\n\n","diagnostic":"\t'錯' \"!\"\n","text":"Check","tone":"error"},
        {"title":"Retry","code":"true","tone":"neutral"},
        {"title":"Review","text":"Wait","tone":"warning"},
        {"title":"Done","text":"OK","tone":"success"}
    ]);
    assert_eq!(
        replay(items.clone()).unwrap(),
        json!({"type":"steps","version":1,"title":"Build","unit":"runs","note":"Local","items":items})
    );
}

#[test]
fn limits_count_scalars() {
    let item = json!({"title":"Test","code":"界".repeat(2048),"diagnostic":"🦀".repeat(500)});
    assert!(replay(json!([item])).is_ok());
    for key in ["code", "diagnostic"] {
        let mut long = item.clone();
        long[key] = json!(format!("{}a", item[key].as_str().unwrap()));
        assert!(replay(json!([long])).is_err());
    }
    let short = json!({"title":"Read","text":"Go"});
    assert!(replay(json!(vec![short.clone(); 16])).is_ok());
    assert!(replay(json!(vec![short; 17])).is_err());
}

#[test]
fn rejects_invalid_stages() {
    assert!(replay(json!([])).is_err());
    for item in [
        json!({"title":"X","diagnostic":"oops"}),
        json!({"title":"X","code":" \n"}),
        json!({"title":"X","text":null}),
        json!({"title":"X","text":"OK","tone":"pink"}),
        json!({"title":"X","code":"true","run":true}),
        json!({"title":" ","text":"OK"}),
        json!({"code":"false"}),
    ] {
        assert!(replay(json!([item])).is_err(), "{item}");
    }
}

//! Frame-dependent data. Compile derived facts to the same bounded expression
//! language as author calculations. Neither renderer decides which change is
//! favorable or which state takes priority.

use super::super::expressions::dynamic;
use super::super::expressions::op;
use crate::figure_contract::Better;
use crate::figure_contract::Link;
use crate::figure_contract::interpretation;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

pub(super) fn axis(props: &mut Map<String, Value>) -> Result<(), String> {
    let mut axis = Map::new();
    for name in ["label", "kind", "unit", "min", "max"] {
        if let Some(value) = props.remove(name) {
            axis.insert(name.into(), value);
        }
    }
    axis.entry("label").or_insert_with(|| "Time".into());
    axis.entry("kind").or_insert_with(|| "number".into());
    if !axis.contains_key("min") || !axis.contains_key("max") {
        let bounds = "Set Timeline min and max for a computed range";
        let mut starts = Vec::new();
        let mut ends = Vec::new();
        if axis["kind"] == "number" {
            starts.push(0.into());
        }
        let lanes = props.get("lanes").and_then(Value::as_array).ok_or(bounds)?;
        for lane in lanes {
            for span in lane["spans"].as_array().ok_or(bounds)? {
                starts.push(span["start"].clone());
                ends.push(span["end"].clone());
            }
        }
        if let Some(markers) = props.get("markers") {
            for marker in markers.as_array().ok_or(bounds)? {
                starts.push(marker["at"].clone());
                ends.push(marker["at"].clone());
            }
        }
        for (name, values) in [("min", starts), ("max", ends)] {
            if !axis.contains_key(name) {
                axis.insert(name.into(), extent(name, values).ok_or(bounds)?);
            }
        }
    }
    props.insert("axis".into(), Value::Object(axis));
    Ok(())
}

// Fold literal endpoints, and balance comparisons of local expressions so
// even a 128-span lane stays within the expression depth budget.
fn extent(name: &str, mut values: Vec<Value>) -> Option<Value> {
    while values.len() > 1 {
        let mut iter = values.into_iter();
        values = Vec::new();
        while let Some(left) = iter.next() {
            let Some(right) = iter.next() else {
                values.push(left);
                break;
            };
            let value = match (left.as_f64(), right.as_f64()) {
                (Some(a), Some(b)) if (a < b) == (name == "min") => left,
                (Some(_), Some(_)) => right,
                _ => op(name, vec![left, right]),
            };
            values.push(value);
        }
    }
    values.pop()
}

pub(super) fn prepare(data: &mut Value, kind: &str) -> Result<(), String> {
    data["version"] = 1.into();
    for key in ["sources", "links"] {
        if let Some(links) = data.get_mut(key) {
            *links = crate::figure_contract::sources(links.take())?;
        }
    }
    let require = |key: &str| {
        if data.get(key).is_none() {
            Err(format!("Missing {key}"))
        } else {
            Ok(())
        }
    };
    match kind {
        "timeline" => require("lanes")?,
        "diagram" => require("nodes")?,
        "steps" | "ratings" | "status" => require("items")?,
        "trend" => {
            require("labels")?;
            require("series")?;
        }
        "metrics" | "bar" => measures(data)?,
        "pr" => {
            data["url"] = Link {
                label: "PR".into(),
                url: data["url"].as_str().ok_or("Expected a static URL")?.into(),
            }
            .canonical()?
            .url
            .into();
            if let Some(commit) = data["commit"].as_str() {
                data["commit"] = commit.to_ascii_lowercase().into();
            }
        }
        "cards" => return Err("Use data.map(row => <Card>...</Card>) for reactive cards".into()),
        "table" => return Err("Use Table data for reactive rows".into()),
        _ => return Err(super::super::SYNTAX.into()),
    }
    // The frame tallies the resolved checks once in this priority order.
    // A filter per state would repeat the work and capture the outer row in
    // mapped cards. Keep the order out of the authored and frozen v1 fields.
    if kind == "status" || data.get("checks").is_some() {
        data["checkOrder"] = json!(crate::figure_contract::State::PRIORITY);
    }
    Ok(())
}

fn measures(data: &mut Value) -> Result<(), String> {
    let delta = data.get("delta").cloned().unwrap_or(false.into());
    let better = data.get("better").cloned().unwrap_or("neutral".into());
    let grouped = data.get("series").is_some();
    if grouped && (data.get("items").is_some() || data.get("labels").is_none()) {
        return Err("Use labels with Series, or individual Bar children".into());
    }
    let items = data[if grouped { "series" } else { "items" }]
        .as_array_mut()
        .ok_or("Use Metric, Bar or Series children with reactive values")?;
    for item in items {
        if !item.is_object()
            || item.get("interpretation").is_some()
            || item.get("interpretations").is_some()
        {
            return Err("Expected measurement fields".into());
        }
        let delta = item
            .get("delta")
            .unwrap_or(&delta)
            .as_bool()
            .ok_or("Expected a boolean delta")?;
        let better: Better = serde_json::from_value(item.get("better").unwrap_or(&better).clone())
            .map_err(|_| "Expected higher, lower or neutral")?;
        let fact = |value: &Value| {
            let classify = |n| json!(interpretation(n, delta, better));
            if let Some(n) = value.as_f64() {
                return classify(n);
            }
            if !delta || matches!(better, Better::Neutral) {
                return classify(0.);
            }
            let positive = op(">", vec![value.clone(), 0.into()]);
            let sign = op("?:", vec![positive, classify(1.), classify(-1.)]);
            op("?:", vec![value.clone(), sign, classify(0.)])
        };
        if !grouped {
            item["interpretation"] = fact(&item["value"]);
        } else if let Some(values) = item["values"].as_array() {
            item["interpretations"] = Value::Array(values.iter().map(fact).collect());
        } else if dynamic(&item["values"]) {
            let values = item["values"].clone();
            item["interpretations"] =
                op("map", vec![values, "#n".into(), fact(&json!({"ref":"#n"}))]);
        } else {
            return Err("Series requires values".into());
        }
    }
    Ok(())
}

use super::Family;
use super::INVALID;
use super::common;
use super::common::Better;
use super::common::MAX_LABEL_CHARS;
use serde_json::Value;
use serde_json::json;

pub(super) const FAMILY: Family = Family {
    types: &["bar", "trend", "metrics", "ratings"],
    pages: &[
        (
            "metrics",
            r#"metrics Compare headline numbers
Required title, items of {label,value}
Optional layout auto|strip|cards, unit, note, sources, better and delta defaults. Items accept detail, unit, display, better higher|lower|neutral, delta boolean and meter {min,max} with min default 0. Use one numeric unit and domain for comparable meters.
Limits 1-12 items, finite values inside meter range
figure({"type":"metrics","title":"Changes","items":[{"label":"Cost","value":-6.1,"unit":"%","better":"lower","delta":true}]})"#,
        ),
        (
            "bar",
            r#"bar Compare signed or grouped values
Required title and either items of {label,value} or labels and series of {name,values}
Optional unit, note, sources, better higher|lower|neutral, delta boolean. Items and series accept better, delta and display (parallel strings for series). Use one numeric unit, display for conversions.
Limits 1-64 items or 1-32 labels and 1-6 series, one finite number per label, 128 total
figure({"type":"bar","title":"Sizes","unit":"MB","labels":["Small","Large"],"series":[{"name":"Disk","values":[500,1200],"display":["500 MB","1.2 GB"]}]})"#,
        ),
        (
            "ratings",
            r#"ratings Score by criterion
Required title, criteria strings and items of {label,scores} in criteria order
Optional max (default 5), unit, note, sources
Limits 1-10 criteria, 1-24 items, integer max 2-10, scores null for missing or integers 0 through max
figure({"type":"ratings","title":"Apps","criteria":["Speed","Cost"],"items":[{"label":"Editor","scores":[4,null]}]})"#,
        ),
    ],
    normalize: Some(normalize),
};

fn require(ok: bool) -> Result<(), String> {
    if ok { Ok(()) } else { Err(INVALID.into()) }
}

fn fields(v: &Value, allowed: &str) -> Result<(), String> {
    require(v.as_object().is_some_and(|o| {
        o.keys()
            .all(|key| allowed.split_whitespace().any(|k| k == key))
    }))
}

fn label(v: &Value) -> Result<(), String> {
    common::check_text("label", v.as_str().ok_or(INVALID)?, MAX_LABEL_CHARS, true)
}

fn labels(v: &Value, max: usize) -> Result<usize, String> {
    let a = v.as_array().ok_or(INVALID)?;
    require((1..=max).contains(&a.len()))?;
    a.iter().try_for_each(label)?;
    Ok(a.len())
}

fn presentation(v: &Value, defaults: (Better, bool)) -> Result<(Better, bool), String> {
    let better = v
        .get("better")
        .map(|b| serde_json::from_value(b.clone()))
        .transpose()
        .map_err(|_| INVALID)?
        .unwrap_or(defaults.0);
    let delta = v
        .get("delta")
        .map(|d| d.as_bool().ok_or(INVALID))
        .transpose()?
        .unwrap_or(defaults.1);
    Ok((better, delta))
}

fn normalize(mut data: Value) -> Result<Value, String> {
    if data["type"] == "trend" {
        return serde_json::to_value(super::legacy::normalize(data)?).map_err(|_| INVALID.into());
    }
    require(
        data["title"].as_str().is_some_and(|s| !s.trim().is_empty())
            && ["unit", "note"]
                .iter()
                .all(|k| data.get(k).is_none_or(Value::is_string)),
    )?;
    let defaults = presentation(&data, (Better::Neutral, false))?;
    match data["type"].as_str() {
        Some("ratings") => {
            fields(&data, "type version title unit note criteria max items")?;
            let n = labels(&data["criteria"], 10)?;
            let max = data
                .get("max")
                .map_or(Some(5), Value::as_u64)
                .ok_or(INVALID)?;
            require((2..=10).contains(&max))?;
            data["max"] = max.into();
            let items = data["items"].as_array().ok_or(INVALID)?;
            require((1..=24).contains(&items.len()))?;
            for item in items {
                fields(item, "label scores")?;
                label(&item["label"])?;
                let scores = item["scores"].as_array().ok_or(INVALID)?;
                require(
                    scores.len() == n
                        && scores
                            .iter()
                            .all(|s| s.is_null() || s.as_u64().is_some_and(|i| i <= max)),
                )?;
            }
        }
        Some("bar") if data.get("items").is_none() => {
            fields(
                &data,
                "type version title unit note labels series better delta",
            )?;
            let n = labels(&data["labels"], 32)?;
            let series = data["series"].as_array_mut().ok_or(INVALID)?;
            require((1..=6).contains(&series.len()) && series.len() * n <= 128)?;
            for s in series {
                fields(s, "name values display better delta")?;
                label(&s["name"])?;
                let (better, delta) = presentation(s, defaults)?;
                if let Some(display) = s.get("display") {
                    require(labels(display, n)? == n)?;
                }
                let values = s["values"].as_array().ok_or(INVALID)?;
                require(values.len() == n)?;
                let facts = values
                    .iter()
                    .map(|v| {
                        Ok(common::interpretation(
                            v.as_f64().ok_or(INVALID)?,
                            delta,
                            better,
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                s["interpretations"] = json!(facts);
            }
        }
        Some("bar" | "metrics") => {
            let metrics = data["type"] == "metrics";
            if metrics {
                fields(
                    &data,
                    "type version title unit note layout items better delta",
                )?;
                require(
                    data.get("layout")
                        .is_none_or(|v| matches!(v.as_str(), Some("auto" | "strip" | "cards"))),
                )?;
            } else {
                fields(&data, "type version title unit note items better delta")?;
            }
            let unit = data["unit"].clone();
            let items = data["items"].as_array_mut().ok_or(INVALID)?;
            require((1..=if metrics { 12 } else { 64 }).contains(&items.len()))?;
            let mut bar_unit = unit.as_str();
            let mut domains = std::collections::HashMap::new();
            for item in items {
                fields(
                    item,
                    if metrics {
                        "label value unit display detail better delta meter"
                    } else {
                        "label value unit display better delta"
                    },
                )?;
                label(&item["label"])?;
                require(
                    ["unit", "detail"]
                        .iter()
                        .all(|k| item.get(k).is_none_or(Value::is_string)),
                )?;
                if let Some(d) = item.get("display") {
                    label(d)?;
                }
                let value = item["value"].as_f64().ok_or(INVALID)?;
                let (better, delta) = presentation(item, defaults)?;
                item["interpretation"] = json!(common::interpretation(value, delta, better));
                let key = item
                    .get("unit")
                    .unwrap_or(&unit)
                    .as_str()
                    .unwrap_or_default();
                if !metrics {
                    require(*bar_unit.get_or_insert(key) == key)?;
                }
                if let Some(m) = item.get("meter") {
                    fields(m, "min max")?;
                    let min = m
                        .get("min")
                        .map_or(Some(0.), Value::as_f64)
                        .ok_or(INVALID)?;
                    let max = m["max"].as_f64().ok_or(INVALID)?;
                    require(min < max && (min..=max).contains(&value))?;
                    require(
                        domains
                            .insert(key, (min, max))
                            .is_none_or(|old| old == (min, max)),
                    )?;
                }
            }
        }
        _ => return Err(INVALID.into()),
    }
    Ok(data)
}

#[cfg(test)]
#[path = "measurements_tests.rs"]
mod tests;

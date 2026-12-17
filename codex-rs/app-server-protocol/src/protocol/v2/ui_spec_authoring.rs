//! Admission of model-authored read-only transcript visuals. Retained edit
//! previews intentionally keep their independent compatibility behavior.
use std::collections::BTreeSet;

use serde::Deserialize;

use super::{UiResponseElement, UiSpec};

const MAX_BYTES: usize = 24 << 10;
const MAX_NODES: usize = 64;
const MAX_VISITS: usize = 128;
const MAX_DEPTH: usize = 8;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BarChart {
    title: String,
    rows: Vec<Bar>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bar {
    label: String,
    value: f64,
}

pub fn admit(json: &str) -> Result<UiSpec, String> {
    if json.len() > MAX_BYTES {
        return Err("Visualization exceeds 24 KiB.".into());
    }
    let mut spec: UiSpec =
        serde_json::from_str(json).map_err(|err| format!("Invalid visualization: {err}"))?;
    if spec.version != 1 {
        return Err("Visualization requires version 1.".into());
    }
    if spec.state.is_some() || spec.elements.len() > MAX_NODES {
        return Err("Visualization must be stateless and have at most 64 elements.".into());
    }
    if spec
        .elements
        .keys()
        .any(|key| key.is_empty() || key.len() > 64 || key.chars().any(char::is_control))
    {
        return Err("Visualization element keys must have 1–64 bytes.".into());
    }
    for (key, element) in &spec.elements {
        if let UiResponseElement::Extension(extension) = element {
            if extension.kind != "BarChart" {
                return Err(format!(
                    "Unsupported visualization element: {}.",
                    extension.kind
                ));
            }
            if key != &spec.root || extension.children.as_ref().is_some_and(|c| !c.is_empty()) {
                return Err("BarChart must be the root and cannot have children.".into());
            }
            let chart: BarChart = serde_json::from_value(serde_json::json!(&extension.props))
                .map_err(|_| "BarChart requires title and rows of label and value.")?;
            if !label(&chart.title, 80)
                || !(1..=12).contains(&chart.rows.len())
                || chart
                    .rows
                    .iter()
                    .any(|row| !label(&row.label, 60) || !(0.0..=1e12).contains(&row.value))
            {
                return Err("BarChart needs a title and 1–12 labeled, nonnegative values.".into());
            }
            // A chart's terminal/older-client summary comes from the same data.
            let rows = chart
                .rows
                .iter()
                .map(|row| format!("{}: {}", row.label, row.value))
                .collect::<Vec<_>>()
                .join(", ");
            spec.fallback_text = Some(format!("{} · {rows}", chart.title));
        }
    }
    if spec
        .fallback_text
        .as_deref()
        .is_none_or(|s| !label(s, 1024))
    {
        return Err("Visualization requires readable fallbackText (up to 1024 bytes).".into());
    }
    let mut path = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut visits = 0;
    walk(&spec, &spec.root, &mut path, &mut seen, &mut visits)?;
    if seen.len() != spec.elements.len() {
        return Err("Visualization contains elements unreachable from root.".into());
    }
    Ok(spec)
}

fn label(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn walk<'a>(
    spec: &'a UiSpec,
    key: &'a str,
    path: &mut BTreeSet<&'a str>,
    seen: &mut BTreeSet<&'a str>,
    visits: &mut usize,
) -> Result<(), String> {
    *visits += 1;
    if *visits > MAX_VISITS || path.len() >= MAX_DEPTH || !path.insert(key) {
        return Err("Visualization graph is cyclic, too deep, or has too many references.".into());
    }
    let element = spec
        .elements
        .get(key)
        .ok_or("Visualization has a missing element reference.")?;
    seen.insert(key);
    for child in element.children().into_iter().flatten() {
        walk(spec, child, path, seen, visits)?;
    }
    path.remove(key);
    Ok(())
}

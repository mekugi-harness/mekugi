//! Admission of model-authored read-only transcript visuals. Retained edit
//! previews intentionally keep their independent compatibility behavior.
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use serde::Deserialize;

use super::{UiResponseElement, UiSpec};

const MAX_BYTES: usize = 24 << 10;
const MAX_NODES: usize = 64;
const MAX_VISITS: usize = 128;
const MAX_DEPTH: usize = 8;
const MAX_FALLBACK_BYTES: usize = 1024;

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LineChart {
    title: String,
    x_label: Option<String>,
    unit: Option<String>,
    labels: Vec<String>,
    series: Vec<LineSeries>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LineSeries {
    label: String,
    values: Vec<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FlowDiagram {
    title: String,
    layers: Vec<Vec<FlowNode>>,
    links: Vec<FlowLink>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FlowNode {
    id: String,
    label: String,
    detail: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FlowLink {
    from: String,
    to: String,
    label: Option<String>,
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
            let kind = extension.kind.as_str();
            if !matches!(kind, "BarChart" | "LineChart" | "FlowDiagram") {
                return Err(format!("Unsupported visualization element: {kind}."));
            }
            if key != &spec.root || extension.children.as_ref().is_some_and(|c| !c.is_empty()) {
                return Err(format!("{kind} must be the root and cannot have children."));
            }
            let props = serde_json::json!(&extension.props);
            match kind {
                "BarChart" => spec.fallback_text = Some(bar_summary(props)?),
                "LineChart" => {
                    let fallback = line_summary(props)?;
                    spec.fallback_text.get_or_insert(fallback);
                }
                "FlowDiagram" => {
                    let fallback = flow_summary(props)?;
                    spec.fallback_text.get_or_insert(fallback);
                }
                _ => unreachable!("known visualization extension"),
            }
        }
    }
    if spec
        .fallback_text
        .as_deref()
        .is_none_or(|s| !label(s, MAX_FALLBACK_BYTES))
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

fn bar_summary(props: serde_json::Value) -> Result<String, String> {
    let chart: BarChart = serde_json::from_value(props)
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
    let rows = chart
        .rows
        .iter()
        .map(|row| format!("{}: {}", row.label, row.value))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!("{} · {rows}", chart.title))
}

fn line_summary(props: serde_json::Value) -> Result<String, String> {
    let chart: LineChart = serde_json::from_value(props)
        .map_err(|_| "LineChart requires title, labels and series of label and values.")?;
    if !label(&chart.title, 80)
        || !chart.x_label.as_deref().is_none_or(|s| label(s, 44))
        || !chart.unit.as_deref().is_none_or(|s| label(s, 24))
        || !(2..=24).contains(&chart.labels.len())
        || chart.labels.iter().any(|s| !label(s, 32))
        || !(1..=3).contains(&chart.series.len())
        || chart.series.iter().any(|series| {
            !label(&series.label, 48)
                || series.values.len() != chart.labels.len()
                || series.values.iter().any(|v| !(-1e12..=1e12).contains(v))
        })
        || chart
            .series
            .iter()
            .map(|s| &s.label)
            .collect::<BTreeSet<_>>()
            .len()
            != chart.series.len()
    {
        return Err(
            "LineChart needs 2–24 labels and 1–3 distinctly named series with matching, bounded values.".into(),
        );
    }
    let mut end = chart.series.iter().map(|series| {
        format!(
            "{}: {}{}",
            series.label,
            series.values[chart.labels.len() - 1],
            chart
                .unit
                .as_deref()
                .map_or(String::new(), |unit| format!(" {unit}"))
        )
    });
    let last = &chart.labels[chart.labels.len() - 1];
    Ok(format!(
        "{last} — {}",
        end.by_ref().collect::<Vec<_>>().join(", ")
    ))
}

fn flow_summary(props: serde_json::Value) -> Result<String, String> {
    let diagram: FlowDiagram = serde_json::from_value(props)
        .map_err(|_| "FlowDiagram requires a title, layers of nodes, and links.")?;
    if !label(&diagram.title, 80)
        || !(2..=6).contains(&diagram.layers.len())
        || diagram
            .layers
            .iter()
            .any(|layer| !(1..=3).contains(&layer.len()))
        || diagram.layers.iter().map(Vec::len).sum::<usize>() > 12
        || !(1..=24).contains(&diagram.links.len())
    {
        return Err("FlowDiagram needs 2–6 layers, up to 12 nodes and 1–24 links.".into());
    }
    let mut nodes = BTreeMap::new();
    for (index, layer) in diagram.layers.iter().enumerate() {
        for node in layer {
            if !label(&node.id, 32)
                || !node
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                || !label(&node.label, 64)
                || !node.detail.as_deref().is_none_or(|s| label(s, 120))
                || nodes.insert(&node.id, (index, &node.label)).is_some()
            {
                return Err("FlowDiagram needs uniquely identified, labeled nodes.".into());
            }
        }
    }
    let mut links = BTreeSet::new();
    let mut connections = Vec::new();
    for link in &diagram.links {
        let (Some((from, from_label)), Some((to, to_label))) =
            (nodes.get(&link.from), nodes.get(&link.to))
        else {
            return Err("FlowDiagram links must reference existing nodes.".into());
        };
        if from >= to
            || !link.label.as_deref().is_none_or(|s| label(s, 64))
            || !links.insert((&link.from, &link.to))
        {
            return Err("FlowDiagram links must be unique and point to a later layer.".into());
        }
        let mut connection = format!("{from_label} → {to_label}");
        if let Some(label) = &link.label {
            connection.push_str(&format!(" ({label})"));
        }
        connections.push(connection);
    }
    let mut fallback = "Connections: ".to_string();
    for (index, connection) in connections.iter().enumerate() {
        let separator = if index == 0 { "" } else { "; " };
        let left = connections.len() - index - 1;
        let reserve = if left == 0 {
            0
        } else {
            format!("; {left} more").len()
        };
        if fallback.len() + separator.len() + connection.len() + reserve > MAX_FALLBACK_BYTES {
            fallback.push_str(&format!("; {} more", left + 1));
            break;
        }
        fallback.push_str(separator);
        fallback.push_str(connection);
    }
    Ok(fallback)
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

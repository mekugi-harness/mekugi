//! Pure-data schema and validator for inline Code Mode figures (MEKUGI-1007, MEKUGI-1008).

use serde::Deserialize;
use serde::Serialize;
use std::collections::HashMap;
use std::collections::VecDeque;

pub const FIGURE_SCHEMA_VERSION: u32 = 1;
pub const MAX_FIGURE_JSON_BYTES: usize = 64 * 1024;
const MAX_TITLE_CHARS: usize = 200;
const MAX_LABEL_CHARS: usize = 100;
const MAX_ID_CHARS: usize = 64;
const MAX_UNIT_CHARS: usize = 32;
const MAX_NOTE_CHARS: usize = 500;
const MAX_DETAIL_CHARS: usize = 200;
const MAX_TABLE_COLUMNS: usize = 16;
const MAX_TABLE_ROWS: usize = 256;
const MAX_BAR_ITEMS: usize = 64;
const MAX_TREND_LABELS: usize = 64;
const MAX_TREND_SERIES: usize = 8;
const MAX_DIAGRAM_NODES: usize = 24;
const MAX_DIAGRAM_EDGES: usize = 48;

fn default_version() -> u32 {
    FIGURE_SCHEMA_VERSION
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FigureSpec {
    Table(TableFigure),
    Bar(BarFigure),
    Trend(TrendFigure),
    Diagram(DiagramFigure),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TableFigure {
    #[serde(default = "default_version")]
    pub version: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<TableCell>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum TableCell {
    String(String),
    Number(f64),
    Bool(bool),
    Null,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BarFigure {
    #[serde(default = "default_version")]
    pub version: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub items: Vec<BarItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BarItem {
    pub label: String,
    pub value: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TrendFigure {
    #[serde(default = "default_version")]
    pub version: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub labels: Vec<String>,
    pub series: Vec<TrendSeries>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TrendSeries {
    pub name: String,
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DiagramFigure {
    #[serde(default = "default_version")]
    pub version: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub nodes: Vec<DiagramNode>,
    pub edges: Vec<DiagramEdge>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DiagramNode {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DiagramEdge {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

fn check_text(field: &str, value: &str, max_chars: usize, required: bool) -> Result<(), String> {
    let trimmed = value.trim();
    if required && trimmed.is_empty() {
        return Err(format!("figure.{field} must be a non-empty string"));
    }
    if value.chars().count() > max_chars {
        return Err(format!("figure.{field} exceeds {max_chars} characters"));
    }
    Ok(())
}

fn check_common(
    version: u32,
    title: &str,
    unit: Option<&str>,
    note: Option<&str>,
) -> Result<(), String> {
    if version != FIGURE_SCHEMA_VERSION {
        return Err(format!(
            "figure.version must be {FIGURE_SCHEMA_VERSION}, got {version}"
        ));
    }
    check_text("title", title, MAX_TITLE_CHARS, true)?;
    if let Some(unit) = unit {
        check_text("unit", unit, MAX_UNIT_CHARS, false)?;
    }
    if let Some(note) = note {
        check_text("note", note, MAX_NOTE_CHARS, false)?;
    }
    Ok(())
}

fn parse_figure_spec(raw: &str) -> Result<FigureSpec, String> {
    // Parse via Value first so serde tagged-enum buffering handles float tokens
    // reliably even when serde_json/arbitrary_precision is enabled in the workspace.
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|err| format!("invalid figure spec: {err}"))?;
    serde_json::from_value(value).map_err(|err| format!("invalid figure spec: {err}"))
}

pub fn validate_figure_json(raw: &str) -> Result<String, String> {
    if raw.len() > MAX_FIGURE_JSON_BYTES {
        return Err(format!(
            "figure payload exceeds {MAX_FIGURE_JSON_BYTES} bytes"
        ));
    }
    let spec = parse_figure_spec(raw)?;
    validate_figure_spec(&spec)?;
    let normalized =
        serde_json::to_string(&spec).map_err(|err| format!("failed to serialize figure: {err}"))?;
    if normalized.len() > MAX_FIGURE_JSON_BYTES {
        return Err(format!(
            "figure payload exceeds {MAX_FIGURE_JSON_BYTES} bytes"
        ));
    }
    Ok(normalized)
}

fn validate_diagram_dag(diagram: &DiagramFigure) -> Result<(), String> {
    if diagram.nodes.is_empty() || diagram.nodes.len() > MAX_DIAGRAM_NODES {
        return Err(format!(
            "figure.nodes must contain 1..={MAX_DIAGRAM_NODES} nodes"
        ));
    }
    if diagram.edges.len() > MAX_DIAGRAM_EDGES {
        return Err(format!(
            "figure.edges must contain at most {MAX_DIAGRAM_EDGES} edges"
        ));
    }
    let mut index_by_id: HashMap<&str, usize> = HashMap::with_capacity(diagram.nodes.len());
    for (idx, node) in diagram.nodes.iter().enumerate() {
        check_text(&format!("nodes[{idx}].id"), &node.id, MAX_ID_CHARS, true)?;
        check_text(
            &format!("nodes[{idx}].label"),
            &node.label,
            MAX_LABEL_CHARS,
            true,
        )?;
        if let Some(detail) = node.detail.as_deref() {
            check_text(
                &format!("nodes[{idx}].detail"),
                detail,
                MAX_DETAIL_CHARS,
                false,
            )?;
        }
        if index_by_id.insert(node.id.as_str(), idx).is_some() {
            return Err(format!("figure.nodes[{idx}].id duplicates '{}'", node.id));
        }
    }
    let mut indegree = vec![0usize; diagram.nodes.len()];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); diagram.nodes.len()];
    for (idx, edge) in diagram.edges.iter().enumerate() {
        let Some(&from) = index_by_id.get(edge.from.as_str()) else {
            return Err(format!(
                "figure.edges[{idx}].from references unknown node '{}'",
                edge.from
            ));
        };
        let Some(&to) = index_by_id.get(edge.to.as_str()) else {
            return Err(format!(
                "figure.edges[{idx}].to references unknown node '{}'",
                edge.to
            ));
        };
        if from == to {
            return Err(format!(
                "figure.edges[{idx}] cannot self-loop on node '{}'",
                edge.from
            ));
        }
        if let Some(label) = edge.label.as_deref() {
            check_text(&format!("edges[{idx}].label"), label, MAX_ID_CHARS, false)?;
        }
        adj[from].push(to);
        indegree[to] += 1;
    }
    let mut queue: VecDeque<usize> = indegree
        .iter()
        .enumerate()
        .filter_map(|(idx, &deg)| (deg == 0).then_some(idx))
        .collect();
    let mut visited = 0usize;
    while let Some(u) = queue.pop_front() {
        visited += 1;
        for &v in &adj[u] {
            indegree[v] -= 1;
            if indegree[v] == 0 {
                queue.push_back(v);
            }
        }
    }
    if visited != diagram.nodes.len() {
        return Err("figure.edges must form an acyclic directed graph".to_string());
    }
    Ok(())
}

pub fn validate_figure_spec(spec: &FigureSpec) -> Result<(), String> {
    match spec {
        FigureSpec::Table(table) => {
            check_common(
                table.version,
                &table.title,
                table.unit.as_deref(),
                table.note.as_deref(),
            )?;
            if table.columns.is_empty() || table.columns.len() > MAX_TABLE_COLUMNS {
                return Err(format!(
                    "figure.columns must contain 1..={MAX_TABLE_COLUMNS} items"
                ));
            }
            for (idx, col) in table.columns.iter().enumerate() {
                check_text(&format!("columns[{idx}]"), col, MAX_LABEL_CHARS, true)?;
            }
            if table.rows.is_empty() || table.rows.len() > MAX_TABLE_ROWS {
                return Err(format!(
                    "figure.rows must contain 1..={MAX_TABLE_ROWS} rows"
                ));
            }
            let width = table.columns.len();
            for (r, row) in table.rows.iter().enumerate() {
                if row.len() != width {
                    return Err(format!(
                        "figure.rows[{r}] has {} cells, expected {width}",
                        row.len()
                    ));
                }
                for (c, cell) in row.iter().enumerate() {
                    if let TableCell::Number(n) = cell
                        && !n.is_finite()
                    {
                        return Err(format!("figure.rows[{r}][{c}] must be a finite number"));
                    }
                }
            }
        }
        FigureSpec::Bar(bar) => {
            check_common(
                bar.version,
                &bar.title,
                bar.unit.as_deref(),
                bar.note.as_deref(),
            )?;
            if bar.items.is_empty() || bar.items.len() > MAX_BAR_ITEMS {
                return Err(format!(
                    "figure.items must contain 1..={MAX_BAR_ITEMS} items"
                ));
            }
            for (idx, item) in bar.items.iter().enumerate() {
                check_text(
                    &format!("items[{idx}].label"),
                    &item.label,
                    MAX_LABEL_CHARS,
                    true,
                )?;
                if !item.value.is_finite() {
                    return Err(format!("figure.items[{idx}].value must be a finite number"));
                }
            }
        }
        FigureSpec::Trend(trend) => {
            check_common(
                trend.version,
                &trend.title,
                trend.unit.as_deref(),
                trend.note.as_deref(),
            )?;
            if trend.labels.is_empty() || trend.labels.len() > MAX_TREND_LABELS {
                return Err(format!(
                    "figure.labels must contain 1..={MAX_TREND_LABELS} items"
                ));
            }
            for (idx, label) in trend.labels.iter().enumerate() {
                check_text(&format!("labels[{idx}]"), label, MAX_LABEL_CHARS, true)?;
            }
            if trend.series.is_empty() || trend.series.len() > MAX_TREND_SERIES {
                return Err(format!(
                    "figure.series must contain 1..={MAX_TREND_SERIES} series"
                ));
            }
            let expected = trend.labels.len();
            for (s, series) in trend.series.iter().enumerate() {
                check_text(
                    &format!("series[{s}].name"),
                    &series.name,
                    MAX_LABEL_CHARS,
                    true,
                )?;
                if series.values.len() != expected {
                    return Err(format!(
                        "figure.series[{s}].values has {} items, expected {expected}",
                        series.values.len()
                    ));
                }
                for (i, val) in series.values.iter().enumerate() {
                    if !val.is_finite() {
                        return Err(format!(
                            "figure.series[{s}].values[{i}] must be a finite number"
                        ));
                    }
                }
            }
        }
        FigureSpec::Diagram(diagram) => {
            check_common(
                diagram.version,
                &diagram.title,
                diagram.unit.as_deref(),
                diagram.note.as_deref(),
            )?;
            validate_diagram_dag(diagram)?;
        }
    }
    Ok(())
}

/// Short model-facing acknowledgment that keeps multi-value datasets out of turn context.
pub fn format_figure_receipt(json: &str) -> String {
    let Ok(spec) = parse_figure_spec(json) else {
        return "[figure: invalid payload]".to_string();
    };
    let unit_suffix = |u: Option<&str>| match u.filter(|s| !s.trim().is_empty()) {
        Some(unit) => format!(", {unit}"),
        None => String::new(),
    };
    match spec {
        FigureSpec::Table(t) => format!(
            "[figure: {} (table, {} cols x {} rows{})]",
            t.title.trim(),
            t.columns.len(),
            t.rows.len(),
            unit_suffix(t.unit.as_deref())
        ),
        FigureSpec::Bar(b) => format!(
            "[figure: {} (bar, {} items{})]",
            b.title.trim(),
            b.items.len(),
            unit_suffix(b.unit.as_deref())
        ),
        FigureSpec::Trend(t) => format!(
            "[figure: {} (trend, {} series x {} points{})]",
            t.title.trim(),
            t.series.len(),
            t.labels.len(),
            unit_suffix(t.unit.as_deref())
        ),
        FigureSpec::Diagram(d) => format!(
            "[figure: {} (diagram, {} nodes, {} edges)]",
            d.title.trim(),
            d.nodes.len(),
            d.edges.len()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_bar_table_trend_diagram_and_formats_compact_receipts() {
        let bar = validate_figure_json(
            r#"{"type":"bar","title":"Build times","unit":"s","items":[{"label":"Linux","value":8},{"label":"macOS","value":3}]}"#,
        )
        .expect("valid bar");
        assert_eq!(
            format_figure_receipt(&bar),
            "[figure: Build times (bar, 2 items, s)]"
        );

        let table = validate_figure_json(
            r#"{"version":1,"type":"table","title":"OS Matrix","columns":["OS","Sec"],"rows":[["Linux",8],["macOS",3]]}"#,
        )
        .expect("valid table");
        assert_eq!(
            format_figure_receipt(&table),
            "[figure: OS Matrix (table, 2 cols x 2 rows)]"
        );

        let trend = validate_figure_json(
            r#"{"type":"trend","title":"Latency","unit":"ms","labels":["Mon","Tue","Wed"],"series":[{"name":"p50","values":[12,11,9]},{"name":"p95","values":[40,36,28]}]}"#,
        )
        .expect("valid trend");
        assert_eq!(
            format_figure_receipt(&trend),
            "[figure: Latency (trend, 2 series x 3 points, ms)]"
        );

        let diagram = validate_figure_json(
            r#"{"type":"diagram","title":"Release Flow","nodes":[{"id":"build","label":"Build"},{"id":"test","label":"Test"},{"id":"ship","label":"Ship"}],"edges":[{"from":"build","to":"test"},{"from":"test","to":"ship"},{"from":"build","to":"ship","label":"fast-path"}]}"#,
        )
        .expect("valid diagram");
        assert_eq!(
            format_figure_receipt(&diagram),
            "[figure: Release Flow (diagram, 3 nodes, 3 edges)]"
        );
    }

    #[test]
    fn rejects_bad_version_unknown_fields_and_shape_mismatches() {
        assert!(
            validate_figure_json(
                r#"{"version":2,"type":"bar","title":"T","items":[{"label":"a","value":1}]}"#
            )
            .is_err()
        );
        assert!(
            validate_figure_json(
                r#"{"type":"bar","title":"T","extra":1,"items":[{"label":"a","value":1}]}"#
            )
            .is_err()
        );
        assert!(
            validate_figure_json(
                r#"{"type":"table","title":"T","columns":["a","b"],"rows":[["only-one"]]}"#
            )
            .is_err()
        );
        assert!(validate_figure_json(r#"{"type":"trend","title":"T","labels":["a","b"],"series":[{"name":"s","values":[1]}]}"#).is_err());
        assert!(validate_figure_json(r#"{"type":"diagram","title":"T","nodes":[{"id":"a","label":"A"}],"edges":[{"from":"a","to":"missing"}]}"#).is_err());
        assert!(validate_figure_json(r#"{"type":"diagram","title":"T","nodes":[{"id":"a","label":"A"},{"id":"b","label":"B"}],"edges":[{"from":"a","to":"b"},{"from":"b","to":"a"}]}"#).is_err());
        assert!(validate_figure_json(r#"{"type":"diagram","title":"T","nodes":[{"id":"a","label":"A"}],"edges":[{"from":"a","to":"a"}]}"#).is_err());
        assert!(validate_figure_json(r#"{"type":"diagram","title":"T","nodes":[{"id":"a","label":"A"},{"id":"a","label":"Dup"}],"edges":[]}"#).is_err());
        assert!(validate_figure_json(r#"{"type":"pie","title":"T","items":[]}"#).is_err());
        assert!(
            validate_figure_json(
                r#"{"type":"bar","title":"  ","items":[{"label":"a","value":1}]}"#
            )
            .is_err()
        );
        let huge = format!(
            r#"{{"type":"bar","title":"{}","items":[{{"label":"a","value":1}}]}}"#,
            "x".repeat(MAX_FIGURE_JSON_BYTES)
        );
        assert!(validate_figure_json(&huge).is_err());
    }
}

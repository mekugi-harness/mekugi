//! Pure-data schema and validator for inline Code Mode figures (MEKUGI-1007).

use serde::Deserialize;
use serde::Serialize;

pub const FIGURE_SCHEMA_VERSION: u32 = 1;
pub const MAX_FIGURE_JSON_BYTES: usize = 64 * 1024;
const MAX_TITLE_CHARS: usize = 200;
const MAX_LABEL_CHARS: usize = 100;
const MAX_UNIT_CHARS: usize = 32;
const MAX_NOTE_CHARS: usize = 500;
const MAX_TABLE_COLUMNS: usize = 16;
const MAX_TABLE_ROWS: usize = 256;
const MAX_BAR_ITEMS: usize = 64;

fn default_version() -> u32 {
    FIGURE_SCHEMA_VERSION
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FigureSpec {
    Table(TableFigure),
    Bar(BarFigure),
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
    // Parse via Value first so serde's tagged-enum buffering handles float tokens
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
    }
    Ok(())
}

/// Short model-facing acknowledgment that keeps multi-value datasets out of turn context.
pub fn format_figure_receipt(json: &str) -> String {
    let Ok(spec) = parse_figure_spec(json) else {
        return "[figure: invalid payload]".to_string();
    };
    match spec {
        FigureSpec::Table(t) => {
            let unit = t.unit.as_deref().filter(|u| !u.trim().is_empty());
            match unit {
                Some(u) => format!(
                    "[figure: {} (table, {} cols x {} rows, {u})]",
                    t.title.trim(),
                    t.columns.len(),
                    t.rows.len()
                ),
                None => format!(
                    "[figure: {} (table, {} cols x {} rows)]",
                    t.title.trim(),
                    t.columns.len(),
                    t.rows.len()
                ),
            }
        }
        FigureSpec::Bar(b) => {
            let unit = b.unit.as_deref().filter(|u| !u.trim().is_empty());
            match unit {
                Some(u) => format!(
                    "[figure: {} (bar, {} items, {u})]",
                    b.title.trim(),
                    b.items.len()
                ),
                None => format!(
                    "[figure: {} (bar, {} items)]",
                    b.title.trim(),
                    b.items.len()
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_bar_and_table_and_formats_compact_receipts() {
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

use super::Family;
use super::INVALID;
use super::common::Counts;
use super::common::Link;
use super::common::MAX_LABEL_CHARS;
use super::common::Measurement;
use super::common::State;
use super::common::check_text;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;

pub(super) const FAMILY: Family = Family {
    types: &["table", "status"],
    pages: &[
        (
            "status",
            r#"status Checks and confirmations
Required title, items of {label,state} with state passed|failed|running|pending|blocked|skipped|cancelled|unknown
Optional item detail, layout auto|inline|list|summary, meta (strings), links ({label,url} HTTPS), note, unit, sources, version
Limits 1-64 items (inline exactly 1), 6 metadata labels, 4 links, label 100 characters, detail 200
figure({"type":"status","title":"Verification","items":[{"label":"Unit tests","state":"passed"}]})"#,
        ),
        (
            "table",
            r#"table Compare rows and typed cells
Required title, columns (strings), matching rows of strings, numbers, booleans, null or objects with kind: status (state, optional label), link (label,url HTTPS), badge (label), value (number value, optional display,unit,delta boolean,better higher|lower|neutral)
Optional unit, note, sources, version. See status help for states.
Limits 1-16 columns, 1-256 rows, 512 characters per v2 string cell
figure({"type":"table","title":"CI","columns":["Job","Result"],"rows":[["Tests",{"kind":"status","state":"running"}]]})"#,
        ),
    ],
    normalize: Some(normalize),
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StatusItem {
    label: String,
    pub(super) state: State,
    #[serde(default)]
    detail: String,
}

fn label(text: &str) -> Result<(), String> {
    check_text("label", text, MAX_LABEL_CHARS, true)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Cell {
    Status { state: State, label: Option<String> },
    Link(Link),
    Badge { label: String },
    Value(Measurement),
}

fn normalize_cell(cell: &mut Value) -> Result<(), String> {
    match cell {
        Value::String(text) => return check_text("rows", text, 512, false),
        Value::Bool(_) | Value::Number(_) | Value::Null => return Ok(()),
        Value::Array(_) => return Err(INVALID.into()),
        Value::Object(_) => {}
    }
    match serde_json::from_value(cell.take()).map_err(|_| INVALID)? {
        Cell::Status { state, label: text } => {
            *cell = json!({"kind":"status","state":state});
            if let Some(text) = text {
                label(&text)?;
                cell["label"] = text.into();
            }
        }
        Cell::Badge { label: text } => {
            label(&text)?;
            *cell = json!({"kind":"badge","label":text});
        }
        Cell::Link(link) => {
            *cell = json!(link.canonical()?);
            cell["kind"] = "link".into();
        }
        Cell::Value(value) => {
            *cell = json!(value.freeze());
            cell["kind"] = "value".into();
        }
    }
    Ok(())
}

fn normalize(mut data: Value) -> Result<Value, String> {
    let table = data["type"] == "table";
    for (key, value) in data.as_object().ok_or(INVALID)? {
        match key.as_str() {
            "version" | "type" => {}
            "title" | "unit" | "note" if value.is_string() => {}
            "rows" | "columns" if table => {}
            "items" | "meta" | "links" if !table => {}
            "layout"
                if !table
                    && matches!(value.as_str(), Some("auto" | "inline" | "list" | "summary")) => {}
            _ => return Err(INVALID.into()),
        }
    }
    if !data["title"].is_string() {
        return Err("figure.title is required".into());
    }
    if table {
        let columns = data["columns"].as_array().ok_or(INVALID)?;
        let width = columns.len();
        if !(1..=16).contains(&width) {
            return Err("figure.columns requires 1-16 labels".into());
        }
        for column in columns {
            label(column.as_str().ok_or(INVALID)?)?;
        }
        let rows = data["rows"].as_array_mut().ok_or(INVALID)?;
        if !(1..=256).contains(&rows.len()) {
            return Err("figure.rows requires 1-256 rows".into());
        }
        for row in rows {
            let cells = row.as_array_mut().ok_or(INVALID)?;
            if cells.len() != width {
                return Err("figure.rows must match column count".into());
            }
            for cell in cells {
                normalize_cell(cell)?;
            }
        }
        return Ok(data);
    }

    let items: Vec<StatusItem> =
        serde_json::from_value(data["items"].clone()).map_err(|_| INVALID)?;
    if !(1..=64).contains(&items.len()) || (data["layout"] == "inline" && items.len() != 1) {
        return Err("figure.items requires 1-64 checks or exactly one inline".into());
    }
    for item in &items {
        label(&item.label)?;
        check_text(
            "detail",
            &item.detail,
            super::common::MAX_DETAIL_CHARS,
            false,
        )?;
    }
    if let Some(meta) = data.get("meta") {
        let entries = meta.as_array().ok_or(INVALID)?;
        if entries.len() > 6 {
            return Err("figure.meta exceeds 6 entries".into());
        }
        for entry in entries {
            label(entry.as_str().ok_or(INVALID)?)?;
        }
    }
    if let Some(links) = data.get_mut("links") {
        let entries = links.as_array_mut().ok_or(INVALID)?;
        if entries.len() > 4 {
            return Err("figure.links exceeds 4 links".into());
        }
        for entry in entries {
            let link: Link = serde_json::from_value(entry.take()).map_err(|_| INVALID)?;
            *entry = json!(link.canonical()?);
        }
    }
    let counts: Counts = items.into_iter().map(|item| item.state).collect();
    data["aggregate"] = json!(counts.aggregate());
    data["counts"] = json!(counts);
    Ok(data)
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;

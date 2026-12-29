//! Lower data-bearing JSX to a display. Keep structural children off the
//! paint tree: a dangling Edge or Span is not an independently usable view.

use super::Compiler;
use super::components::Element;
use super::components::MAX_DEPTH;
use super::expressions::dynamic;
use super::view::View;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

mod reactive;

pub(super) struct Part {
    pub(super) kind: String,
    props: Map<String, Value>,
}

pub(crate) fn family(component: &str) -> Option<&'static str> {
    Some(match component {
        "Timeline" => "timeline",
        "Diagram" => "diagram",
        "Steps" => "steps",
        "Status" => "status",
        "PullRequest" => "pr",
        "Metrics" => "metrics",
        "Ratings" => "ratings",
        "LineChart" => "trend",
        "BarChart" => "bar",
        "Table" => "table",
        "Cards" => "cards",
        _ => return None,
    })
}

fn slot(parent: &str, child: &str) -> Result<Option<&'static str>, String> {
    Ok(Some(match (parent, child) {
        ("Timeline", "Lane") => "lanes",
        ("Lane", "Span") => "spans",
        ("Timeline", "Marker") => "markers",
        ("Diagram", "Node") => "nodes",
        ("Diagram", "Edge") => "edges",
        ("Steps", "Step")
        | ("Status", "Check")
        | ("Metrics", "Metric")
        | ("Ratings", "Rating")
        | ("BarChart", "Bar") => "items",
        ("PullRequest", "Check") => "checks",
        ("BarChart" | "LineChart", "Series") => "series",
        (
            "",
            "Lane" | "Span" | "Marker" | "Node" | "Edge" | "Step" | "Check" | "Rating" | "Bar"
            | "Series",
        ) => return Err(format!("{child} needs its parent component")),
        ("", _) => return Ok(None),
        _ => return Err(format!("{parent} does not take {child}")),
    }))
}

fn is_expr_object(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|o| o.contains_key("ref") || o.contains_key("op"))
}

// Lower <Table columns={[...]} rows={[[...]]}/> to reactive <Table data={...} columns={...}/>
// when rows contain reactive expressions or no title is given (unless rich figure cells are used).
fn lower_table_rows(element: &mut Element<'_>, compiler: &mut Compiler<'_>) -> Result<(), String> {
    if element.props.contains_key("data")
        || !element.props.contains_key("columns")
        || !element.props.contains_key("rows")
        || !element
            .props
            .keys()
            .all(|k| matches!(k.as_str(), "title" | "columns" | "rows"))
    {
        return Ok(());
    }
    let needs_reactive = dynamic(&element.props["rows"]) || !element.props.contains_key("title");
    if !needs_reactive {
        return Ok(());
    }
    let mut cols_val = element.props["columns"].clone();
    compiler.program.expand(&mut cols_val)?;
    let Some(cols_arr) = cols_val.as_array() else {
        return Ok(());
    };
    let mut cols = Vec::with_capacity(cols_arr.len());
    for c in cols_arr {
        let Some(s) = c.as_str().filter(|s| !s.is_empty()) else {
            return Ok(());
        };
        if cols.iter().any(|existing: &String| existing == s) {
            return Ok(());
        }
        cols.push(s.to_owned());
    }
    if cols.is_empty() {
        return Ok(());
    }
    let mut rows_val = element.props["rows"].clone();
    compiler.program.expand(&mut rows_val)?;
    let Some(rows_arr) = rows_val.as_array() else {
        return Ok(());
    };
    let mut records = Vec::with_capacity(rows_arr.len());
    for row in rows_arr {
        let Some(cells) = row.as_array().filter(|r| r.len() == cols.len()) else {
            return Ok(());
        };
        let mut obj = Map::with_capacity(cols.len());
        for (col, cell) in cols.iter().zip(cells.iter()) {
            if cell.is_object() && !is_expr_object(cell) {
                return Ok(());
            }
            obj.insert(col.clone(), cell.clone());
        }
        records.push(Value::Object(obj));
    }
    element.props.remove("rows");
    element.props.insert("columns".into(), cols_val);
    element.props.insert("data".into(), Value::Array(records));
    Ok(())
}

impl Element<'_> {
    // The record shortcuts use the client's existing reactive projection.
    // Rich charts, matrices and item lists use their full family contracts.
    fn aggregate(&self) -> Result<bool, String> {
        let has = |key: &str| self.props.contains_key(key);
        let only = |fields: &[&str]| self.props.keys().all(|k| fields.contains(&k.as_str()));
        match self.kind {
            "Cards" if !has("items") => {
                if !only(&["title", "columns"]) {
                    return Err("Use columns with Card children, or layout with items".into());
                }
                return Ok(false);
            }
            "Table" if has("data") => {
                if !only(&["title", "data", "columns"]) {
                    return Err("Use Table data with optional columns, or columns and rows".into());
                }
                return Ok(false);
            }
            "LineChart" | "BarChart" if has("data") || has("x") || has("y") => {
                if !has("data")
                    || !has("x")
                    || !has("y")
                    || !only(&["title", "data", "x", "y", "unit"])
                {
                    return Err(format!("Use {} data with x and y fields", self.kind));
                }
                return Ok(false);
            }
            "Metric" if !only(&["title", "label", "value", "unit"]) => {
                return Err("Use Metrics around a formatted Metric".into());
            }
            _ => {}
        }
        Ok(family(self.kind).is_some())
    }
}

impl View {
    pub(super) fn component(
        &mut self,
        mut element: Element<'_>,
        open: bool,
        compiler: &mut Compiler<'_>,
    ) -> Result<bool, String> {
        let parent = self.parts.last().map_or("", |p| &p.kind);
        if parent.is_empty() && element.kind == "Table" {
            lower_table_rows(&mut element, compiler)?;
        }
        if slot(parent, element.kind)?.is_none() && !element.aggregate()? {
            let ready = !open || element.standalone();
            self.write(element, open)?;
            return Ok(ready);
        }
        if !self.parts.is_empty() {
            self.claim()?;
        }
        if self.stack.len() + self.parts.len() >= MAX_DEPTH {
            return Err(format!("UI exceeds depth {MAX_DEPTH}"));
        }
        let mut props = element.props;
        for v in props.values_mut() {
            compiler.program.expand(v)?;
        }
        self.parts.push(Part {
            kind: element.kind.to_owned(),
            props,
        });
        if open {
            return Ok(false);
        }
        self.end(element.kind)
    }

    pub(super) fn end(&mut self, kind: &str) -> Result<bool, String> {
        let Some(mut part) = self.parts.pop() else {
            self.close(kind)?;
            return Ok(true);
        };
        if part.kind != kind {
            return Err("Mismatched UI component tags".into());
        }
        if let Some(parent) = self.parts.last_mut() {
            if kind == "Lane" {
                part.props.entry("spans").or_insert_with(|| json!([]));
            }
            let key = slot(&parent.kind, kind)?.ok_or(super::SYNTAX)?;
            parent
                .props
                .entry(key)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .ok_or_else(|| format!("Use {key} or {kind} children"))?
                .push(Value::Object(part.props));
            return Ok(false);
        }
        self.write(part.finish()?, false)?;
        Ok(true)
    }
}

impl Part {
    fn finish(mut self) -> Result<Element<'static>, String> {
        let kind = family(&self.kind).ok_or(super::SYNTAX)?;
        if self.kind == "Metrics" {
            self.props
                .entry("title")
                .or_insert_with(|| "Metrics".into());
        } else if !self.props.contains_key("title") {
            return Err(format!("{} requires title", self.kind));
        }
        match kind {
            "timeline" => reactive::axis(&mut self.props)?,
            "diagram" => {
                self.props.entry("edges").or_insert_with(|| json!([]));
            }
            "ratings" => {
                self.props.entry("max").or_insert(5.into());
            }
            _ => {}
        }
        self.props.insert("type".into(), kind.into());
        let mut data = Value::Object(self.props);
        let data = if dynamic(&data) {
            reactive::prepare(&mut data, kind).map(|()| data)
        } else {
            crate::figure::freeze_component(data)
        }
        .map_err(|error| format!("{}: {error}", self.kind))?;
        let Value::Object(props) = data else {
            return Err(super::SYNTAX.into());
        };
        Ok(Element {
            kind: "Display",
            props,
        })
    }
}

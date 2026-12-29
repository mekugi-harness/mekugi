//! Server-side resolution of local Diff, Code, and Image references in
//! compiled mekugi-view blocks. Keeps codex-answer-ui free of filesystem
//! dependencies while letting hosts fill real diffs, file ranges, and images.

use crate::MAX_FIGURE_JSON_BYTES;
use serde_json::Value;

pub fn parse_line_range(spec: &str) -> Option<(usize, usize)> {
    let trimmed = spec.trim();
    if let Some((a, b)) = trimmed.split_once('-').or_else(|| trimmed.split_once(':')) {
        let start = a.trim().parse::<usize>().ok()?;
        let end = b.trim().parse::<usize>().ok()?;
        (start >= 1 && end >= start).then_some((start, end))
    } else {
        let line = trimmed.parse::<usize>().ok()?;
        (line >= 1).then_some((line, line))
    }
}

pub trait LocalRefResolver: Send + Sync {
    fn resolve_change(&self, change_id: &str) -> Option<(String, String)>;
    fn resolve_file(&self, path: &str, lines: Option<&str>) -> Option<(String, String)>;
    fn resolve_image(&self, src: &str) -> Option<String>;
}

/// Resolve local refs inside one compiled mekugi-view JSON payload.
/// Returns Some(updated_json) only when at least one ref was resolved and
/// the resulting JSON stays within MAX_FIGURE_JSON_BYTES.
pub fn resolve_view_refs(view_json: &str, resolver: &dyn LocalRefResolver) -> Option<String> {
    if !view_json.contains("\"changeId\"")
        && !view_json.contains("\"path\"")
        && !view_json.contains("\"Image\"")
    {
        return None;
    }
    let mut doc: Value = serde_json::from_str(view_json).ok()?;
    if doc.get("type").and_then(Value::as_str) != Some("ui") {
        return None;
    }
    let nodes = doc.get_mut("nodes")?.as_array_mut()?;
    let mut changed = false;
    for node in nodes {
        changed |= resolve_node(node, resolver);
    }
    if !changed {
        return None;
    }
    let encoded = serde_json::to_string(&doc).ok()?.replace('`', "\\u0060");
    (encoded.len() <= MAX_FIGURE_JSON_BYTES).then_some(encoded)
}

fn resolve_node(node: &mut Value, resolver: &dyn LocalRefResolver) -> bool {
    let mut changed = false;
    let kind = node
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Some(props) = node.get_mut("props").and_then(Value::as_object_mut) {
        match kind.as_str() {
            "Diff" => {
                if !props.contains_key("diff")
                    && let Some(id) = props
                        .get("changeId")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                    && let Some((title, diff)) = resolver.resolve_change(&id)
                {
                    if !props.contains_key("title") && !title.is_empty() {
                        props.insert("title".into(), Value::from(title));
                    }
                    props.insert("diff".into(), Value::from(diff));
                    changed = true;
                }
            }
            "Code" => {
                if !props.contains_key("text")
                    && let Some(path) = props.get("path").and_then(Value::as_str).map(str::to_owned)
                {
                    let lines = props
                        .get("lines")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    if let Some((title, text)) = resolver.resolve_file(&path, lines.as_deref()) {
                        if !props.contains_key("title") && !title.is_empty() {
                            props.insert("title".into(), Value::from(title));
                        }
                        props.insert("text".into(), Value::from(text));
                        changed = true;
                    }
                }
            }
            "Image" => {
                if let Some(src) = props.get("src").and_then(Value::as_str).map(str::to_owned)
                    && !src.starts_with("data:")
                    && let Some(resolved) = resolver.resolve_image(&src)
                    && resolved != src
                {
                    props.insert("src".into(), Value::from(resolved));
                    changed = true;
                }
            }
            _ => {}
        }
    }
    if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            changed |= resolve_node(child, resolver);
        }
    }
    changed
}

/// Resolve local refs inside every committed ```mekugi-view fence in `text`.
pub fn resolve_answer_refs(text: &mut String, resolver: &dyn LocalRefResolver) {
    if !text.contains("mekugi-view") {
        return;
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    let mut changed = false;
    while let Some(open_idx) = rest.find("```mekugi-view\n") {
        let header_end = open_idx + "```mekugi-view\n".len();
        let after_open = &rest[header_end..];
        let Some(close_rel) = after_open.find("\n```") else {
            break;
        };
        let body = &after_open[..close_rel];
        out.push_str(&rest[..header_end]);
        if let Some(updated) = resolve_view_refs(body.trim(), resolver) {
            out.push_str(&updated);
            changed = true;
        } else {
            out.push_str(body);
        }
        let next_start = header_end + close_rel;
        rest = &rest[next_start..];
    }
    if changed {
        out.push_str(rest);
        *text = out;
    }
}

use super::Compiler;
use super::SYNTAX;
use super::argument;
use super::field;
use super::only_child;
use crate::validate_figure_json;
use serde::Serialize;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use tree_sitter::Node;

pub(super) const MAX_NODES: usize = 256;
pub(super) const MAX_DEPTH: usize = 16;

#[derive(Serialize)]
pub(super) struct Element<'a> {
    pub(super) kind: &'a str,
    pub(super) props: Map<String, Value>,
}

struct Props {
    required: &'static [&'static str],
    optional: &'static [&'static str],
}

fn fields(kind: &str) -> Result<Props, String> {
    let (required, optional): (&[&str], &[&str]) = match kind {
        "Stack" | "Row" | "Card" | "Divider" | "Text" | "Heading" | "Markdown" | "Badge" => {
            (&[], &[])
        }
        "Code" => (&[], &["path", "lines"]),
        "Grid" => (&[], &["columns"]),
        "Cards" => (&[], &["columns", "items", "layout", "unit"]),
        "Checklist" | "Sources" => (&["items"], &[]),
        "Link" => (&["label", "url"], &[]),
        "Diff" => (&[], &["before", "after", "changeId"]),
        "Image" => (&["src"], &["alt"]),
        "Math" => (&["tex"], &["display"]),
        "Metric" => (
            &["label", "value"],
            &["unit", "display", "detail", "delta", "better", "meter"],
        ),
        "BarChart" => (
            &[],
            &[
                "data", "x", "y", "unit", "items", "labels", "series", "better", "delta",
            ],
        ),
        "LineChart" => (&[], &["data", "x", "y", "unit", "labels", "series"]),
        "Bar" => (&["label", "value"], &["display", "unit", "delta", "better"]),
        "Series" => (&["name", "values"], &["display", "delta", "better"]),
        "Table" => (&[], &["data", "columns", "rows", "unit"]),
        "Timeline" => (
            &["title"],
            &["label", "min", "max", "kind", "unit", "lanes", "markers"],
        ),
        "Lane" => (&["label"], &["spans"]),
        "Span" => (&["start", "end"], &["label", "state"]),
        "Marker" => (&["at", "label"], &["tone"]),
        "Diagram" => (&["title"], &["nodes", "edges", "direction", "unit"]),
        "Node" => (&["id", "label"], &["detail", "role", "tone"]),
        "Edge" => (&["from", "to"], &["label", "style"]),
        "Steps" => (&["title"], &["items", "unit"]),
        "Step" => (&["title"], &["code", "text", "tone", "diagnostic"]),
        "Status" => (&["title"], &["items", "meta", "links", "layout", "unit"]),
        "Check" => (&["label", "state"], &["detail"]),
        "PullRequest" => (
            &["title", "repo", "number", "url", "state"],
            &[
                "author",
                "head",
                "base",
                "commit",
                "observedAt",
                "changes",
                "checks",
                "review",
                "unresolved",
                "links",
            ],
        ),
        "Metrics" => (&[], &["items", "unit", "layout", "better", "delta"]),
        "Ratings" => (&["title", "criteria"], &["items", "unit", "max"]),
        "Rating" => (&["label", "scores"], &[]),
        "Details" => (&["label"], &[]),
        "Slider" => (
            &["value", "onChange"],
            &["label", "min", "max", "step", "unit"],
        ),
        "Select" | "Tabs" => (&["value", "onChange", "options"], &["label"]),
        "Toggle" | "Input" => (&["value", "onChange"], &["label"]),
        "Button" => (&["onClick"], &["label"]),
        _ => return Err(format!("Unsupported UI component: {kind}")),
    };
    Ok(Props { required, optional })
}

pub(super) fn known(kind: &str) -> bool {
    fields(kind).is_ok()
}

pub(super) fn accepts(parent: &str, child: &str) -> Result<(), String> {
    match parent {
        "Stack" | "Row" | "Grid" | "Card" | "Details" | "Repeat" => Ok(()),
        "Cards" if matches!(child, "Card" | "Repeat" | "If") => Ok(()),
        "Cards" => Err("Cards takes Card children".into()),
        parent if text_parent(parent) => {
            if matches!(child, "Value" | "Text") {
                Ok(())
            } else {
                Err(format!("{parent} takes text children only"))
            }
        }
        _ => Err(format!("{parent} does not take children")),
    }
}

pub(super) fn text_parent(kind: &str) -> bool {
    matches!(
        kind,
        "Text" | "Heading" | "Markdown" | "Badge" | "Code" | "Button"
    )
}

pub(super) fn decode_jsx(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

impl<'a> Compiler<'a> {
    pub(super) fn element(&mut self, open: Node<'_>) -> Result<Element<'a>, String> {
        let line = self.program.lines + open.start_position().row + 1;
        self.open_element(open)
            .map_err(|error| format!("{error} (UI line {line})"))
    }

    fn open_element(&mut self, open: Node<'_>) -> Result<Element<'a>, String> {
        if !matches!(
            open.kind(),
            "jsx_self_closing_element" | "jsx_opening_element"
        ) {
            return Err(SYNTAX.into());
        }
        let kind = self.text(field(open, "name")?);
        let props = self.attributes(open, kind)?;
        let mut element = Element { kind, props };
        element.validate()?;
        if let Some(target) = element.props.get("onChange").and_then(Value::as_str) {
            let initial = self
                .program
                .state
                .get(target)
                .ok_or("Unknown control state")?;
            element.check_control(initial)?;
        }
        *self
            .program
            .invocations
            .entry(format!("ui.{kind}"))
            .or_default() += 1;
        Ok(element)
    }

    // The parser sees identifiers, never interpolated markup. Substitute
    // only the recorded holes in JSX strings/text, after parsing, without
    // interpreting entities or tags in the data itself.
    fn jsx_text(&self, node: Node<'_>) -> Result<String, String> {
        let quotes = usize::from(node.kind() == "string");
        let raw = self.text(node);
        let mut text = &raw[quotes..raw.len() - quotes];
        let mut start = self.program.offset + node.start_byte() + quotes - self.prefix;
        let slots = &self.program.slots;
        let first = slots.partition_point(|pos| *pos < start);
        let mut result = String::new();
        for (index, &pos) in slots.iter().enumerate().skip(first) {
            if pos >= start + text.len() {
                break;
            }
            let (name, value) = self.program.bindings.get(index).ok_or(SYNTAX)?;
            let (literal, rest) = text
                .split_at_checked(pos.checked_sub(start).ok_or(SYNTAX)?)
                .ok_or(SYNTAX)?;
            result.push_str(&decode_jsx(literal));
            match value {
                Value::String(s) => result.push_str(s),
                Value::Bool(_) | Value::Number(_) | Value::Null => {
                    result.push_str(&value.to_string())
                }
                _ => return Err("JSX text expects a scalar; bind data in braces".into()),
            }
            text = rest.strip_prefix(name).ok_or(SYNTAX)?;
            start = pos + name.len();
        }
        if result.is_empty() {
            return Ok(decode_jsx(text));
        }
        result.push_str(&decode_jsx(text));
        Ok(result)
    }

    pub(super) fn child_value(&mut self, child: Node<'_>) -> Result<Element<'static>, String> {
        let value = match child.kind() {
            "jsx_expression" => self.expression(only_child(child)?)?,
            "jsx_text" | "html_character_reference" => Value::from(self.jsx_text(child)?),
            _ => return Err(SYNTAX.into()),
        };
        Ok(Element {
            kind: "Value",
            props: Map::from_iter([("value".into(), value)]),
        })
    }

    fn attributes(&mut self, open: Node<'_>, kind: &str) -> Result<Map<String, Value>, String> {
        let allowed = fields(kind)?;
        let mut columns = None;
        let mut props = Map::new();
        for attr in open.children_by_field_name("attribute", &mut open.walk()) {
            if kind == "Math" && self.text(attr) == "display" {
                if props.insert("display".into(), Value::Bool(true)).is_some() {
                    return Err("Duplicate Math prop: display".into());
                }
                continue;
            }
            if attr.kind() != "jsx_attribute" || attr.named_child_count() != 2 {
                return Err("Use named UI props with explicit values".into());
            }
            let raw_key = self.text(attr.named_child(0).ok_or(SYNTAX)?);
            if raw_key == "key" {
                continue;
            }
            let key = canonical_prop_key(kind, raw_key);
            if key != "title"
                && !(matches!(key, "sources" | "note") && super::visual::family(kind).is_some())
                && !allowed.required.contains(&key)
                && !allowed.optional.contains(&key)
            {
                return Err(format!("Unsupported {kind} prop: {raw_key}"));
            }
            let value = attr.named_child(1).ok_or(SYNTAX)?;
            let value = match value.kind() {
                "string" if !matches!(key, "onClick" | "onChange") => {
                    coerce_string_prop(kind, key, self.jsx_text(value)?)
                }
                "jsx_expression" => {
                    let expr = only_child(value)?;
                    match key {
                        "onChange" => self.on_change_setter(expr)?,
                        "onClick" if expr.kind() == "object" => {
                            let record = self.literal(expr)?;
                            let (name, args) = action_record(record)
                                .map_err(|err| format!("Button.onClick: {err}"))?;
                            props.insert("action".into(), json!({"kind": name, "args": args}));
                            Value::from(format!("@{name}"))
                        }
                        "onClick" => {
                            if expr.kind() != "arrow_function"
                                || expr.child_count() != 3
                                || field(expr, "parameters")?.named_child_count() != 0
                            {
                                return Err(
                                    "Button.onClick: use () => setValue(next) or () => open_file(path)".into()
                                );
                            }
                            let call = field(expr, "body")?;
                            let callee = field(call, "function")?;
                            let callee_name = self.identifier(callee)?;
                            if let Some((min_args, max_args)) = host_action_arity(callee_name) {
                                let args = self.call_args(call, min_args, max_args)?;
                                props.insert(
                                    "action".into(),
                                    json!({ "kind": callee_name, "args": args }),
                                );
                                Value::from(format!("@{callee_name}"))
                            } else {
                                let state = self.setter(callee)?;
                                let next = self.expression(argument(call)?)?;
                                if next.is_array()
                                    || next.is_object()
                                        && next.get("ref").is_none()
                                        && next.get("op").is_none()
                                {
                                    return Err("State updates require a scalar value".into());
                                }
                                props.insert("next".into(), next);
                                state
                            }
                        }
                        "data" if kind == "Table" => {
                            let data = self.expression(expr)?;
                            columns = self.columns(expr);
                            data
                        }
                        "src" | "alt" | "path" | "lines" | "changeId" => self.literal(expr)?,
                        "options" => self
                            .literal(expr)
                            .map_err(|e| format!("{kind}.options: {e}"))?,
                        "min" | "max" | "step" if kind == "Slider" => self
                            .literal(expr)
                            .map_err(|e| format!("Slider.{key}: {e}"))?,
                        _ => self.expression(expr)?,
                    }
                }
                _ => return Err(format!("Invalid {kind} prop: {key}")),
            };
            if props.insert(key.to_owned(), value).is_some() {
                return Err(format!("Duplicate {kind} prop: {key}"));
            }
        }
        for &key in allowed.required {
            if !props.contains_key(key) {
                return Err(format!("{kind} requires {key}"));
            }
        }
        if let Some(keys) = columns {
            props.entry("columns").or_insert_with(|| json!(&*keys));
        }
        Ok(props)
    }

    fn call_args(&mut self, call: Node<'_>, min: usize, max: usize) -> Result<Vec<Value>, String> {
        let list = field(call, "arguments")?;
        if list.kind() != "arguments" {
            return Err(SYNTAX.into());
        }
        let mut args = Vec::new();
        for arg in list.named_children(&mut list.walk()) {
            let value = self.expression(arg)?;
            if value.is_array()
                || (value.is_object() && value.get("ref").is_none() && value.get("op").is_none())
            {
                return Err("Host action arguments must be scalar values".into());
            }
            args.push(value);
        }
        if args.len() < min || args.len() > max {
            return Err(format!("Expected {min}..={max} arguments"));
        }
        Ok(args)
    }

    fn setter(&self, node: Node<'_>) -> Result<Value, String> {
        let name = self.identifier(node)?;
        if self.row == Some(name) {
            return Err(format!("{name} is the map parameter, not a setter"));
        }
        self.program
            .setters
            .get(name)
            .cloned()
            .map(Value::from)
            .ok_or_else(|| format!("Unknown state setter: {name}"))
    }

    fn on_change_setter(&self, expr: Node<'_>) -> Result<Value, String> {
        if expr.kind() == "identifier" {
            return self.setter(expr);
        }
        if expr.kind() != "arrow_function" {
            return Err("Use onChange={setValue} or onChange={v => setValue(v)}".into());
        }
        let param = if let Some(single) = expr.child_by_field_name("parameter") {
            self.identifier(single)?
        } else {
            let params = field(expr, "parameters")?;
            if params.named_child_count() != 1 {
                return Err("Use onChange={setValue} or onChange={v => setValue(v)}".into());
            }
            self.identifier(params.named_child(0).ok_or(SYNTAX)?)?
        };
        let body = field(expr, "body")?;
        let call = if body.kind() == "statement_block" {
            let stmt = only_child(body)?;
            if stmt.kind() != "expression_statement" {
                return Err("Use onChange={setValue} or onChange={v => setValue(v)}".into());
            }
            only_child(stmt)?
        } else {
            body
        };
        let arg = argument(call)?;
        let arg_text = self.text(arg).trim();
        let valid_arg = arg_text == param
            || arg_text == format!("{param}.target.value")
            || arg_text == format!("{param}.target.checked")
            || arg_text == format!("Number({param}.target.value)")
            || arg_text == format!("+{param}.target.value");
        if !valid_arg {
            return Err("Use onChange={setValue} or onChange={v => setValue(v)}".into());
        }
        self.setter(field(call, "function")?)
    }
}

impl Element<'_> {
    // Validate the initial value against the same static domain in both
    // renderers. Otherwise an invalid control hides its valid siblings too.
    fn check_control(&mut self, initial: &Value) -> Result<(), String> {
        match self.kind {
            "Slider" => {
                let bound = |key: &str, default| match self.props.get(key) {
                    Some(v) => v
                        .as_f64()
                        .ok_or_else(|| format!("Slider.{key}: expected a number")),
                    None => Ok(default),
                };
                let min = bound("min", 0.0)?;
                let max = bound("max", 100.0)?;
                if min >= max || !(max - min).is_finite() {
                    return Err("Slider.max: expected a finite range above min".into());
                }
                if bound("step", 1.0)? <= 0.0 {
                    return Err("Slider.step: expected a positive number".into());
                }
                if !initial.as_f64().is_some_and(|n| (min..=max).contains(&n)) {
                    return Err(format!("Slider.value: expected a number in {min}..={max}"));
                }
            }
            "Select" | "Tabs" => self.check_options(initial)?,
            "Input" if !initial.is_string() => return Err("Input.value: expected a string".into()),
            "Toggle" if !initial.is_boolean() => {
                return Err("Toggle.value: expected a boolean".into());
            }
            _ => {}
        }
        Ok(())
    }

    // Keep scalar options in the frozen view. Older clients can still select
    // the right value; new clients use the optional labels for presentation.
    fn check_options(&mut self, initial: &Value) -> Result<(), String> {
        let kind = self.kind;
        let items = self
            .props
            .get_mut("options")
            .and_then(Value::as_array_mut)
            .filter(|items| !items.is_empty())
            .ok_or_else(|| {
                format!("{kind}.options: expected a nonempty array of scalars or {{value, label}}")
            })?;
        let mut labels = vec![];
        for (i, item) in items.iter_mut().enumerate() {
            if let Some(option) = item.as_object_mut()
                && option.len() == 2
                && option.contains_key("value")
                && option
                    .get("label")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
            {
                labels.resize(i, Value::Null);
                labels.push(option["label"].take());
                *item = option["value"].take();
            }
            if item.is_object() || item.is_array() {
                return Err(format!(
                    "{kind}.options[{i}]: expected a scalar or {{value: scalar, label: nonempty string}}"
                ));
            }
        }
        if !items
            .iter()
            .any(|v| v == initial || (v.is_number() && v.as_f64() == initial.as_f64()))
        {
            return Err(format!(
                "{kind}.value: initial state must match an option value, not its label"
            ));
        }
        if !labels.is_empty() {
            labels.resize(items.len(), Value::Null);
            self.props.insert("labels".into(), Value::Array(labels));
        }
        Ok(())
    }

    pub(super) fn needs_content(&self) -> bool {
        matches!(self.kind, "Details" | "Cards" | "Repeat")
            || self.kind == "Button" && !self.props.contains_key("label")
            || self.kind == "Card" && !self.props.contains_key("title")
    }

    // A container or text component's opening tag alone is useful for
    // layout, but isn't content to retain after an interruption.
    pub(super) fn standalone(&self) -> bool {
        match self.kind {
            "Stack" | "Row" | "Grid" | "Card" | "Cards" | "Details" => false,
            "Code" => self.props.contains_key("path"),
            "Button" => !self.needs_content(),
            kind => !text_parent(kind),
        }
    }

    fn validate(&mut self) -> Result<(), String> {
        let kind = self.kind;
        let props = &mut self.props;
        if let Some(state) = props.get("onChange")
            && props["value"].get("ref") != Some(state)
        {
            return Err(format!(
                "{kind}.value and {kind}.onChange must use the same state"
            ));
        }
        match kind {
            "Math" => {
                let expression = |v: &Value| v.get("ref").is_some() || v.get("op").is_some();
                let tex = &props["tex"];
                if !expression(tex) && tex.as_str().is_none_or(|s| s.trim().is_empty()) {
                    return Err("Math requires nonempty TeX".into());
                }
                if let Some(display) = props.get("display")
                    && !display.is_boolean()
                    && !expression(display)
                {
                    return Err("Math display must be boolean".into());
                }
            }
            "Link" => {
                if let Some(url) = props["url"].as_str() {
                    let link = crate::figure_contract::Link {
                        label: props["label"].as_str().unwrap_or("Link").into(),
                        url: url.into(),
                    }
                    .canonical()?;
                    props["url"] = Value::from(link.url);
                }
            }
            "Diff" => {
                let has_change = props.contains_key("changeId");
                let has_before = props.contains_key("before");
                let has_after = props.contains_key("after");
                if has_change {
                    if has_before || has_after {
                        return Err("Diff takes either changeId or before/after".into());
                    }
                    if props["changeId"]
                        .as_str()
                        .is_none_or(|s| s.trim().is_empty() || s.len() > 256)
                    {
                        return Err("Diff changeId must be a nonempty string".into());
                    }
                } else if !has_before || !has_after {
                    return Err("Diff requires changeId or before and after".into());
                }
            }
            "Code" => {
                if props.contains_key("lines") && !props.contains_key("path") {
                    return Err("Code lines requires path".into());
                }
                if let Some(path) = props.get("path") {
                    let s = path.as_str().ok_or("Code path must be a string")?;
                    if !valid_local_ref_path(s) {
                        return Err("Code path must be a safe workspace path".into());
                    }
                }
                if let Some(lines) = props.get("lines") {
                    let s = lines.as_str().ok_or("Code lines must be a string")?;
                    if crate::parse_line_range(s).is_none() {
                        return Err("Code lines must be N or START-END".into());
                    }
                }
            }
            "Image" => {
                props.entry("alt").or_insert_with(|| Value::from(""));
                let src = props["src"].as_str().ok_or("Image src must be a string")?;
                if src.starts_with("data:") {
                    // Admit the exact same static raster formats and limits as
                    // existing thumbnails, never a computed or remote URI.
                    let card = json!({"type":"cards", "title":"Image", "items":[{
                        "title":"Image", "thumbnail":{"data": props["src"], "alt": props["alt"]}
                    }]});
                    validate_figure_json(&card.to_string())?;
                } else if !valid_local_image_path(src) {
                    return Err("Image src must be a data URI or local PNG/JPEG/WebP path".into());
                }
            }
            _ => {}
        }
        Ok(())
    }
}

// Static action records lower to the same inert action as arrow handlers.
// Unknown keys are errors, never executable callbacks or extra arguments.
fn action_record(mut record: Value) -> Result<(String, Vec<Value>), &'static str> {
    let fields = record.as_object_mut().ok_or("expected a host action")?;
    let name = fields.remove("type").ok_or("expected an action type")?;
    let name = name.as_str().ok_or("expected an action type")?;
    let mut args = Vec::new();
    let mut take_text = |key| {
        fields
            .remove(key)
            .filter(|v| v.as_str().is_some_and(|text| !text.trim().is_empty()))
            .ok_or("expected a nonempty action argument")
    };
    match name {
        "open_file" => {
            let path = take_text("path")?;
            if !path.as_str().is_some_and(valid_local_ref_path) {
                return Err("expected a local file path");
            }
            args.push(path);
            if let Some(line) = fields.remove("line") {
                if !line.as_u64().is_some_and(|n| n > 0) {
                    return Err("expected a positive line number");
                }
                args.push(line);
            }
        }
        "open_change" => args.push(take_text("changeId")?),
        "reference" | "draft_prompt" => args.push(take_text("text")?),
        "submit_choice" => {
            if let Some(id) = fields.remove("questionId") {
                if !id.as_str().is_some_and(|s| !s.trim().is_empty()) {
                    return Err("expected a question ID");
                }
                args.push(id);
            }
            let choice = fields.remove("value").ok_or("expected a choice value")?;
            if choice.is_null()
                || choice.is_array()
                || choice.is_object()
                || choice.as_str().is_some_and(|s| s.trim().is_empty())
            {
                return Err("expected a nonempty choice value");
            }
            args.push(choice);
        }
        _ => return Err("unknown host action; see ui.help(\"Controls\")"),
    }
    if !fields.is_empty() {
        return Err("unexpected field in host action");
    }
    Ok((name.to_owned(), args))
}

fn host_action_arity(name: &str) -> Option<(usize, usize)> {
    match name {
        "open_change" | "reference" | "draft_prompt" => Some((1, 1)),
        "open_file" | "submit_choice" => Some((1, 2)),
        _ => None,
    }
}

fn canonical_prop_key<'a>(kind: &str, key: &'a str) -> &'a str {
    match (kind, key) {
        ("Link", "href") => "url",
        ("Toggle", "checked") => "value",
        ("Details", "title") => "label",
        ("Grid" | "Cards", "cols") => "columns",
        _ => key,
    }
}

fn coerce_string_prop(kind: &str, key: &str, text: String) -> Value {
    match (kind, key) {
        ("Slider", "min" | "max" | "step") => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::from(text)),
        ("Grid" | "Cards", "columns") => text
            .trim()
            .parse::<u64>()
            .ok()
            .map(Value::from)
            .unwrap_or_else(|| Value::from(text)),
        ("Math", "display") => match text.trim() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => Value::from(text),
        },
        _ => Value::from(text),
    }
}

fn valid_local_ref_path(path: &str) -> bool {
    let trimmed = path.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 512
        && !trimmed.contains('\0')
        && !trimmed.starts_with("http://")
        && !trimmed.starts_with("https://")
        && !trimmed.split(['/', '\\']).any(|seg| seg == "..")
}

fn valid_local_image_path(path: &str) -> bool {
    if !valid_local_ref_path(path) {
        return false;
    }
    let lower = path.trim().to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
}

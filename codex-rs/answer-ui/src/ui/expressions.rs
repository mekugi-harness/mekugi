use super::Compiler;
use super::SYNTAX;
use super::argument;
use super::check_key;
use super::field;
use super::only_child;
use crate::MAX_FIGURE_JSON_BYTES;
use serde_json::Map;
use serde_json::Number;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;
use tree_sitter::Node;

const MAX_ROWS: usize = 256;
const MAX_DEPTH: usize = 16;
const MAX_WORK: usize = 16_384;

// Never run a collection inside a per-row callback. Chained methods are
// sequential passes with independent work bounds, not nested iterations.
#[derive(Clone, Copy)]
enum Scope<'a> {
    Root,
    Receiver,
    Row(&'a str),
}

pub(super) fn op(name: &str, args: Vec<Value>) -> Value {
    Value::Object(Map::from_iter([
        ("op".into(), name.into()),
        ("args".into(), Value::Array(args)),
    ]))
}

fn number(text: &str) -> Result<Value, String> {
    let number = serde_json::from_str::<Number>(text).map_err(|_| "Expected a JSON number")?;
    if number.as_f64().is_none() {
        return Err("UI numbers must be finite".into());
    }
    Ok(Value::Number(number))
}

fn string(text: &str) -> Result<String, String> {
    if text.starts_with('"') {
        return serde_json::from_str(text).map_err(|_| "Expected a JSON string".into());
    }
    // Single-quoted JS strings support the same escapes plus an apostrophe.
    let mut quoted = String::from("\"");
    let mut chars = text[1..text.len() - 1].chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => quoted.push_str("\\\""),
            '\\' => match chars.next().ok_or(SYNTAX)? {
                '\'' => quoted.push('\''),
                escape => {
                    quoted.push('\\');
                    quoted.push(escape);
                }
            },
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    serde_json::from_str(&quoted).map_err(|_| "Invalid UI string".into())
}

impl<'a> Compiler<'a> {
    pub(super) fn expression(&mut self, node: Node<'_>) -> Result<Value, String> {
        self.expr(node, 0, self.row.map_or(Scope::Root, Scope::Row))
    }

    // Code Mode binds interpolations as consts. Static leaf validators
    // need their literal data, not a reference for client-side evaluation.
    pub(super) fn literal(&mut self, node: Node<'_>) -> Result<Value, String> {
        let mut value = self.expression(node)?;
        self.program.expand(&mut value)?;
        if dynamic(&value) {
            return Err("Expected a static UI value".into());
        }
        Ok(value)
    }

    fn entry<'t>(&self, pair: Node<'t>) -> Result<(String, Node<'t>), String> {
        if pair.kind() == "shorthand_property_identifier" {
            return Ok((self.text(pair).to_owned(), pair));
        }
        let key = field(pair, "key")?;
        let name = match key.kind() {
            "property_identifier" => self.text(key).to_owned(),
            "string" => string(self.text(key))?,
            _ => return Err("Use plain object keys".into()),
        };
        Ok((name, field(pair, "value")?))
    }

    // JSON objects have no column order. Keep the author's record order
    // through aliases and filters, replacing it when a map constructs rows.
    // Called only on an already admitted (depth-bounded) expression.
    pub(super) fn columns(&self, node: Node<'_>) -> Option<Arc<[String]>> {
        let mut row = match node.kind() {
            "identifier" if self.row != Some(self.text(node)) => {
                return self.program.columns.get(self.text(node)).cloned();
            }
            "parenthesized_expression" => return self.columns(only_child(node).ok()?),
            "array" => node.named_child(0)?,
            "call_expression" => {
                let method = field(node, "function").ok()?;
                if self.text(field(method, "property").ok()?) == "filter" {
                    return self.columns(field(method, "object").ok()?);
                }
                field(argument(node).ok()?, "body").ok()?
            }
            _ => return None,
        };
        while row.kind() == "parenthesized_expression" {
            row = only_child(row).ok()?;
        }
        if row.kind() != "object" || !(1..=32).contains(&row.named_child_count()) {
            return None;
        }
        let mut keys = Vec::with_capacity(row.named_child_count());
        for pair in row.named_children(&mut row.walk()) {
            keys.push(self.entry(pair).ok()?.0);
        }
        Some(keys.into())
    }

    fn expr(&mut self, node: Node<'_>, depth: usize, scope: Scope<'_>) -> Result<Value, String> {
        self.program.work += if matches!(scope, Scope::Row(_)) {
            MAX_ROWS
        } else {
            1
        };
        if depth >= MAX_DEPTH || self.program.work > MAX_WORK {
            return Err("UI expression exceeds depth or work limit".into());
        }
        let next = depth + 1;
        let text = self.text(node);
        match node.kind() {
            "null" => Ok(Value::Null),
            "true" | "false" => Ok(Value::Bool(text == "true")),
            "number" => number(text),
            "string" => string(text).map(Value::String),
            "identifier" | "shorthand_property_identifier" => {
                if self.row == Some(text) {
                    return Ok(json!({"ref":super::TEMPLATE_ROW}));
                }
                if !matches!(scope, Scope::Row(row) if row == text)
                    && (!self.program.declared.contains(text)
                        || self.program.setters.contains_key(text))
                {
                    return Err(format!("Unknown UI value: {text}"));
                }
                Ok(json!({"ref": text}))
            }
            "parenthesized_expression" => self.expr(only_child(node)?, next, scope),
            "array" => {
                let mut values = Vec::new();
                let mut empty = true;
                for child in node.children(&mut node.walk()) {
                    match child.kind() {
                        "[" | "]" => {}
                        "," if empty => return Err("Sparse arrays are not supported".into()),
                        "," => empty = true,
                        _ => {
                            if values.len() == MAX_ROWS {
                                return Err(format!("UI arrays exceed {MAX_ROWS} rows"));
                            }
                            values.push(self.expr(child, next, scope)?);
                            empty = false;
                        }
                    }
                }
                Ok(Value::Array(values))
            }
            "object" => {
                let mut fields = Map::new();
                for pair in node.named_children(&mut node.walk()) {
                    let (key, value) = self.entry(pair)?;
                    check_key(&key)?;
                    if fields.insert(key, self.expr(value, next, scope)?).is_some() {
                        return Err("Duplicate UI object key".into());
                    }
                }
                Ok(Value::Object(fields))
            }
            "member_expression" | "subscript_expression" => {
                if node.child_by_field_name("optional_chain").is_some() {
                    return Err("Optional chaining is not supported".into());
                }
                let object = self.expr(field(node, "object")?, next, scope)?;
                let key = if let Some(property) = node.child_by_field_name("property") {
                    Value::from(self.text(property))
                } else {
                    self.expr(field(node, "index")?, next, scope)?
                };
                if let Some(key) = key.as_str() {
                    check_key(key)?;
                }
                Ok(op("get", vec![object, key]))
            }
            "binary_expression" => {
                let operator = self.text(field(node, "operator")?);
                if !matches!(
                    operator,
                    "+" | "-"
                        | "*"
                        | "/"
                        | "%"
                        | "**"
                        | ">="
                        | "<="
                        | ">"
                        | "<"
                        | "==="
                        | "!=="
                        | "&&"
                        | "||"
                ) {
                    return Err(format!("Unsupported UI operator: {operator}"));
                }
                let left = self.expr(field(node, "left")?, next, scope)?;
                let right = self.expr(field(node, "right")?, next, scope)?;
                Ok(op(operator, vec![left, right]))
            }
            "unary_expression" => {
                let arg = field(node, "argument")?;
                match self.text(field(node, "operator")?) {
                    "!" => Ok(op("!", vec![self.expr(arg, next, scope)?])),
                    "-" if arg.kind() == "number" => number(&format!("-{}", self.text(arg))),
                    "-" => Ok(op("-", vec![json!(0), self.expr(arg, next, scope)?])),
                    "+" => self.expr(arg, next, scope),
                    _ => Err("Unsupported unary operator".into()),
                }
            }
            "ternary_expression" => {
                let condition = self.expr(field(node, "condition")?, next, scope)?;
                let yes = self.expr(field(node, "consequence")?, next, scope)?;
                let no = self.expr(field(node, "alternative")?, next, scope)?;
                Ok(op("?:", vec![condition, yes, no]))
            }
            "call_expression" => {
                if let Some(result) = self.math_call(node, next, scope)? {
                    return Ok(result);
                }
                if matches!(scope, Scope::Root) {
                    return self.collection(node, next);
                }
                Err("Unsupported UI call expression".into())
            }
            _ => Err(format!("Unsupported UI expression: {}", node.kind())),
        }
    }

    fn math_call(
        &mut self,
        call: Node<'_>,
        depth: usize,
        scope: Scope<'_>,
    ) -> Result<Option<Value>, String> {
        let method = field(call, "function")?;
        if method.kind() != "member_expression"
            || method.child_by_field_name("optional_chain").is_some()
        {
            return Ok(None);
        }
        let receiver = field(method, "object")?;
        if receiver.kind() != "identifier" || self.text(receiver) != "Math" {
            return Ok(None);
        }
        let name = self.text(field(method, "property")?);
        let args_node = field(call, "arguments")?;
        let mut args = Vec::new();
        for child in args_node.named_children(&mut args_node.walk()) {
            if child.kind() == "spread_element" {
                return Err("Spread arguments are not supported in Math calls".into());
            }
            args.push(self.expr(child, depth, scope)?);
        }
        match name {
            "abs" | "round" | "floor" | "ceil" | "trunc" | "sqrt" => {
                if args.len() != 1 {
                    return Err(format!("Math.{name} expects 1 argument"));
                }
                Ok(Some(op(name, args)))
            }
            "pow" => {
                if args.len() != 2 {
                    return Err("Math.pow expects 2 arguments".into());
                }
                Ok(Some(op("**", args)))
            }
            "min" | "max" => {
                let mut iter = args.into_iter();
                let (Some(first), Some(second)) = (iter.next(), iter.next()) else {
                    return Err(format!("Math.{name} expects at least 2 arguments"));
                };
                let initial = op(name, vec![first, second]);
                Ok(Some(
                    iter.fold(initial, |acc, arg| op(name, vec![acc, arg])),
                ))
            }
            _ => Err(format!("Unsupported Math helper: Math.{name}")),
        }
    }

    fn collection(&mut self, call: Node<'_>, depth: usize) -> Result<Value, String> {
        let (method, data, row, body) = self.iteration(call, depth)?;
        let value = self.expr(body, depth, Scope::Row(row))?;
        Ok(op(method, vec![data, row.into(), value]))
    }

    pub(super) fn iteration<'t>(
        &mut self,
        call: Node<'t>,
        depth: usize,
    ) -> Result<(&'a str, Value, &'a str, Node<'t>), String> {
        let method = field(call, "function")?;
        let callback = argument(call)?;
        if method.kind() != "member_expression"
            || method.child_by_field_name("optional_chain").is_some()
            || callback.kind() != "arrow_function"
            || callback.child(0).is_some_and(|n| n.kind() == "async")
        {
            return Err("Use data.filter(row => ...) or data.map(row => ...)".into());
        }
        let name = self.text(field(method, "property")?);
        if !matches!(name, "filter" | "map") {
            return Err(format!("Unsupported UI method: {name}"));
        }
        let parameter = match callback.child_by_field_name("parameter") {
            Some(parameter) => parameter,
            None => only_child(field(callback, "parameters")?)?,
        };
        let row = self.identifier(parameter)?;
        let receiver = field(method, "object")?;
        let data = if receiver.kind() == "call_expression" {
            // Lower a chain to the same bindings as separate const statements.
            // '#' cannot start a user-declared identifier.
            let result = self.expr(receiver, depth, Scope::Root)?;
            self.program.bind(result)
        } else {
            self.expr(receiver, depth, Scope::Receiver)?
        };
        Ok((name, data, row, field(callback, "body")?))
    }
}

pub(super) fn dynamic(v: &Value) -> bool {
    match v {
        Value::Object(props) => {
            props.contains_key("ref") || props.contains_key("op") || props.values().any(dynamic)
        }
        Value::Array(a) => a.iter().any(dynamic),
        _ => false,
    }
}

impl super::Program {
    // '#' cannot start a user-declared identifier.
    pub(super) fn bind(&mut self, value: Value) -> Value {
        let stage = format!("#{}", self.bindings.len());
        self.bindings.push((stage.clone(), value));
        json!({"ref":stage})
    }

    // Inline data constants for the family validators, leaving expressions,
    // local state and row parameters for the client. Each copied value counts
    // against the block, including nested arrays of aliases.
    pub(super) fn expand(&mut self, value: &mut Value) -> Result<(), String> {
        self.expand_at(value, 0)
    }

    fn expand_at(&mut self, value: &mut Value, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("UI data exceeds depth limit".into());
        }
        if let Some(mut name) = value.get("ref").and_then(Value::as_str) {
            for (key, data) in self.bindings.iter().rev() {
                if name != key {
                    continue;
                }
                if let Some(alias) = data.get("ref").and_then(Value::as_str) {
                    name = alias;
                    continue;
                }
                if data.get("op").is_some() {
                    return Ok(());
                }
                self.copied_bytes += data.to_string().len();
                if self.copied_bytes > MAX_FIGURE_JSON_BYTES {
                    return Err("UI literal data exceeds 64 KiB".into());
                }
                *value = data.clone();
                break;
            }
        }
        match value {
            Value::Object(o) if !o.contains_key("op") => {
                for child in o.values_mut() {
                    self.expand_at(child, depth + 1)?;
                }
            }
            Value::Array(a) => {
                for item in a {
                    self.expand_at(item, depth + 1)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

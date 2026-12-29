//! JSX in maps and conditional children is a template, not a data record.
//! Compile its subtree once with the same admission rules as streamed tags.

use super::Compiler;
use super::SYNTAX;
use super::argument;
use super::components::Element;
use super::components::MAX_DEPTH;
use super::components::text_parent;
use super::expressions::op;
use super::field;
use super::only_child;
use super::view::View;
use serde_json::Map;
use tree_sitter::Node;

impl Compiler<'_> {
    pub(super) fn children(&mut self, wrapper: Node<'_>, view: &mut View) -> Result<(), String> {
        for child in wrapper.named_children(&mut wrapper.walk()) {
            if let Some(part) = view.parts.last()
                && !matches!(
                    child.kind(),
                    "jsx_opening_element"
                        | "jsx_closing_element"
                        | "jsx_element"
                        | "jsx_self_closing_element"
                )
                && !self.text(child).trim().is_empty()
            {
                return Err(format!("Use named components inside {}", part.kind));
            }
            match child.kind() {
                "jsx_opening_element" | "jsx_closing_element" => continue,
                "jsx_element" | "jsx_self_closing_element" => {
                    self.template(child, view)?;
                    continue;
                }
                "jsx_text"
                    if self.text(child).trim().is_empty()
                        && view.stack.last().is_some_and(|f| !text_parent(&f.kind)) =>
                {
                    continue;
                }
                "jsx_expression" => {
                    let expr = ungroup(only_child(child)?)?;
                    if expr.kind() == "call_expression"
                        && let Some(body) = argument(expr)?.child_by_field_name("body")
                        && self.has_template(body, 0)?
                    {
                        self.repeat(expr, view)?;
                        continue;
                    }
                    if self.has_template(expr, 0)? {
                        self.template(expr, view)?;
                        continue;
                    }
                }
                _ => {}
            }
            view.write(self.child_value(child)?, false)?;
        }
        Ok(())
    }

    fn repeat(&mut self, call: Node<'_>, view: &mut View) -> Result<(), String> {
        if self.row.is_some() {
            return Err("UI maps cannot nest".into());
        }
        let (method, data, row, body) = self.iteration(call, 1)?;
        let body = ungroup(body)?;
        if method != "map" {
            return Err("Use data.map(row => <Card>...</Card>)".into());
        }
        view.write(
            Element {
                kind: "Repeat",
                props: Map::from_iter([
                    ("data".into(), data),
                    ("as".into(), super::TEMPLATE_ROW.into()),
                ]),
            },
            true,
        )?;
        self.row = Some(row);
        self.template(body, view)?;
        self.row = None;
        view.close("Repeat")
    }

    // Keep scalar ternaries in the expression evaluator. Inspect only
    // alternatives, never arbitrary subexpressions, calls or prop values.
    fn has_template(&self, node: Node<'_>, depth: usize) -> Result<bool, String> {
        if depth > MAX_DEPTH {
            return Err(format!("UI exceeds depth {MAX_DEPTH}"));
        }
        let node = ungroup(node)?;
        match node.kind() {
            "jsx_element" | "jsx_self_closing_element" => Ok(true),
            "ternary_expression" => Ok(self
                .has_template(field(node, "consequence")?, depth + 1)?
                || self.has_template(field(node, "alternative")?, depth + 1)?),
            "binary_expression" if self.text(field(node, "operator")?) == "&&" => {
                self.has_template(field(node, "right")?, depth + 1)
            }
            _ => Ok(false),
        }
    }

    fn template(&mut self, node: Node<'_>, view: &mut View) -> Result<(), String> {
        let node = ungroup(node)?;
        match node.kind() {
            "ternary_expression" => {
                let test = self.expression(field(node, "condition")?)?;
                let yes = ungroup(field(node, "consequence")?)?;
                let no = ungroup(field(node, "alternative")?)?;
                return self.conditional(test, yes, Some(no), view);
            }
            "binary_expression" if self.text(field(node, "operator")?) == "&&" => {
                let test = self.expression(field(node, "left")?)?;
                return self.conditional(test, field(node, "right")?, None, view);
            }
            "jsx_element" | "jsx_self_closing_element" => {}
            _ => {
                return view.write(
                    Element {
                        kind: "Value",
                        props: Map::from_iter([("value".into(), self.expression(node)?)]),
                    },
                    false,
                );
            }
        }
        let element = self.element(opening(node)?)?;
        let open = node.kind() == "jsx_element";
        view.component(element, open, self)?;
        if open {
            self.children(node, view)?;
            let close = field(node, "close_tag")?;
            view.end(self.text(field(close, "name")?))?;
        }
        Ok(())
    }

    fn conditional<'t>(
        &mut self,
        mut test: serde_json::Value,
        mut yes: Node<'t>,
        mut no: Option<Node<'t>>,
        view: &mut View,
    ) -> Result<(), String> {
        // One child means hide on false. The active subtree is chosen
        // locally; neither branch can bypass validation or the node budget.
        if yes.kind() == "null" {
            test = op("!", vec![test]);
            yes = no.take().ok_or(SYNTAX)?;
        }
        view.write(
            Element {
                kind: "If",
                props: Map::from_iter([("test".into(), test)]),
            },
            true,
        )?;
        self.template(yes, view)?;
        if let Some(arm) = no
            && arm.kind() != "null"
        {
            self.template(arm, view)?;
        }
        view.close("If")
    }
}

fn ungroup(mut node: Node<'_>) -> Result<Node<'_>, String> {
    while node.kind() == "parenthesized_expression" {
        node = only_child(node)?;
    }
    Ok(node)
}

fn opening(node: Node<'_>) -> Result<Node<'_>, String> {
    if node.kind() == "jsx_self_closing_element" {
        Ok(node)
    } else {
        node.named_child(0).ok_or_else(|| SYNTAX.into())
    }
}

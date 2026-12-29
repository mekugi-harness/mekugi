//! JSX returned by a map is a template, not a string or a data record.
//! Compile its subtree once with the same admission rules as streamed tags.

use super::Compiler;
use super::SYNTAX;
use super::argument;
use super::components::Element;
use super::components::text_parent;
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
                "jsx_element" | "jsx_self_closing_element" if self.row.is_some() => {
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
                        && matches!(
                            ungroup(body)?.kind(),
                            "jsx_element" | "jsx_self_closing_element"
                        )
                    {
                        self.repeat(expr, view)?;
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
        if view.stack.last().is_some_and(|f| f.kind == "Cards")
            && self.text(field(opening(body)?, "name")?) != "Card"
        {
            return Err("Cards takes Card children".into());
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

    fn template(&mut self, node: Node<'_>, view: &mut View) -> Result<(), String> {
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

//! An append-only JSON prefix. Emitting a draft copies already frozen bytes
//! and adds at most one provisional child and a bounded stack of closers.
//! Closing a real tag writes the same bytes, so it doesn't change the view.

use super::MAX_DECLARATIONS;
use super::Program;
use super::SYNTAX;
use super::components::Element;
use super::components::MAX_DEPTH;
use super::components::MAX_NODES;
use super::components::accepts;
use super::visual::Part;
use crate::MAX_FIGURE_JSON_BYTES;
use serde::Serialize;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct View {
    pub(super) stack: Vec<Frame>,
    pub(super) parts: Vec<Part>,
    nodes: String,
    count: usize,
    header: Arc<str>,
    declarations: usize,
    checkpoint: Option<Checkpoint>,
}

pub(super) struct Frame {
    // Empty name denotes a fragment, flattened in the frozen representation.
    pub(super) kind: String,
    start: usize,
    needs_content: bool,
    children: bool,
}

struct Checkpoint {
    offset: usize,
    header: Arc<str>,
    end: usize,
    suffix: String,
}

pub(super) enum Child<'a> {
    Pending(&'a str),
    Text(&'a str),
}

fn frozen(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value)
        .map(|s| s.replace('\u{60}', "\\u0060"))
        .map_err(|err| err.to_string())
}

impl View {
    pub(super) fn at_root(&self) -> bool {
        self.stack.is_empty() && self.parts.is_empty()
    }

    fn parent(&self) -> Option<&Frame> {
        self.stack.iter().rev().find(|f| !f.kind.is_empty())
    }

    fn separator(&self) -> &'static str {
        match self.parent() {
            Some(parent) if !parent.children => ",\"children\":[",
            None if self.nodes.is_empty() => "",
            _ => ",",
        }
    }

    pub(super) fn claim(&mut self) -> Result<(), String> {
        self.count += 1;
        if self.count > MAX_NODES {
            return Err(format!("UI exceeds {MAX_NODES} nodes"));
        }
        Ok(())
    }

    fn enter(&mut self, frame: Frame) -> Result<(), String> {
        if self.stack.len() == MAX_DEPTH {
            return Err(format!("UI exceeds depth {MAX_DEPTH}"));
        }
        self.stack.push(frame);
        Ok(())
    }

    pub(super) fn fragment(&mut self) -> Result<(), String> {
        self.claim()?;
        self.enter(Frame {
            kind: String::new(),
            start: self.nodes.len(),
            needs_content: false,
            children: false,
        })
    }

    pub(super) fn close(&mut self, kind: &str) -> Result<(), String> {
        let frame = self.stack.pop().ok_or(SYNTAX)?;
        if frame.kind != kind {
            return Err("Mismatched UI component tags".into());
        }
        if frame.needs_content && !frame.children {
            return Err(format!("{kind} requires content"));
        }
        if !kind.is_empty() {
            self.nodes.push_str(if frame.children { "]}" } else { "}" });
        }
        Ok(())
    }

    pub(super) fn write(&mut self, element: Element<'_>, open: bool) -> Result<(), String> {
        self.claim()?;
        // Validate template roots against the real container, including
        // inactive arms of a conditional inside Cards.
        if let Some(parent) = self
            .stack
            .iter()
            .rev()
            .find(|f| !matches!(f.kind.as_str(), "" | "If" | "Repeat"))
        {
            accepts(&parent.kind, element.kind)?;
        }
        let needs_content = element.needs_content();
        if !open && needs_content {
            return Err(format!("{} requires content", element.kind));
        }
        self.nodes.push_str(self.separator());
        if let Some(parent) = self.stack.iter_mut().rev().find(|f| !f.kind.is_empty()) {
            parent.children = true;
        }
        let start = self.nodes.len();
        self.nodes.push_str(&frozen(&element)?);
        if open {
            self.nodes.pop();
            self.enter(Frame {
                kind: element.kind.to_owned(),
                start,
                needs_content,
                children: false,
            })?;
        }
        Ok(())
    }

    fn suffix(&self, child: bool) -> String {
        let mut suffix = String::new();
        let mut has_child = child;
        for frame in self.stack.iter().rev().filter(|f| !f.kind.is_empty()) {
            suffix.push_str(if frame.children || has_child {
                "]}"
            } else {
                "}"
            });
            has_child = true;
        }
        suffix.push_str("]}");
        suffix
    }

    // Publish metadata only after the whole syntax unit has been admitted.
    // A failed declaration group must not leak partial bindings on recovery.
    pub(super) fn admit(
        &mut self,
        program: &Program,
        offset: usize,
        ready: bool,
    ) -> Result<(), String> {
        let declarations = program.state.len() + program.bindings.len();
        if declarations > MAX_DECLARATIONS {
            return Err(format!("UI exceeds {MAX_DECLARATIONS} declarations"));
        }
        if self.header.is_empty() || declarations != self.declarations {
            self.declarations = declarations;
            self.header = format!(
                "{{\"version\":1,\"type\":\"ui\",\"title\":\"\",\"state\":{},\"bindings\":{},\"nodes\":[",
                frozen(&program.state)?,
                frozen(&program.bindings)?,
            ).into();
        }
        let suffix = self.suffix(false);
        if self.header.len() + self.nodes.len() + suffix.len() > MAX_FIGURE_JSON_BYTES {
            return Err("Compiled UI exceeds 64 KiB".into());
        }
        if ready
            && !self.nodes.is_empty()
            && self
                .parent()
                .is_none_or(|frame| !frame.needs_content || frame.children)
        {
            self.checkpoint = Some(Checkpoint {
                offset,
                header: Arc::clone(&self.header),
                end: self.nodes.len(),
                suffix,
            });
        }
        Ok(())
    }

    pub(super) fn recovered(&self) -> Option<(String, usize)> {
        let saved = self.checkpoint.as_ref()?;
        let view = [&*saved.header, &self.nodes[..saved.end], &saved.suffix].concat();
        Some((view, saved.offset))
    }

    pub(super) fn snapshot(&self, child: Option<Child<'_>>) -> Option<String> {
        let size = self.header.len() + self.nodes.len();
        let child = child.filter(|child| {
            let kind = match child {
                Child::Pending(kind) => *kind,
                Child::Text(text) if text.len() + size > MAX_FIGURE_JSON_BYTES => return false,
                Child::Text(_) => "Value",
            };
            self.count < MAX_NODES
                && self
                    .parent()
                    .is_none_or(|frame| accepts(&frame.kind, kind).is_ok())
        });
        let mut output = String::with_capacity(size + 128);
        output.push_str(&self.header);
        output.push_str(&self.nodes);
        if let Some(child) = child {
            output.push_str(self.separator());
            match child {
                Child::Pending(kind) => {
                    output.push_str(r#"{"kind":"Pending","props":{"for":""#);
                    output.push_str(kind);
                    output.push_str("\"}}");
                }
                Child::Text(escaped) => {
                    output.push_str(r#"{"kind":"Value","props":{"value":""#);
                    output.push_str(escaped);
                    output.push_str("\"}}");
                }
            }
            output.push_str(&self.suffix(true));
        } else if let Some(frame) = self.parent()
            && frame.needs_content
            && !frame.children
        {
            output.truncate(self.header.len() + frame.start);
            output.push_str(r#"{"kind":"Pending","props":{"for":""#);
            output.push_str(&frame.kind);
            output.push_str("\"}");
            output.push_str(&self.suffix(false));
        } else if self.nodes.is_empty() {
            return None;
        } else {
            output.push_str(&self.suffix(false));
        }
        (output.len() <= MAX_FIGURE_JSON_BYTES).then_some(output)
    }
}

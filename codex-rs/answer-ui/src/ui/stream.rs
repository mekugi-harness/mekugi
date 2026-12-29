use super::Compiler;
use super::Program;
use super::SYNTAX;
use super::Syntax;
use super::components::decode_jsx;
use super::components::known;
use super::components::text_parent;
use super::only_child;
use super::scan::Scanner;
use super::scan::Unit;
use super::view::Child;
use super::view::View;
use crate::MAX_FIGURE_JSON_BYTES;
use std::fmt;

/// One append-only mekugi-ui body, without its fence delimiters. Incomplete
/// units stay in the scanner. Completed units are lowered once, in order, so
/// later declarations can't make an earlier forward reference legal.
#[derive(Default)]
pub struct StreamingCompiler {
    source: String,
    scanner: Scanner,
    syntax: Syntax,
    pub(super) program: Program,
    view: View,
    stopped: bool,
    preview: Preview,
}

impl fmt::Debug for StreamingCompiler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamingCompiler")
            .field("bytes", &self.source.len())
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Preview {
    last: String,
    pending: Option<String>,
    text: String,
    text_end: usize,
    copied: usize,
    visible_text: bool,
}

impl StreamingCompiler {
    pub(crate) fn current_view(&self) -> &str {
        &self.preview.last
    }

    /// Return the previous and current frozen views only on changes. Move
    /// the previous view to the caller so it can splice without caching a
    /// second copy. A malformed suffix stops admission until finalization.
    pub fn push(&mut self, delta: &str) -> Option<(String, &str)> {
        if delta.is_empty() || self.stopped {
            return None;
        }
        let start = self.scanner.start;
        let next = if self.ingest(delta).is_err() {
            self.stopped = true;
            self.recovered()?.0
        } else {
            self.preview
                .project(&self.source, &self.scanner, &self.view, start)?
        };
        self.preview.copied += next.len();
        if next == self.preview.last {
            return None;
        }
        let previous = std::mem::replace(&mut self.preview.last, next);
        Some((previous, &self.preview.last))
    }

    pub(super) fn ingest(&mut self, delta: &str) -> Result<(), String> {
        if delta.len() > MAX_FIGURE_JSON_BYTES - self.source.len() {
            return Err("UI source exceeds 64 KiB".into());
        }
        self.source.push_str(delta);
        if self.source.len() == delta.len() {
            self.view.admit(&self.program, 0, false)?;
        }
        while let Some((unit, range)) = self.scanner.next(&self.source, self.view.at_root()) {
            let end = range.end;
            let source = &self.source[range];
            let ready = match unit {
                Unit::Between if self.view.at_root() => {
                    if !source.trim().is_empty() {
                        let tree = self.syntax.parse(source)?;
                        Compiler {
                            source,
                            program: &mut self.program,
                            row: None,
                            prefix: 0,
                        }
                        .declarations(&tree)?;
                    }
                    false
                }
                Unit::Tag => self.view.tag(source, &mut self.syntax, &mut self.program)?,
                Unit::Between | Unit::Expression => {
                    self.view
                        .content(source, &mut self.syntax, &mut self.program)?
                }
            };
            self.view.admit(&self.program, end, ready)?;
            self.program.lines += source.matches('\n').count();
            self.program.offset = end;
        }
        Ok(())
    }

    pub(super) fn finish_text(&mut self) -> Result<(), String> {
        if self.scanner.unit == Unit::Between && !self.view.at_root() {
            let text = &self.source[self.scanner.start..];
            if !text.trim().is_empty()
                && self
                    .view
                    .content(text, &mut self.syntax, &mut self.program)?
            {
                self.view.admit(&self.program, self.source.len(), true)?;
            }
        }
        Ok(())
    }

    pub(super) fn recovered(&self) -> Option<(String, usize)> {
        self.view.recovered()
    }

    pub(super) fn finish(&self) -> Result<String, String> {
        if self.scanner.unit != Unit::Between
            || !self.view.at_root()
            || !self.source[self.scanner.start..]
                .trim_matches(|c: char| c == ';' || c.is_whitespace())
                .is_empty()
        {
            return Err(SYNTAX.into());
        }
        self.view.snapshot(None).ok_or_else(|| SYNTAX.into())
    }
}

impl View {
    // Parse opening tags independently of their future children. A synthetic
    // slash only closes the parser's unit; the real stack still must match.
    fn tag(
        &mut self,
        source: &str,
        syntax: &mut Syntax,
        program: &mut Program,
    ) -> Result<bool, String> {
        if source == "<>" {
            if !self.parts.is_empty() {
                return Err(SYNTAX.into());
            }
            self.fragment()?;
            return Ok(false);
        }
        if let Some(close) = source.strip_prefix("</") {
            return self.end(close[..close.len() - 1].trim());
        }
        let open = !source.ends_with("/>");
        let synthetic;
        let source = if open {
            synthetic = format!("{}/>", &source[..source.len() - 1]);
            &synthetic
        } else {
            source
        };
        let tree = syntax.parse(source)?;
        let statement = only_child(tree.root_node())?;
        if statement.kind() != "expression_statement" {
            return Err(SYNTAX.into());
        }
        let mut compiler = Compiler {
            source,
            program,
            row: None,
            prefix: 0,
        };
        let element = compiler.element(only_child(statement)?)?;
        self.component(element, open, &mut compiler)
    }

    fn content(
        &mut self,
        raw: &str,
        syntax: &mut Syntax,
        program: &mut Program,
    ) -> Result<bool, String> {
        if let Some(part) = self.parts.last() {
            return if raw.trim().is_empty() {
                Ok(false)
            } else {
                Err(format!("Use named components inside {}", part.kind))
            };
        }
        let parent = &self.stack.last().ok_or(SYNTAX)?.kind;
        if !text_parent(parent) && raw.trim().is_empty() {
            return Ok(false);
        }
        if parent.is_empty() {
            return Err(SYNTAX.into());
        }
        let prefix = "<Text>";
        let source = format!("{prefix}{raw}</Text>");
        let tree = syntax.parse(&source)?;
        let wrapper = only_child(only_child(tree.root_node())?)?;
        if wrapper.kind() != "jsx_element" {
            return Err(SYNTAX.into());
        }
        let mut compiler = Compiler {
            source: &source,
            program,
            row: None,
            prefix: prefix.len(),
        };
        compiler.children(wrapper, self)?;
        Ok(true)
    }
}

impl Preview {
    fn project(
        &mut self,
        source: &str,
        scanner: &Scanner,
        view: &View,
        start: usize,
    ) -> Option<String> {
        let advanced = scanner.start != start;
        let tail = &source[scanner.start..];
        let pending = if let Some(part) = view.parts.first() {
            if !advanced && self.pending.as_ref() == Some(&part.kind) && !self.visible_text {
                return None;
            }
            Some(part.kind.clone())
        } else if scanner.unit == Unit::Tag {
            // Stop looking after the longest possible registry name.
            let name = tail
                .strip_prefix('<')?
                .chars()
                .take(32)
                .take_while(char::is_ascii_alphabetic)
                .collect::<String>();
            known(&name).then_some(name)
        } else {
            None
        };
        let parent = view.stack.last().filter(|frame| !frame.kind.is_empty());
        let text = view.parts.is_empty()
            && scanner.unit == Unit::Between
            && parent.is_some()
            && !tail.is_empty();
        if !advanced && !text && pending == self.pending {
            return None;
        }
        self.pending = pending;
        if advanced {
            self.text.clear();
            self.visible_text = false;
            self.text_end = scanner.start;
        }
        let child = if text {
            // Amortize large snapshots even if a provider streams one scalar
            // at a time. Never delay the first text, a tag or a complete unit.
            if self.visible_text
                && self.copied > 64 * MAX_FIGURE_JSON_BYTES
                && source.len() - self.text_end < 64
            {
                return None;
            }
            self.visible_text |=
                text_parent(&parent?.kind) || !source[self.text_end..].trim().is_empty();
            self.append_text(source)?;
            if !self.visible_text && !advanced {
                return None;
            }
            self.visible_text.then_some(Child::Text(&self.text))
        } else {
            self.pending.as_deref().map(Child::Pending)
        };
        view.snapshot(child)
    }

    fn append_text(&mut self, source: &str) -> Option<()> {
        // Keep a possible character reference until the semicolon arrives.
        let raw = &source[self.text_end..];
        let hold = raw
            .as_bytes()
            .iter()
            .rev()
            .take(5)
            .position(|b| *b == b'&')
            .map_or(0, |pos| pos + 1);
        let mut end = source.len();
        if hold > 0
            && ["&amp;", "&lt;", "&gt;", "&quot;", "&apos;"]
                .iter()
                .any(|entity| entity.starts_with(&source[end - hold..]) && entity.len() > hold)
        {
            end -= hold;
        }
        let piece = serde_json::to_string(&decode_jsx(&source[self.text_end..end])).ok()?;
        self.text
            .push_str(&piece[1..piece.len() - 1].replace('\u{60}', "\\u0060"));
        self.text_end = end;
        Some(())
    }
}

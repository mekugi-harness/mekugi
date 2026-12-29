//! Compile explicit UI fences at the assistant-to-transcript boundary.
//! A single provisional tail can change without mutating the text transcript.
//! Ordinary text streams immediately, even without a newline.

use crate::MAX_FIGURE_JSON_BYTES;
use crate::StreamingCompiler;
use crate::compile_ui_counted;
use crate::recover_ui;
use std::time::Duration;
use tokio::time::Instant;

#[derive(Debug, serde::Serialize)]
pub struct ViewPatch {
    pub revision: u32,
    pub start: u32,
    pub remove: u32,
    pub insert: String,
}

pub fn compile_answer(text: &mut String) -> std::collections::BTreeMap<String, u64> {
    let mut stream = ViewStream::default();
    if text.contains("mekugi-ui") || text.contains("mekugi-view") {
        stream.process(text, true);
    }
    stream.invocations
}

// Keep the parser out of the common prose-only path. The final result is
// always compiled from source, independent of how many frames were painted.
#[derive(Debug)]
struct Draft {
    compiler: StreamingCompiler,
    revision: u32,
    consumed: usize,
    deadline: Instant,
}

impl Draft {
    /// Splice frozen JSON, never model-authored markup. Offsets on the wire
    /// are UTF-8 bytes, so even a shared partial scalar must be backed out.
    fn change(previous: &str, view: &str, revision: u32) -> ViewPatch {
        let same = previous
            .bytes()
            .zip(view.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let start = view.floor_char_boundary(same);
        let suffix = previous[start..]
            .bytes()
            .rev()
            .zip(view[start..].bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let end = view.ceil_char_boundary(view.len() - suffix);
        let remove = previous.len() - start - (view.len() - end);
        ViewPatch {
            revision,
            start: start as u32,
            remove: remove as u32,
            insert: view[start..end].to_owned(),
        }
    }
}

#[derive(Debug, Default)]
pub struct ViewStream {
    invocations: std::collections::BTreeMap<String, u64>,
    // Only possible fence delimiters and one uncommitted UI block are held.
    candidate: String,
    opening_bytes: usize,
    in_line: bool,
    fence: Option<(u8, usize)>,
    source: Option<String>,
    blocks: usize,
    draft: Option<Box<Draft>>,
}

impl ViewStream {
    pub(crate) fn pending_bytes(&self) -> usize {
        self.candidate.len()
            + self
                .source
                .as_ref()
                .map_or(0, |source| self.opening_bytes + source.len())
    }

    pub(crate) fn tail(&self) -> Option<crate::Tail<'_>> {
        let draft = self.draft.as_deref()?;
        (draft.revision != 0).then(|| crate::Tail {
            revision: draft.revision,
            view: draft.compiler.current_view(),
        })
    }

    pub fn preview_deadline(&self) -> Option<Instant> {
        let draft = self.draft.as_deref()?;
        (draft.consumed < self.available()).then_some(draft.deadline)
    }

    pub fn preview(&mut self) -> Option<ViewPatch> {
        let end = self.available();
        let source = self.source.as_deref()?;
        let draft = self.draft.as_deref_mut()?;
        // A candidate not yet terminated by a newline becomes part of
        // source on the next line break. Count its bytes exactly once.
        let mut input = source.get(draft.consumed..).unwrap_or_default().to_owned();
        if end > source.len() {
            input.push_str(&self.candidate[draft.consumed.saturating_sub(source.len())..]);
        }
        draft.consumed = end;
        draft.deadline = Instant::now() + Duration::from_millis(33);
        let (previous, view) = draft.compiler.push(&input)?;
        draft.revision += 1;
        Some(Draft::change(&previous, view, draft.revision))
    }

    fn available(&self) -> usize {
        let complete = self.source.as_ref().map_or(0, String::len);
        let token = self.candidate.trim_start_matches(' ');
        if self.candidate.len() - token.len() <= 3 && (token.is_empty() || token.starts_with('`')) {
            // A partial closing fence must never become visible JSX.
            complete
        } else {
            complete + self.candidate.len()
        }
    }

    pub fn process(&mut self, text: &mut String, finish: bool) {
        if self.source.is_none()
            && self.candidate.is_empty()
            && !text.contains(['\n', '`', '~'])
            && (self.in_line || !text.starts_with(' '))
        {
            self.in_line |= !text.is_empty();
            return;
        }
        let input = std::mem::take(text);
        for part in input.split_inclusive('\n') {
            if self.in_line {
                text.push_str(part);
                self.in_line = !part.ends_with('\n');
                continue;
            }
            self.candidate.push_str(part);
            if part.ends_with('\n') {
                self.line(text);
            } else if self.source.is_none() {
                // Wait only for a potential Markdown delimiter, not an entire
                // paragraph. Four leading spaces make an indented code block.
                let trimmed = self.candidate.trim_start_matches(' ');
                if self.candidate.len() - trimmed.len() > 3
                    || (!trimmed.is_empty() && !trimmed.starts_with(['`', '~']))
                    || self.candidate.len() > MAX_FIGURE_JSON_BYTES
                {
                    text.push_str(&self.candidate);
                    self.candidate.clear();
                    self.in_line = true;
                }
            }
            // A split closing delimiter is not part of a full-size body.
            if self.source.is_some()
                && (self.available() > MAX_FIGURE_JSON_BYTES
                    || self.candidate.len() > MAX_FIGURE_JSON_BYTES)
            {
                self.fallback(text);
                text.push_str(&self.candidate);
                self.candidate.clear();
                self.in_line = !part.ends_with('\n');
            }
        }
        if finish {
            if !self.candidate.is_empty() {
                self.line(text);
            }
            if let Some(source) = self.source.take() {
                if source.len() > MAX_FIGURE_JSON_BYTES {
                    text.push_str("```jsx\n");
                    text.push_str(&source);
                } else {
                    Self::recover(text, &source, "");
                }
            }
        } else if self.source.is_some() && self.draft.is_none() {
            self.draft = Some(Box::new(Draft {
                compiler: StreamingCompiler::default(),
                revision: 0,
                consumed: 0,
                deadline: Instant::now(),
            }));
        }
    }

    fn recover(output: &mut String, source: &str, closing: &str) {
        let mut rest = source;
        if let Some((view, offset)) = recover_ui(source) {
            output.push_str("```mekugi-view\n");
            output.push_str(&view);
            output.push_str("\n```");
            rest = &source[offset..];
            if rest.trim().is_empty() {
                if closing.ends_with('\n') {
                    output.push('\n');
                }
                return;
            }
            output.push('\n');
        }
        output.push_str("```jsx\n");
        output.push_str(rest);
        output.push_str(closing);
    }

    fn fallback(&mut self, output: &mut String) {
        self.draft = None;
        if let Some(source) = self.source.take() {
            output.push_str("```jsx\n");
            output.push_str(&source);
        }
    }

    fn line(&mut self, output: &mut String) {
        let line = std::mem::take(&mut self.candidate);
        let token = line.trim_start_matches(' ');
        if line.len() - token.len() <= 3
            && let Some(&marker @ (b'`' | b'~')) = token.as_bytes().first()
        {
            let width = token.bytes().take_while(|b| *b == marker).count();
            let info = token[width..].trim();
            let newline = if line.ends_with('\n') { "\n" } else { "" };
            match self.fence {
                Some((m, n)) if m == marker && width >= n && info.is_empty() => {
                    self.fence = None;
                    if let Some(source) = self.source.take() {
                        self.draft = None;
                        match compile_ui_counted(&source, &mut self.invocations) {
                            Ok(json) => {
                                output.push_str("```mekugi-view\n");
                                output.push_str(&json);
                                output.push_str("\n```");
                                output.push_str(newline);
                            }
                            Err(_) => Self::recover(output, &source, &line),
                        }
                        return;
                    }
                }
                None if width >= 3 && (marker != b'`' || !info.contains('`')) => {
                    self.fence = Some((marker, width));
                    if marker == b'`' && width == 3 && info == "mekugi-ui" && self.blocks < 8 {
                        self.blocks += 1;
                        self.opening_bytes = line.len();
                        self.source = Some(String::new());
                        return;
                    }
                    // The compiled representation isn't model-authored syntax.
                    if info == "mekugi-view" {
                        output.push_str(&token[..width]);
                        output.push_str("json");
                        output.push_str(newline);
                        return;
                    }
                }
                _ => {}
            }
        }
        if let Some(source) = self.source.as_mut() {
            source.push_str(&line);
        } else {
            output.push_str(&line);
        }
    }
}

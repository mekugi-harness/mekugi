//! Revision-capable mixed answer stream. Only providers that can revise
//! answers need to retain the full source and committed projection.
use crate::ViewPatch;
use crate::ViewStream;
use serde::Serialize;

#[derive(Debug, Default)]
pub struct AnswerCompiler {
    source: String,
    text: String,
    stream: ViewStream,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    pub reset: bool,
    pub text_delta: String,
    pub ui: Option<ViewPatch>,
    pub clear: bool,
    /// Bytes not yet represented by committed Markdown, for IPC recovery.
    pub pending: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Snapshot<'a> {
    pub text: &'a str,
    pub ui: Option<Tail<'a>>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Tail<'a> {
    pub revision: u32,
    pub view: &'a str,
}

impl AnswerCompiler {
    /// Apply one coalesced batch and paint the last displayable prefix.
    pub fn push(&mut self, delta: &str) -> Update {
        self.source.push_str(delta);
        let update = self.stream.project(delta.to_owned(), /*finish*/ false);
        self.text.push_str(&update.text_delta);
        update
    }

    pub fn replace(&mut self, source: &str) -> Update {
        if let Some(suffix) = source.strip_prefix(&self.source) {
            return self.push(suffix);
        }
        *self = Self::default();
        Update {
            reset: true,
            ..self.push(source)
        }
    }

    pub fn snapshot(&self) -> Snapshot<'_> {
        Snapshot {
            text: &self.text,
            ui: self.stream.tail(),
        }
    }

    /// Both EOF and cancellation settle usable units and expose bad source
    /// as code. No provisional state can escape a finished answer.
    pub fn finish(mut self, delta: &str) -> Update {
        self.stream.project(delta.to_owned(), /*finish*/ true)
    }
}

impl ViewStream {
    /// Project one batch without retaining source or committed Markdown.
    /// Use this when the caller already owns both (e.g. the ACP bridge).
    pub fn project(&mut self, mut text_delta: String, finish: bool) -> Update {
        let had_tail = self.tail().is_some();
        self.process(&mut text_delta, finish);
        Update {
            reset: false,
            clear: had_tail && (finish || !text_delta.is_empty()),
            text_delta,
            ui: if finish { None } else { self.preview() },
            pending: self.pending_bytes(),
            errors: self.take_errors(),
        }
    }
}

#[cfg(test)]
#[path = "revision_tests.rs"]
mod tests;

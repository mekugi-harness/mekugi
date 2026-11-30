//! Render throttled edit projections against the selected executor's pre-edit text.
use std::collections::HashMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::resolve_tool_environment;
use crate::environment_selection::TurnEnvironmentSnapshot;
use crate::session::turn_context::TurnEnvironment;
use codex_apply_patch::{Hunk, LIVE_DIFF_CONTEXT, UpdateFileChunk, apply_chunks_to_text};
use codex_protocol::protocol::{
    CodeModeInputDeltaEvent, EventMsg, FileChange, PatchApplyUpdatedEvent,
};
use codex_utils_path_uri::PathUri;
use futures::StreamExt;
use tokio_util::sync::CancellationToken;

pub(crate) const MAX_STREAM_FILES: usize = 32;
pub(crate) const MAX_STREAM_FILE_BYTES: usize = 128 * 1024;
const MAX_REPLACE_OUTPUT_BYTES: usize = MAX_STREAM_FILE_BYTES * 2;
const MAX_REPLACE_MATCHES: usize = 4096;
const LIVE_DIFF_TIMEOUT: Duration = Duration::from_millis(50);

pub(crate) enum ArgumentPreview {
    Patch(PatchPreview),
    Code(CodeModeInputDeltaEvent),
}

pub(crate) struct PatchPreview {
    pub(crate) call_id: String,
    pub(crate) changes: HashMap<PathBuf, ProjectedEdit>,
    pub(crate) complete: bool,
}

impl PatchPreview {
    pub(crate) fn patch(
        call_id: String,
        hunks: Vec<Hunk>,
        environment_id: Option<&str>,
        base: Option<&Path>,
        complete: bool,
    ) -> Self {
        Self {
            call_id,
            changes: patch_edits(hunks, environment_id, base),
            complete,
        }
    }

    #[cfg(test)]
    pub(crate) fn provisional(self) -> PatchApplyUpdatedEvent {
        PatchApplyUpdatedEvent {
            call_id: self.call_id,
            changes: self
                .changes
                .into_iter()
                .map(|(path, edit)| (path, edit.kind.render(BaselineRef::Missing)))
                .collect(),
            complete: self.complete,
        }
    }
}

pub(crate) fn patch_edits(
    hunks: Vec<Hunk>,
    environment_id: Option<&str>,
    base: Option<&Path>,
) -> HashMap<PathBuf, ProjectedEdit> {
    hunks
        .into_iter()
        .map(|hunk| {
            let (path, kind) = match hunk {
                Hunk::AddFile { path, contents } => (
                    path,
                    EditKind::Write {
                        content: contents,
                        append: false,
                    },
                ),
                Hunk::DeleteFile { path } => (path, EditKind::Delete),
                Hunk::UpdateFile {
                    path,
                    move_path,
                    chunks,
                } => (path, EditKind::Patch { chunks, move_path }),
            };
            let key = base.map_or_else(|| path.clone(), |base| base.join(&path));
            (
                key,
                ProjectedEdit {
                    source: Some((environment_id.map(str::to_owned), path)),
                    kind,
                },
            )
        })
        .collect()
}

#[derive(Clone)]
pub(crate) struct ProjectedEdit {
    // Kept separate from the provisional display path: a trailing workdir or
    // environment argument can change the selected file.
    pub(crate) source: Option<(Option<String>, PathBuf)>,
    pub(crate) kind: EditKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReplaceCount {
    /// Replace every occurrence (`str.replace(old, new)` or negative `count`).
    All,
    /// Replace at most the first `n` occurrences (`str.replace(old, new, n)` for `n >= 0`).
    Limit(usize),
    /// Replacement count is not statically known (unclosed streaming call or
    /// dynamic/non-literal 3rd argument); fall back to an unanchored hunk.
    Unresolved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReplaceOp {
    pub(crate) old: String,
    pub(crate) new: String,
    pub(crate) count: ReplaceCount,
}

#[derive(Clone)]
pub(crate) enum EditKind {
    Write {
        content: String,
        append: bool,
    },
    Delete,
    Patch {
        chunks: Vec<UpdateFileChunk>,
        move_path: Option<PathBuf>,
    },
    Replace(Vec<ReplaceOp>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Baseline {
    Missing,
    Text(String),
    ExistingUnreadable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BaselineRef<'a> {
    Missing,
    Text(&'a str),
    ExistingUnreadable,
}

impl Baseline {
    fn as_ref(&self) -> BaselineRef<'_> {
        match self {
            Self::Missing => BaselineRef::Missing,
            Self::Text(text) => BaselineRef::Text(text),
            Self::ExistingUnreadable => BaselineRef::ExistingUnreadable,
        }
    }
}

impl<'a> BaselineRef<'a> {
    fn as_text(self) -> Option<&'a str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Missing | Self::ExistingUnreadable => None,
        }
    }
}

fn authored_lines(out: &mut String, prefix: char, lines: &[String]) {
    for line in lines {
        let _ = writeln!(out, "{prefix}{line}");
    }
}

fn unlocated_add_diff(content: &str) -> String {
    if content.is_empty() {
        return String::new();
    }
    let mut out = String::from("@@\n");
    for line in content.lines() {
        let _ = writeln!(out, "+{line}");
    }
    out
}

fn apply_replace_op(text: &str, op: &ReplaceOp) -> Option<String> {
    if op.old.is_empty() {
        return None;
    }
    let limit = match op.count {
        ReplaceCount::Unresolved => return None,
        ReplaceCount::Limit(0) => return Some(text.to_owned()),
        ReplaceCount::Limit(n) => Some(n),
        ReplaceCount::All => None,
    };
    let mut out = String::new();
    let mut last_end = 0;
    let mut matched = 0usize;
    for (start, _) in text.match_indices(op.old.as_str()) {
        if limit.is_some_and(|max| matched >= max) {
            break;
        }
        if matched >= MAX_REPLACE_MATCHES {
            return None;
        }
        let prefix = &text[last_end..start];
        let next_len = out
            .len()
            .checked_add(prefix.len())?
            .checked_add(op.new.len())?;
        if next_len > MAX_REPLACE_OUTPUT_BYTES {
            return None;
        }
        if matched == 0 {
            out.reserve(text.len().min(MAX_REPLACE_OUTPUT_BYTES));
        }
        out.push_str(prefix);
        out.push_str(&op.new);
        last_end = start + op.old.len();
        matched += 1;
    }
    if matched == 0 {
        return None;
    }
    let tail = &text[last_end..];
    if out.len().checked_add(tail.len())? > MAX_REPLACE_OUTPUT_BYTES {
        return None;
    }
    out.push_str(tail);
    Some(out)
}

fn apply_replace_ops(before: &str, edits: &[ReplaceOp]) -> Option<String> {
    let mut text = before.to_owned();
    for op in edits {
        text = apply_replace_op(&text, op)?;
    }
    Some(text)
}

impl EditKind {
    pub(crate) fn render(self, baseline: BaselineRef<'_>) -> FileChange {
        let diff = |before: &str, after: &str| {
            let mut config = similar::TextDiff::configure();
            config.timeout(LIVE_DIFF_TIMEOUT);
            config
                .diff_lines(before, after)
                .unified_diff()
                .context_radius(LIVE_DIFF_CONTEXT)
                .to_string()
        };
        match self {
            Self::Write { content, append } => match baseline {
                BaselineRef::Text(before) => {
                    let after = if append {
                        format!("{before}{content}")
                    } else {
                        content
                    };
                    FileChange::Update {
                        unified_diff: diff(before, &after),
                        move_path: None,
                    }
                }
                BaselineRef::ExistingUnreadable => FileChange::Update {
                    unified_diff: unlocated_add_diff(&content),
                    move_path: None,
                },
                BaselineRef::Missing => FileChange::Add { content },
            },
            Self::Delete => FileChange::Delete {
                content: baseline.as_text().unwrap_or_default().to_owned(),
            },
            Self::Patch { chunks, move_path } => {
                let unified_diff = baseline
                    .as_text()
                    .and_then(|before| {
                        apply_chunks_to_text("preview", before, &chunks)
                            .ok()
                            .map(|after| diff(before, &after))
                    })
                    .unwrap_or_else(|| {
                        let mut out = String::new();
                        for c in chunks {
                            out.push_str("@@");
                            if let Some(ctx) = c.change_context {
                                let _ = write!(out, " {ctx}");
                            }
                            out.push('\n');
                            let (mut old, mut new) = (0, 0);
                            for (i, j) in c.context_line_indices {
                                authored_lines(&mut out, '-', &c.old_lines[old..i]);
                                authored_lines(&mut out, '+', &c.new_lines[new..j]);
                                let _ = writeln!(out, " {}", c.old_lines[i]);
                                old = i + 1;
                                new = j + 1;
                            }
                            authored_lines(&mut out, '-', &c.old_lines[old..]);
                            authored_lines(&mut out, '+', &c.new_lines[new..]);
                        }
                        out
                    });
                FileChange::Update {
                    unified_diff,
                    move_path,
                }
            }
            Self::Replace(edits) => {
                let original = baseline.as_text();
                let after = original.and_then(|before| apply_replace_ops(before, &edits));
                let unified_diff = match (original, after) {
                    (Some(before), Some(after)) => diff(before, &after),
                    _ => {
                        let mut out = String::new();
                        for op in edits {
                            if op.count == ReplaceCount::Limit(0) {
                                continue;
                            }
                            out.push_str("@@\n");
                            for line in op.old.lines() {
                                let _ = writeln!(out, "-{line}");
                            }
                            for line in op.new.lines() {
                                let _ = writeln!(out, "+{line}");
                            }
                        }
                        out
                    }
                };
                FileChange::Update {
                    unified_diff,
                    move_path: None,
                }
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct PreviewBaselines {
    files: HashMap<(String, PathUri), Baseline>,
}

impl PreviewBaselines {
    pub(crate) async fn render(
        &mut self,
        preview: ArgumentPreview,
        environments: &TurnEnvironmentSnapshot,
        cancel: &CancellationToken,
    ) -> EventMsg {
        let patch = match preview {
            ArgumentPreview::Code(event) => return EventMsg::CodeModeInputDelta(event),
            ArgumentPreview::Patch(patch) => patch,
        };
        let mut changes = HashMap::with_capacity(patch.changes.len());
        for (path, edit) in patch.changes {
            let mut original = BaselineRef::Missing;
            if let Some((env_id, raw)) = edit.source
                && let Ok(env) = resolve_tool_environment(environments, env_id.as_deref())
                && let Some(raw) = raw.to_str()
                && let Ok(uri) = env.selection.cwd.join(raw)
            {
                let key = (env.selection.environment_id.clone(), uri);
                if !self.files.contains_key(&key) && self.files.len() < MAX_STREAM_FILES {
                    let baseline = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => None,
                        result = read_baseline(env, &key.1) => Some(result),
                    };
                    if let Some(baseline) = baseline {
                        self.files.insert(key.clone(), baseline);
                    }
                }
                if let Some(baseline) = self.files.get(&key) {
                    original = baseline.as_ref();
                }
            }
            changes.insert(path, edit.kind.render(original));
        }
        EventMsg::PatchApplyUpdated(PatchApplyUpdatedEvent {
            call_id: patch.call_id,
            changes,
            complete: patch.complete,
        })
    }
}

async fn read_baseline(env: &TurnEnvironment, path: &PathUri) -> Baseline {
    let fs = env.environment().get_filesystem();
    let sandbox = env.sandbox_context(None);
    let Ok(meta) = fs
        .get_metadata(path, Default::default(), Some(&sandbox))
        .await
    else {
        return Baseline::Missing;
    };
    if !meta.is_file {
        return Baseline::Missing;
    }
    if meta.size > MAX_STREAM_FILE_BYTES as u64 {
        return Baseline::ExistingUnreadable;
    }
    let Ok(mut stream) = fs.read_file_stream(path, Some(&sandbox)).await else {
        return Baseline::ExistingUnreadable;
    };
    let mut bytes = Vec::with_capacity(meta.size as usize);
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            return Baseline::ExistingUnreadable;
        };
        if bytes.len() + chunk.len() > MAX_STREAM_FILE_BYTES || chunk.contains(&0) {
            return Baseline::ExistingUnreadable;
        }
        bytes.extend_from_slice(&chunk);
    }
    match String::from_utf8(bytes) {
        Ok(text) => Baseline::Text(text),
        Err(_) => Baseline::ExistingUnreadable,
    }
}

#[cfg(test)]
#[path = "live_diff_tests.rs"]
mod tests;

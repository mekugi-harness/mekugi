//! Provisional argument previews derived from model input, without file reads.
use std::fmt::Write;
use std::path::PathBuf;

use codex_apply_patch::{Hunk, UpdateFileChunk};
use codex_protocol::protocol::{
    CodeModeInputDeltaEvent, EventMsg, FileChange, PatchApplyUpdatedEvent,
};

pub(crate) enum ArgumentPreview {
    Patch(PatchApplyUpdatedEvent),
    Code(CodeModeInputDeltaEvent),
}

impl ArgumentPreview {
    pub(crate) fn into_event(self) -> EventMsg {
        match self {
            Self::Patch(event) => EventMsg::PatchApplyUpdated(event),
            Self::Code(event) => EventMsg::CodeModeInputDelta(event),
        }
    }
}

pub(crate) fn patch_preview(
    call_id: String,
    hunks: Vec<Hunk>,
    complete: bool,
) -> PatchApplyUpdatedEvent {
    let changes = hunks
        .into_iter()
        .map(|hunk| match hunk {
            Hunk::AddFile { path, contents } => (path, FileChange::Add { content: contents }),
            Hunk::DeleteFile { path } => (
                path,
                FileChange::Delete {
                    content: String::new(),
                },
            ),
            Hunk::UpdateFile {
                path,
                move_path,
                chunks,
            } => (path, preview_update(chunks, move_path)),
        })
        .collect();
    PatchApplyUpdatedEvent {
        call_id,
        changes,
        complete,
    }
}

fn preview_update(chunks: Vec<UpdateFileChunk>, move_path: Option<PathBuf>) -> FileChange {
    let mut unified_diff = String::new();
    for chunk in chunks {
        unified_diff.push_str("@@");
        if let Some(ctx) = chunk.change_context {
            let _ = write!(unified_diff, " {ctx}");
        }
        unified_diff.push('\n');
        let (mut old, mut new) = (0, 0);
        for (i, j) in chunk.context_line_indices {
            authored_lines(&mut unified_diff, '-', &chunk.old_lines[old..i]);
            authored_lines(&mut unified_diff, '+', &chunk.new_lines[new..j]);
            let _ = writeln!(unified_diff, " {}", chunk.old_lines[i]);
            old = i + 1;
            new = j + 1;
        }
        authored_lines(&mut unified_diff, '-', &chunk.old_lines[old..]);
        authored_lines(&mut unified_diff, '+', &chunk.new_lines[new..]);
    }
    FileChange::Update {
        unified_diff,
        move_path,
    }
}

fn authored_lines(out: &mut String, prefix: char, lines: &[String]) {
    for line in lines {
        let _ = writeln!(out, "{prefix}{line}");
    }
}

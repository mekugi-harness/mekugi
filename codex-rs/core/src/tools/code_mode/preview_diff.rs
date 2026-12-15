//! Render disposable endpoints in the same native patch format both clients
//! already consume. Never read disk or write a history record here.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use codex_change_history::FileSnapshot;
use codex_protocol::protocol::FileChange;
use similar::TextDiff;

use super::preview_fs::PreviewChange;
use super::preview_fs::PreviewImage;

/// An unfinished string has established these rows, not the end of the file.
/// Keep remaining rows from the immediately preceding state, which can itself
/// include complete writes from this revision.
fn open_tail<'a>(written: &'a str, previous: &'a str) -> Cow<'a, str> {
    if written.is_empty() {
        return Cow::Borrowed(previous);
    }
    // A computed write can already carry the untouched suffix, even when
    // the replacement spans fewer rows than the original match.
    let mut written_lines = written.split_inclusive('\n');
    let last_written = written_lines.next_back();
    if written_lines.next().is_some() && last_written == previous.split_inclusive('\n').next_back()
    {
        return Cow::Borrowed(written);
    }
    let mut lines = previous.split_inclusive('\n');
    let mut last = "";
    for _ in written.split_inclusive('\n') {
        let Some(line) = lines.next() else {
            return Cow::Borrowed(written);
        };
        last = line;
    }
    let mut shown = written.to_owned();
    if !written.ends_with('\n') && last.ends_with('\n') {
        shown.push('\n');
    }
    shown.extend(lines);
    Cow::Owned(shown)
}

impl PreviewImage {
    fn text(&self) -> Option<&str> {
        match self {
            Self::File { bytes, .. } => FileSnapshot::decode_text(bytes),
            Self::Symlink { target } => Some(target),
            Self::Missing | Self::Directory { .. } => Some(""),
        }
    }

    fn entry_mode(&self) -> Option<u32> {
        match self {
            Self::Missing => None,
            Self::Directory { mode } => Some(0o040000 | mode),
            Self::Symlink { .. } => Some(0o120000),
            Self::File { mode, .. } => Some(0o100000 | mode),
        }
    }
}

pub(super) fn changes_for_display(entries: Vec<PreviewChange>) -> HashMap<PathBuf, FileChange> {
    let deadline = Instant::now() + Duration::from_millis(50);
    entries
        .into_iter()
        .filter_map(|entry| {
            let before = entry.before.text();
            let after = entry.after.text().map(|written| {
                match entry
                    .before_last_write
                    .as_ref()
                    .and_then(PreviewImage::text)
                {
                    Some(previous) => open_tail(written, previous),
                    None => Cow::Borrowed(written),
                }
            });
            let change = match (&entry.before, &entry.after, before, after.as_deref()) {
                // Adds and deletes carry raw text for both clients. A binary
                // entry has a path and operation but no text rows to paint.
                (PreviewImage::Missing, _, _, text) => FileChange::Add {
                    ui_spec: None,
                    content: text.unwrap_or_default().into(),
                },
                (_, PreviewImage::Missing, text, _) => FileChange::Delete {
                    ui_spec: None,
                    content: text.unwrap_or_default().into(),
                },
                _ => {
                    let mut unified_diff = String::new();
                    let old_mode = entry.before.entry_mode();
                    let new_mode = entry.after.entry_mode();
                    if old_mode != new_mode {
                        if let Some(mode) = old_mode {
                            let _ = writeln!(unified_diff, "old mode {mode:06o}");
                        }
                        if let Some(mode) = new_mode {
                            let _ = writeln!(unified_diff, "new mode {mode:06o}");
                        }
                    }
                    match (before, after.as_deref()) {
                        (Some(a), Some(b)) if a != b => {
                            let diff = TextDiff::configure().deadline(deadline).diff_lines(a, b);
                            let _ =
                                write!(unified_diff, "{}", diff.unified_diff().context_radius(5));
                        }
                        (Some(_), Some(_)) => {}
                        _ if entry.before != entry.after => {
                            unified_diff.push_str("Binary files differ\n")
                        }
                        _ => {}
                    }
                    if unified_diff.is_empty() {
                        return None;
                    }
                    FileChange::Update {
                        ui_spec: None,
                        unified_diff,
                        move_path: None,
                    }
                }
            };
            Some((PathBuf::from(entry.path), change))
        })
        .collect()
}

#[cfg(test)]
#[path = "preview_diff_tests.rs"]
mod tests;

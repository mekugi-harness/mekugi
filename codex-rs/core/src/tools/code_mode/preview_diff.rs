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
use super::preview_source::SourceState;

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
            Self::Missing => Some(""),
            Self::Directory { .. } | Self::Symlink { .. } => None,
        }
    }
}

pub(super) fn changes_for_display(
    entries: Vec<PreviewChange>,
    visible: &HashMap<PathBuf, FileChange>,
    state: SourceState,
) -> HashMap<PathBuf, FileChange> {
    let deadline = Instant::now() + Duration::from_millis(50);
    entries
        .into_iter()
        .filter_map(|entry| {
            let path = PathBuf::from(entry.path);
            let admitted = visible.contains_key(&path);
            if !admitted && (state != SourceState::Growing || entry.before_last_write.is_none()) {
                return None;
            }
            let PreviewImage::File { mode, .. } = entry.after else {
                return None;
            };
            let before = entry.before.text()?;
            let written = entry.after.text()?;
            let after = match &entry.before_last_write {
                Some(image) => {
                    let previous = image.text()?;
                    let projected = open_tail(written, previous);
                    // An earlier complete edit alone cannot open a card.
                    if !admitted && projected == previous {
                        return None;
                    }
                    projected
                }
                None => Cow::Borrowed(written),
            };
            if before == after {
                return None;
            }
            let change = match entry.before {
                PreviewImage::Missing => FileChange::Add {
                    content: after.into_owned(),
                },
                PreviewImage::File { mode: old_mode, .. } => {
                    let mut unified_diff = String::new();
                    if old_mode != mode {
                        let _ = writeln!(unified_diff, "old mode 10{old_mode:04o}");
                        let _ = writeln!(unified_diff, "new mode 10{mode:04o}");
                    }
                    let diff = TextDiff::configure()
                        .deadline(deadline)
                        .diff_lines(before, after.as_ref());
                    let _ = write!(unified_diff, "{}", diff.unified_diff().context_radius(5));
                    FileChange::Update {
                        unified_diff,
                        move_path: None,
                    }
                }
                PreviewImage::Directory { .. } | PreviewImage::Symlink { .. } => return None,
            };
            Some((path, change))
        })
        .collect()
}

#[cfg(test)]
#[path = "preview_diff_tests.rs"]
mod tests;

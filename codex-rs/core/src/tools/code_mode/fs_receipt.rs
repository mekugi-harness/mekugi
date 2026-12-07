//! Compact, deterministic one-line-per-file edit receipts for Code Mode `fs` calls.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;
use std::time::Instant;

use codex_change_history::ChangeHistoryStore;
use codex_change_history::ChangeId;
use codex_change_history::ChangeRecord;
use codex_change_history::EntryKind;
use codex_change_history::FileEvidence;
use codex_change_history::FileSnapshot;
use codex_change_history::FileState;
use similar::DiffOp;
use similar::TextDiff;

const MAX_DIFF_BYTES: u64 = 4 * 1024 * 1024;
const DIFF_DEADLINE: Duration = Duration::from_millis(200);
const MAX_DISPLAY_RANGES: usize = 5;
const MAX_DISPLAY_FILES: usize = 50;

#[derive(Debug, Default)]
pub(super) struct CellFsReceipts {
    /// `None` represents an explicit no-op `writeFile`; `Some` represents mutations.
    entries: BTreeMap<String, Option<MutatedFileReceipt>>,
}

#[derive(Debug)]
struct MutatedFileReceipt {
    moved_from: Option<String>,
    before_id: ChangeId,
    before: FileState,
    after_id: ChangeId,
    after: FileState,
}

impl CellFsReceipts {
    pub(super) fn needs_store_reads(&self) -> bool {
        self.entries
            .values()
            .flatten()
            .any(|m| is_text_diff_candidate(&m.before, &m.after))
    }

    pub(super) fn record_unchanged(&mut self, paths: &[String], workspace_root: Option<&Path>) {
        for path in paths {
            self.entries
                .entry(display_rel_path(path, workspace_root))
                .or_insert(None);
        }
    }

    pub(super) fn record_record(&mut self, is_rename: bool, record: &ChangeRecord) {
        if record.files.is_empty() {
            return;
        }
        let root = Some(record.metadata.workspace_root.as_path());
        if is_rename {
            let deleted: Vec<&FileEvidence> = record
                .files
                .iter()
                .filter(|f| {
                    matches!(f.after, FileState::Missing) && !matches!(f.before, FileState::Missing)
                })
                .collect();
            let dest: Vec<&FileEvidence> = record
                .files
                .iter()
                .filter(|f| !matches!(f.after, FileState::Missing))
                .collect();
            let deleted_roots = collapse_descendants(&deleted, /*use_before*/ true);
            let dest_roots = collapse_descendants(&dest, /*use_before*/ false);
            if deleted_roots.len() == 1 && dest_roots.len() == 1 {
                self.apply_rename(deleted_roots[0], dest_roots[0], &record.id, root);
                return;
            }
        }
        let all: Vec<&FileEvidence> = record.files.iter().collect();
        let files =
            collapse_created_ancestors(&collapse_descendants(&all, /*use_before*/ true));
        for file in files {
            self.apply_file(file, &record.id, root);
        }
    }

    fn apply_file(&mut self, file: &FileEvidence, id: &ChangeId, root: Option<&Path>) {
        let rel = display_rel_path(&file.rel_path, root);
        if let Some(Some(m)) = self.entries.get_mut(&rel) {
            m.after_id = id.clone();
            m.after = file.after.clone();
            return;
        }
        self.entries.insert(
            rel,
            Some(MutatedFileReceipt {
                moved_from: file
                    .moved_from
                    .as_deref()
                    .map(|p| display_rel_path(p, root)),
                before_id: id.clone(),
                before: file.before.clone(),
                after_id: id.clone(),
                after: file.after.clone(),
            }),
        );
    }

    fn apply_rename(
        &mut self,
        from: &FileEvidence,
        to: &FileEvidence,
        id: &ChangeId,
        root: Option<&Path>,
    ) {
        let from_rel = display_rel_path(&from.rel_path, root);
        let to_rel = display_rel_path(&to.rel_path, root);
        let prev = self.entries.remove(&from_rel).flatten();
        self.entries.remove(&to_rel);
        let (moved_from, before_id, before) = match prev {
            Some(m) => {
                let origin = (!matches!(m.before, FileState::Missing))
                    .then(|| m.moved_from.unwrap_or_else(|| from_rel.clone()))
                    .filter(|origin| origin != &to_rel);
                (origin, m.before_id, m.before)
            }
            None => (
                (from_rel != to_rel).then_some(from_rel),
                id.clone(),
                from.before.clone(),
            ),
        };
        self.entries.insert(
            to_rel,
            Some(MutatedFileReceipt {
                moved_from,
                before_id,
                before,
                after_id: id.clone(),
                after: to.after.clone(),
            }),
        );
    }

    pub(super) fn render(&self, store_dir: Option<&Path>) -> Option<String> {
        let store = store_dir
            .filter(|_| self.needs_store_reads())
            .and_then(|dir| ChangeHistoryStore::open_existing(dir).ok());
        let mut rendered: Vec<(String, String)> = self
            .entries
            .iter()
            .filter_map(|(path, entry)| render_entry(path, entry.as_ref(), store.as_ref()))
            .collect();
        if rendered.is_empty() {
            return None;
        }
        rendered.sort();
        let mut lines: Vec<String> = rendered.into_iter().map(|(_, line)| line).collect();
        if lines.len() > MAX_DISPLAY_FILES {
            let remaining = lines.len() - MAX_DISPLAY_FILES;
            lines.truncate(MAX_DISPLAY_FILES);
            lines.push(format!("... +{remaining} more files"));
        }
        Some(lines.join("\n"))
    }
}

fn render_entry(
    path: &str,
    entry: Option<&MutatedFileReceipt>,
    store: Option<&ChangeHistoryStore>,
) -> Option<(String, String)> {
    let Some(m) = entry else {
        return Some((path.to_owned(), format!("unchanged {path}")));
    };
    if matches!(m.before, FileState::Missing) {
        return (!matches!(m.after, FileState::Missing))
            .then(|| (path.to_owned(), format!("A {path}")));
    }
    if matches!(m.after, FileState::Missing) {
        let deleted = m.moved_from.as_deref().unwrap_or(path);
        return Some((deleted.to_owned(), format!("D {deleted}")));
    }
    let (prefix, include_mode) = match &m.moved_from {
        Some(from) => (format!("R {from} -> {path}"), false),
        None if m.before == m.after => return Some((path.to_owned(), format!("unchanged {path}"))),
        None => (format!("M {path}"), true),
    };
    let line = match format_change_detail(m, store, include_mode) {
        Some(detail) => format!("{prefix} ({detail})"),
        None => prefix,
    };
    Some((path.to_owned(), line))
}

fn format_change_detail(
    m: &MutatedFileReceipt,
    store: Option<&ChangeHistoryStore>,
    include_mode: bool,
) -> Option<String> {
    if m.before.content_hash() == m.after.content_hash() {
        return include_mode
            .then(|| match m.after.entry_kind()? {
                EntryKind::Regular { mode } | EntryKind::Directory { mode } => {
                    Some(format!("mode {mode:04o}"))
                }
                EntryKind::GitRegular { .. } | EntryKind::Symlink => None,
            })
            .flatten();
    }
    if m.before.is_binary() || m.after.is_binary() {
        return Some("binary".to_owned());
    }
    let store = store.filter(|_| is_text_diff_candidate(&m.before, &m.after))?;
    let (FileSnapshot::Present(before), FileSnapshot::Present(after)) = (
        store.read_file_state(&m.before_id, &m.before).ok()?,
        store.read_file_state(&m.after_id, &m.after).ok()?,
    ) else {
        return None;
    };
    Some(format_text_diff_summary(
        FileSnapshot::decode_text(&before)?,
        FileSnapshot::decode_text(&after)?,
    ))
}

fn display_rel_path(rel_path: &str, root: Option<&Path>) -> String {
    let path = Path::new(rel_path);
    let Some(root) = root.filter(|_| path.is_absolute()) else {
        return rel_path.to_owned();
    };
    if let Ok(p) = path.strip_prefix(root) {
        return p.to_string_lossy().into_owned();
    }
    if let Ok(canon) = std::fs::canonicalize(root)
        && let Ok(p) = path.strip_prefix(&canon)
    {
        return p.to_string_lossy().into_owned();
    }
    rel_path.to_owned()
}

fn is_dir(state: &FileState) -> bool {
    matches!(state.entry_kind(), Some(EntryKind::Directory { .. }))
}

fn collapse_descendants<'a>(files: &[&'a FileEvidence], use_before: bool) -> Vec<&'a FileEvidence> {
    let roots: Vec<&Path> = files
        .iter()
        .filter(|f| is_dir(if use_before { &f.before } else { &f.after }))
        .map(|f| f.abs_path.as_path())
        .collect();
    if roots.is_empty() {
        return files.to_vec();
    }
    files
        .iter()
        .copied()
        .filter(|f| {
            !roots
                .iter()
                .any(|r| f.abs_path != *r && f.abs_path.starts_with(r))
        })
        .collect()
}

fn collapse_created_ancestors<'a>(files: &[&'a FileEvidence]) -> Vec<&'a FileEvidence> {
    let created: Vec<&Path> = files
        .iter()
        .filter(|f| matches!(f.before, FileState::Missing) && is_dir(&f.after))
        .map(|f| f.abs_path.as_path())
        .collect();
    if created.len() <= 1 {
        return files.to_vec();
    }
    files
        .iter()
        .copied()
        .filter(|f| {
            !(matches!(f.before, FileState::Missing) && is_dir(&f.after))
                || !created
                    .iter()
                    .any(|c| *c != f.abs_path && c.starts_with(&f.abs_path))
        })
        .collect()
}

fn is_text_diff_candidate(before: &FileState, after: &FileState) -> bool {
    let text_len = |s: &FileState| match s {
        FileState::Present {
            byte_len,
            is_binary: false,
            ..
        }
        | FileState::Entry {
            entry: EntryKind::Regular { .. } | EntryKind::GitRegular { .. },
            byte_len,
            is_binary: false,
            ..
        } => Some(*byte_len),
        FileState::Missing
        | FileState::Unknown
        | FileState::Present {
            is_binary: true, ..
        }
        | FileState::Entry { .. } => None,
    };
    matches!((text_len(before), text_len(after)), (Some(b), Some(a)) if b <= MAX_DIFF_BYTES && a <= MAX_DIFF_BYTES)
        && before.content_hash() != after.content_hash()
}

pub(super) fn format_text_diff_summary(before: &str, after: &str) -> String {
    let diff = TextDiff::configure()
        .deadline(Instant::now() + DIFF_DEADLINE)
        .diff_lines(before, after);
    let new_lines = diff.new_slices().len();
    let (mut ins, mut del) = (0usize, 0usize);
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for op in diff.ops() {
        let range = match *op {
            DiffOp::Equal { .. } => None,
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                ins += new_len;
                (new_len > 0).then_some((new_index + 1, new_index + new_len))
            }
            DiffOp::Replace {
                old_len,
                new_index,
                new_len,
                ..
            } => {
                ins += new_len;
                del += old_len;
                (new_len > 0).then_some((new_index + 1, new_index + new_len))
            }
            DiffOp::Delete {
                old_len, new_index, ..
            } => {
                del += old_len;
                (new_lines > 0).then(|| {
                    let line = (new_index + 1).min(new_lines);
                    (line, line)
                })
            }
        };
        if let Some((start, end)) = range {
            if let Some((_, last_end)) = ranges.last_mut()
                && start <= *last_end + 1
            {
                *last_end = (*last_end).max(end);
            } else {
                ranges.push((start, end));
            }
        }
    }
    if ranges.is_empty() {
        return format!("+{ins}/-{del}");
    }
    let mut parts: Vec<String> = ranges
        .iter()
        .copied()
        .take(MAX_DISPLAY_RANGES)
        .map(|(s, e)| {
            if s == e {
                format!("L{s}")
            } else {
                format!("L{s}-L{e}")
            }
        })
        .collect();
    if ranges.len() > MAX_DISPLAY_RANGES {
        parts.push(format!("+{}", ranges.len() - MAX_DISPLAY_RANGES));
    }
    format!("+{ins}/-{del} {}", parts.join(","))
}

#[cfg(test)]
#[path = "fs_receipt_tests.rs"]
mod tests;

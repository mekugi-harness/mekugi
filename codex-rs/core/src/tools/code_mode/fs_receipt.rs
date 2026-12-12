//! Compact, deterministic one-line-per-file edit receipts for Code Mode `fs` calls.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use codex_change_history::ChangeHistoryStore;
use codex_change_history::ChangeId;
use codex_change_history::ChangeRecord;
use codex_change_history::EntryKind;
use codex_change_history::FileEvidence;
use codex_change_history::FileSnapshot;
use codex_change_history::FileState;
use codex_code_mode::CellId;
use codex_protocol::items::CommandExecutionItem;
use codex_protocol::items::CommandExecutionStatus;
use codex_protocol::parse_command::ParsedCommand;
use codex_protocol::protocol::ExecCommandSource;
use codex_utils_absolute_path::lexically_normalize_path;
use codex_utils_path_uri::PathUri;
use similar::DiffOp;
use similar::TextDiff;

const MAX_DIFF_BYTES: u64 = 4 * 1024 * 1024;
const DIFF_DEADLINE: Duration = Duration::from_millis(200);
const MAX_DISPLAY_RANGES: usize = 5;
const MAX_DISPLAY_FILES: usize = 50;
const MAX_DISPLAY_CHANGE_IDS: usize = 5;
const MAX_RECENT_STALE_PATHS: usize = 64;
const MAX_STALE_HINT_FILES: usize = 3;
const MAX_STALE_DIFF_LINES: usize = 20;
const MAX_STALE_DIFF_LINE_CHARS: usize = 240;
const MAX_STALE_DIFF_BYTES: usize = 2048;

#[derive(Default)]
pub(super) struct CellFsReceipts {
    pub(super) journal: Option<std::sync::Arc<super::fs_journal::Journal>>,
    /// `None` represents an explicit no-op `writeFile`; `Some` represents mutations.
    entries: BTreeMap<String, Option<MutatedFileReceipt>>,
    reads: Vec<RecordedFsRead>,
    read_index_by_key: HashMap<PathBuf, usize>,
    read_cwd: Option<PathUri>,
    read_started_at_ms: Option<i64>,
    mutated_keys: HashSet<PathBuf>,
    pre_write_stale: Vec<ShellFileChange>,
    pre_write_pending: Vec<ShellFileChange>,
    unchanged_keys: Vec<PathBuf>,
}

#[derive(Debug)]
struct RecordedFsRead {
    display_path: String,
    keys: Vec<PathBuf>,
    observed_seq: u64,
}

#[derive(Debug)]
pub(super) struct PreparedFsRead {
    display_path: String,
    pub(super) keys: Vec<PathBuf>,
    cwd: PathUri,
    started_at_ms: Option<i64>,
}

#[derive(Debug, Clone)]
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

    #[cfg(test)]
    pub(super) fn record_read(&mut self, read: PreparedFsRead) {
        self.record_read_with_seq(read, /*observed_seq*/ 0);
    }

    pub(super) fn record_read_with_seq(&mut self, read: PreparedFsRead, observed_seq: u64) {
        if self.read_cwd.is_none() {
            self.read_cwd = Some(read.cwd);
        }
        if let Some(started) = read.started_at_ms {
            self.read_started_at_ms = Some(
                self.read_started_at_ms
                    .map_or(started, |prev| prev.min(started)),
            );
        }
        if let Some(index) = read
            .keys
            .iter()
            .find_map(|key| self.read_index_by_key.get(key).copied())
        {
            let existing = &mut self.reads[index];
            existing.observed_seq = existing.observed_seq.max(observed_seq);
            for key in read.keys {
                if !existing.keys.contains(&key) {
                    self.read_index_by_key.insert(key.clone(), index);
                    existing.keys.push(key);
                }
            }
            return;
        }
        let index = self.reads.len();
        for key in &read.keys {
            self.read_index_by_key.insert(key.clone(), index);
        }
        self.reads.push(RecordedFsRead {
            display_path: read.display_path,
            keys: read.keys,
            observed_seq,
        });
    }

    pub(super) fn record_mutated_keys(&mut self, keys: Vec<PathBuf>) {
        self.mutated_keys.extend(keys);
    }

    pub(super) fn record_pre_write_stale(&mut self, stale: Vec<ShellFileChange>) {
        for change in stale {
            if let Some(existing) = self
                .pre_write_stale
                .iter_mut()
                .find(|existing| existing.display_path == change.display_path)
            {
                *existing = change;
            } else {
                self.pre_write_stale.push(change);
            }
        }
    }

    pub(super) fn take_pre_write_stale(&mut self) -> Vec<ShellFileChange> {
        std::mem::take(&mut self.pre_write_stale)
    }

    pub(super) fn record_pre_write_pending(&mut self, pending: Vec<ShellFileChange>) {
        self.pre_write_pending.extend(pending);
    }

    pub(super) fn take_pre_write_pending(&mut self) -> Vec<ShellFileChange> {
        std::mem::take(&mut self.pre_write_pending)
    }

    pub(super) fn mutated_keys(&self) -> Vec<PathBuf> {
        self.mutated_keys.iter().cloned().collect()
    }

    pub(super) fn unchanged_keys(&self) -> &[PathBuf] {
        &self.unchanged_keys
    }

    pub(super) fn read_keys(&self) -> Vec<PathBuf> {
        self.reads
            .iter()
            .flat_map(|read| read.keys.iter().cloned())
            .collect()
    }

    pub(super) fn record_unchanged(&mut self, paths: &[String], workspace_root: Option<&Path>) {
        for path in paths {
            self.entries
                .entry(display_rel_path(path, workspace_root))
                .or_insert(None);
        }
    }

    pub(super) fn record_unchanged_keys(&mut self, keys: &[PathBuf]) {
        self.unchanged_keys.extend(keys.iter().cloned());
    }

    pub(super) fn read_keys_with_seq(&self) -> Vec<(PathBuf, u64)> {
        self.reads
            .iter()
            .flat_map(|read| {
                let seq = read.observed_seq;
                read.keys.iter().cloned().map(move |key| (key, seq))
            })
            .collect()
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

    pub(super) fn take_standalone_read_item(
        &mut self,
        cell_id: &CellId,
    ) -> Option<(CommandExecutionItem, Option<i64>)> {
        self.read_index_by_key.clear();
        let mut paths: Vec<String> = std::mem::take(&mut self.reads)
            .into_iter()
            .filter(|read| !read.keys.iter().any(|k| self.mutated_keys.contains(k)))
            .map(|read| read.display_path)
            .collect();
        if paths.is_empty() {
            return None;
        }
        paths.sort_by(|a, b| {
            Path::new(a)
                .is_absolute()
                .cmp(&Path::new(b).is_absolute())
                .then_with(|| a.cmp(b))
        });
        let cwd = self.read_cwd.take()?;
        let started_at_ms = self.read_started_at_ms.take();
        let mut command = Vec::with_capacity(1 + paths.len());
        command.push("fs.readFile".to_owned());
        command.extend(paths.iter().cloned());
        let parsed_cmd = paths
            .into_iter()
            .map(|path| {
                let name = Path::new(&path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| path.clone());
                ParsedCommand::Read {
                    cmd: format!("fs.readFile {path}"),
                    name,
                    path: PathBuf::from(path),
                }
            })
            .collect();
        Some((
            CommandExecutionItem {
                sandbox_type: None,
                model_context: None,
                id: format!("code-mode-read:{cell_id}"),
                plugin_id: None,
                script_path: None,
                process_id: None,
                command,
                cwd,
                parsed_cmd,
                source: ExecCommandSource::Agent,
                interaction_input: None,
                status: CommandExecutionStatus::Completed,
                aggregated_output: None,
                exit_code: Some(0),
                duration: None,
            },
            started_at_ms,
        ))
    }
}

pub(super) fn prepare_fs_read(
    raw_path: &str,
    cwd_uri: &PathUri,
    local_cwd: Option<&Path>,
    started_at_ms: Option<i64>,
) -> PreparedFsRead {
    PreparedFsRead {
        display_path: display_read_path(raw_path, local_cwd),
        keys: normalize_fs_path_keys(Path::new(raw_path), local_cwd),
        cwd: cwd_uri.clone(),
        started_at_ms,
    }
}

pub(super) fn collect_record_mutated_keys(record: &ChangeRecord) -> Vec<PathBuf> {
    let root = Some(record.metadata.workspace_root.as_path());
    let mut keys = Vec::new();
    for file in &record.files {
        keys.extend(normalize_fs_path_keys(&file.abs_path, None));
        if let Some(moved_from) = file.moved_from.as_deref() {
            keys.extend(normalize_fs_path_keys(Path::new(moved_from), root));
        }
    }
    keys
}

pub(super) fn collect_unchanged_mutated_keys(
    paths: &[String],
    workspace_root: Option<&Path>,
) -> Vec<PathBuf> {
    let mut keys = Vec::new();
    for path in paths {
        keys.extend(normalize_fs_path_keys(Path::new(path), workspace_root));
    }
    keys
}

pub(super) fn normalize_fs_path_keys(raw: &Path, base: Option<&Path>) -> Vec<PathBuf> {
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else if let Some(base) = base {
        base.join(raw)
    } else {
        raw.to_path_buf()
    };
    let lexical = lexically_normalize_path(&joined);
    let canonical = canonicalize_best_effort(&lexical);
    if canonical == lexical {
        vec![lexical]
    } else {
        vec![lexical, canonical]
    }
}

fn canonicalize_best_effort(normalized: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(normalized) {
        return canon;
    }
    let mut suffix = Vec::new();
    let mut cursor = normalized;
    while let Some(name) = cursor.file_name() {
        suffix.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            break;
        };
        if let Ok(mut canon) = std::fs::canonicalize(parent) {
            for part in suffix.into_iter().rev() {
                canon.push(part);
            }
            return canon;
        }
        cursor = parent;
    }
    normalized.to_path_buf()
}

fn display_read_path(raw: &str, cwd: Option<&Path>) -> String {
    let path = Path::new(raw);
    let Some(cwd) = cwd else {
        return lexically_normalize_path(path)
            .to_string_lossy()
            .into_owned();
    };
    let abs = if path.is_absolute() {
        lexically_normalize_path(path)
    } else {
        lexically_normalize_path(&cwd.join(path))
    };
    let norm_cwd = lexically_normalize_path(cwd);
    if let Ok(rel) = abs.strip_prefix(&norm_cwd)
        && !rel.as_os_str().is_empty()
    {
        return rel.to_string_lossy().into_owned();
    }
    if let (Ok(canon_cwd), Ok(canon_abs)) = (
        std::fs::canonicalize(&norm_cwd),
        std::fs::canonicalize(&abs),
    ) && let Ok(rel) = canon_abs.strip_prefix(&canon_cwd)
        && !rel.as_os_str().is_empty()
    {
        return rel.to_string_lossy().into_owned();
    }
    abs.to_string_lossy().into_owned()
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

#[derive(Debug, Clone)]
pub(super) struct ShellFileChange {
    display_path: String,
    keys: Vec<PathBuf>,
    receipt: MutatedFileReceipt,
    change_ids: Vec<ChangeId>,
    seq: u64,
}

impl ShellFileChange {
    fn needs_store_read(&self) -> bool {
        is_text_diff_candidate(&self.receipt.before, &self.receipt.after)
    }

    fn merge(
        &mut self,
        other_after_id: ChangeId,
        other_after: FileState,
        keys: Vec<PathBuf>,
        seq: u64,
    ) {
        self.receipt.after_id = other_after_id.clone();
        self.receipt.after = other_after;
        for key in keys {
            if !self.keys.contains(&key) {
                self.keys.push(key);
            }
        }
        if !self.change_ids.contains(&other_after_id) {
            self.change_ids.push(other_after_id);
        }
        self.seq = seq;
    }

    fn is_net_zero(&self) -> bool {
        self.receipt.moved_from.is_none() && self.receipt.before == self.receipt.after
    }
}

/// Tracks shell-driven mutations to files the model has observed via fs calls,
/// surfacing compact receipts on the next cell output and inline diff hints on
/// stale replaceText misses.
#[derive(Debug, Default)]
pub(super) struct ShellChangeTracker {
    observed_keys: HashSet<PathBuf>,
    pending: BTreeMap<String, ShellFileChange>,
    recent_stale: HashMap<PathBuf, ShellFileChange>,
    seq: u64,
}

impl ShellChangeTracker {
    pub(super) fn record_observed_keys(&mut self, keys: &[PathBuf]) {
        self.observed_keys.extend(keys.iter().cloned());
    }

    pub(super) fn current_seq(&self) -> u64 {
        self.seq
    }

    pub(super) fn mark_fresh(&mut self, keys: &[PathBuf]) {
        self.observed_keys.extend(keys.iter().cloned());
        if keys.is_empty() {
            return;
        }
        self.pending
            .retain(|_, change| !change.keys.iter().any(|k| keys.contains(k)));
        self.recent_stale.retain(|k, change| {
            !keys.contains(k) && !change.keys.iter().any(|ck| keys.contains(ck))
        });
    }

    pub(super) fn mark_fresh_up_to(&mut self, keys_with_seq: &[(PathBuf, u64)]) {
        self.observed_keys
            .extend(keys_with_seq.iter().map(|(k, _)| k.clone()));
        if keys_with_seq.is_empty() {
            return;
        }
        let is_fresh = |change: &ShellFileChange| {
            change.keys.iter().any(|ck| {
                keys_with_seq
                    .iter()
                    .any(|(k, seq)| k == ck && change.seq <= *seq)
            })
        };
        self.pending.retain(|_, change| !is_fresh(change));
        self.recent_stale.retain(|_, change| !is_fresh(change));
    }

    pub(super) fn record_shell_record(&mut self, record: &ChangeRecord) {
        if record.files.is_empty() || self.observed_keys.is_empty() {
            return;
        }
        let root = Some(record.metadata.workspace_root.as_path());
        for file in &record.files {
            let mut keys = normalize_fs_path_keys(&file.abs_path, None);
            if let Some(moved_from) = file.moved_from.as_deref() {
                keys.extend(normalize_fs_path_keys(Path::new(moved_from), root));
            }
            if !keys.iter().any(|k| self.observed_keys.contains(k)) {
                continue;
            }
            self.seq += 1;
            let seq = self.seq;
            let rel = display_rel_path(&file.rel_path, root);
            let moved_from = file
                .moved_from
                .as_deref()
                .map(|p| display_rel_path(p, root));

            // Update pending (drained on the next cell output).
            let remove_pending = if let Some(existing) = self.pending.get_mut(&rel) {
                existing.merge(record.id.clone(), file.after.clone(), keys.clone(), seq);
                existing.is_net_zero()
            } else {
                let change = ShellFileChange {
                    display_path: rel.clone(),
                    keys: keys.clone(),
                    receipt: MutatedFileReceipt {
                        moved_from: moved_from.clone(),
                        before_id: record.id.clone(),
                        before: file.before.clone(),
                        after_id: record.id.clone(),
                        after: file.after.clone(),
                    },
                    change_ids: vec![record.id.clone()],
                    seq,
                };
                if !change.is_net_zero() {
                    self.pending.insert(rel.clone(), change);
                }
                false
            };
            if remove_pending {
                self.pending.remove(&rel);
            }

            // Update recent_stale (retained until the model re-reads or overwrites the file).
            let updated_stale = if let Some(existing) =
                keys.iter().find_map(|k| self.recent_stale.get(k)).cloned()
            {
                let mut merged = existing;
                merged.display_path = rel;
                merged.merge(record.id.clone(), file.after.clone(), keys.clone(), seq);
                (!merged.is_net_zero()).then_some(merged)
            } else {
                let change = ShellFileChange {
                    display_path: rel,
                    keys: keys.clone(),
                    receipt: MutatedFileReceipt {
                        moved_from,
                        before_id: record.id.clone(),
                        before: file.before.clone(),
                        after_id: record.id.clone(),
                        after: file.after.clone(),
                    },
                    change_ids: vec![record.id.clone()],
                    seq,
                };
                (!change.is_net_zero()).then_some(change)
            };
            self.recent_stale.retain(|k, change| {
                !keys.contains(k) && !change.keys.iter().any(|ck| keys.contains(ck))
            });
            if let Some(stale) = updated_stale {
                for key in &stale.keys {
                    self.recent_stale.insert(key.clone(), stale.clone());
                }
                self.trim_recent_stale();
            }
        }
    }

    fn trim_recent_stale(&mut self) {
        while self.recent_stale.len() > MAX_RECENT_STALE_PATHS {
            let Some(oldest_key) = self
                .recent_stale
                .iter()
                .min_by_key(|(_, change)| change.seq)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.recent_stale.remove(&oldest_key);
        }
    }

    pub(super) fn take_pending(&mut self) -> Vec<ShellFileChange> {
        std::mem::take(&mut self.pending).into_values().collect()
    }

    pub(super) fn take_pending_for_keys(&mut self, keys: &[PathBuf]) -> Vec<ShellFileChange> {
        if keys.is_empty() {
            return Vec::new();
        }
        let matching: Vec<String> = self
            .pending
            .iter()
            .filter_map(|(path, change)| {
                change
                    .keys
                    .iter()
                    .any(|k| keys.contains(k))
                    .then(|| path.clone())
            })
            .collect();
        matching
            .into_iter()
            .filter_map(|path| self.pending.remove(&path))
            .collect()
    }

    pub(super) fn stale_hints_for_keys(&self, keys: &[PathBuf]) -> Vec<ShellFileChange> {
        let mut seen_paths = HashSet::new();
        let mut hints = Vec::new();
        for key in keys {
            let Some(change) = self.recent_stale.get(key) else {
                continue;
            };
            if seen_paths.insert(change.display_path.clone()) {
                hints.push(change.clone());
            }
        }
        hints
    }

    pub(super) fn clear(&mut self) {
        self.observed_keys.clear();
        self.pending.clear();
        self.recent_stale.clear();
        self.seq = 0;
    }
}

pub(super) fn shell_changes_need_store_reads(changes: &[ShellFileChange]) -> bool {
    changes.iter().any(ShellFileChange::needs_store_read)
}

fn format_change_id_list(ids: &[ChangeId]) -> String {
    let shown: Vec<String> = ids
        .iter()
        .take(MAX_DISPLAY_CHANGE_IDS)
        .map(ToString::to_string)
        .collect();
    if ids.len() > MAX_DISPLAY_CHANGE_IDS {
        format!(
            "{},+{}",
            shown.join(","),
            ids.len() - MAX_DISPLAY_CHANGE_IDS
        )
    } else {
        shown.join(",")
    }
}

pub(super) fn render_shell_changes(
    changes: &[ShellFileChange],
    store: Option<&ChangeHistoryStore>,
) -> Option<String> {
    if changes.is_empty() {
        return None;
    }
    let mut ids: Vec<ChangeId> = Vec::new();
    let mut rendered: Vec<(String, String)> = Vec::new();
    for change in changes {
        let Some((sort_key, line)) =
            render_entry(&change.display_path, Some(&change.receipt), store)
        else {
            continue;
        };
        if line.starts_with("unchanged ") {
            continue;
        }
        for id in &change.change_ids {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        rendered.push((sort_key, line));
    }
    if rendered.is_empty() {
        return None;
    }
    rendered.sort();
    let id_list = format_change_id_list(&ids);
    let mut lines: Vec<String> = rendered.into_iter().map(|(_, line)| line).collect();
    if lines.len() == 1 {
        return Some(format!("Shell changed (mchanges:{id_list}): {}", lines[0]));
    }
    if lines.len() > MAX_DISPLAY_FILES {
        let remaining = lines.len() - MAX_DISPLAY_FILES;
        lines.truncate(MAX_DISPLAY_FILES);
        lines.push(format!("... +{remaining} more files"));
    }
    Some(format!(
        "Shell changed (mchanges:{id_list}):\n{}",
        lines.join("\n")
    ))
}

pub(super) fn merge_stale_hints(
    unchanged_hints: Vec<ShellFileChange>,
    live_mutated_hints: Vec<ShellFileChange>,
    pre_write_hints: Vec<ShellFileChange>,
    read_hints: Vec<ShellFileChange>,
) -> Vec<ShellFileChange> {
    let mut seen_paths = HashSet::new();
    let mut merged = Vec::new();
    for change in unchanged_hints
        .into_iter()
        .chain(read_hints)
        .chain(live_mutated_hints)
        .chain(pre_write_hints)
    {
        if seen_paths.insert(change.display_path.clone()) {
            merged.push(change);
        }
    }
    merged
}

fn format_mchanges_hint(ids: &[ChangeId]) -> String {
    if ids.len() <= MAX_DISPLAY_CHANGE_IDS {
        let args = ids
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        format!("... (run mchanges {args} for full diff)")
    } else if let (Some(first), Some(last)) = (ids.first(), ids.last()) {
        format!(
            "... (run mchanges --list {first}..{last} for all {} shell edits)",
            ids.len()
        )
    } else {
        "... (run mchanges --list for full diff)".to_string()
    }
}

fn truncate_diff_line(line: &str, max_chars: usize) -> (String, bool) {
    let mut chars = line.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        (format!("{prefix}..."), true)
    } else {
        (prefix, false)
    }
}

pub(super) fn render_stale_replace_hints(
    hints: &[ShellFileChange],
    store: Option<&ChangeHistoryStore>,
) -> Option<String> {
    if hints.is_empty() {
        return None;
    }
    let mut blocks = Vec::new();
    for change in hints.iter().take(MAX_STALE_HINT_FILES) {
        let id_list = format_change_id_list(&change.change_ids);
        let header = format!(
            "Stale file (mchanges:{id_list}): {} changed by shell since last read",
            change.display_path
        );
        let diff_block = store
            .filter(|_| change.needs_store_read())
            .and_then(|store| {
                let (FileSnapshot::Present(before), FileSnapshot::Present(after)) = (
                    store
                        .read_file_state(&change.receipt.before_id, &change.receipt.before)
                        .ok()?,
                    store
                        .read_file_state(&change.receipt.after_id, &change.receipt.after)
                        .ok()?,
                ) else {
                    return None;
                };
                let before_text = FileSnapshot::decode_text(&before)?;
                let after_text = FileSnapshot::decode_text(&after)?;
                let diff = TextDiff::configure()
                    .deadline(Instant::now() + DIFF_DEADLINE)
                    .diff_lines(before_text, after_text)
                    .unified_diff()
                    .context_radius(1)
                    .to_string();
                let diff_lines: Vec<&str> = diff.lines().collect();
                if diff_lines.is_empty() {
                    return None;
                }
                let mut out_lines = Vec::new();
                let mut total_bytes = 0usize;
                let mut clipped = false;
                for line in diff_lines {
                    if out_lines.len() >= MAX_STALE_DIFF_LINES {
                        clipped = true;
                        break;
                    }
                    let (bounded, line_clipped) =
                        truncate_diff_line(line, MAX_STALE_DIFF_LINE_CHARS);
                    if line_clipped {
                        clipped = true;
                    }
                    let added_bytes = bounded.len() + usize::from(!out_lines.is_empty());
                    if total_bytes + added_bytes > MAX_STALE_DIFF_BYTES {
                        clipped = true;
                        break;
                    }
                    total_bytes += added_bytes;
                    out_lines.push(bounded);
                }
                if clipped {
                    out_lines.push(format_mchanges_hint(&change.change_ids));
                }
                Some(out_lines.join("\n"))
            });
        match diff_block {
            Some(diff) => blocks.push(format!("{header}\n{diff}")),
            None => blocks.push(header),
        }
    }
    (!blocks.is_empty()).then(|| blocks.join("\n"))
}

#[cfg(test)]
#[path = "fs_receipt_tests.rs"]
mod tests;

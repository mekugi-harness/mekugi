mod line_counts;
pub use line_counts::LineCountCache;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt;
use std::fmt::Write as _;
use std::path::Path;
use std::path::PathBuf;

use similar::DiffTag;
use similar::TextDiff;

use crate::error::ChangeHistoryError;
use crate::identity::ChangeId;
use crate::model::ChangeRecord;
use crate::model::ChangeScope;
use crate::model::CoverageStatus;
use crate::model::FileEvidence;
use crate::model::FileSnapshot;
use crate::model::FileState;
use crate::store::ChangeHistoryStore;

/// Per-file statistics and provenance in a composed summary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileDiffStats {
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub change_ids: Vec<ChangeId>,
    pub moved_from: Option<String>,
    pub status: char,
    pub additions: usize,
    pub deletions: usize,
    pub is_binary: bool,
    pub coverage_notes: Vec<String>,
    pub scope: ChangeScope,
}

/// Composed summary across one or more [`ChangeRecord`]s.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ComposedSummary {
    pub ids: Vec<ChangeId>,
    pub files: Vec<FileDiffStats>,
    pub total_additions: usize,
    pub total_deletions: usize,
}

/// Composed diff across one or more [`ChangeRecord`]s.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ComposedFileDiff {
    pub unified_diff: String,
    pub stats: FileDiffStats,
}

pub(crate) struct ComposedFileTransition<T = FileSnapshot> {
    pub(crate) rel_path: String,
    pub(crate) abs_path: PathBuf,
    pub(crate) moved_from: Option<String>,
    pub(crate) before: T,
    pub(crate) after: T,
    pub(crate) coverage_notes: Vec<String>,
    pub(crate) scope: ChangeScope,
    change_ids: Vec<ChangeId>,
}

impl<T: Eq> ComposedFileTransition<T> {
    fn has_change(&self) -> bool {
        self.before != self.after || self.moved_from.is_some() || !self.coverage_notes.is_empty()
    }
}

pub(crate) fn normalize_filter_path(path: &str) -> String {
    let trimmed = path.trim().trim_start_matches("./");
    trimmed.replace('\\', "/")
}

pub(crate) fn path_matches_filters(rel_path: &str, filters: &[String]) -> bool {
    if filters.is_empty() {
        return true;
    }
    let norm_rel = normalize_filter_path(rel_path);
    filters.iter().any(|filter| {
        let norm_filter = normalize_filter_path(filter);
        let norm_filter = norm_filter.trim_end_matches('/');
        norm_rel == norm_filter
            || norm_rel
                .strip_prefix(norm_filter)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

pub fn normalize_abs_path(path: &Path) -> PathBuf {
    codex_utils_absolute_path::lexically_normalize_path(path)
}

/// Resolve user-supplied path_filters into exact normalized absolute paths,
/// expanding rename counterparts (including chains) within each record's own
/// workspace root so a rename in pkg/a never matches a same-named file in pkg/b.
fn select_matching_abs_paths(
    records: &[&ChangeRecord],
    path_filters: &[String],
) -> Option<BTreeSet<PathBuf>> {
    if path_filters.is_empty() {
        return None;
    }
    let mut matched = BTreeSet::new();
    for record in records {
        for file in &record.files {
            let dest_abs = normalize_abs_path(&file.abs_path);
            if path_matches_filters(&file.rel_path, path_filters) {
                matched.insert(dest_abs.clone());
            }
            if let Some(from) = file.moved_from.as_deref()
                && path_matches_filters(from, path_filters)
            {
                matched.insert(dest_abs);
                matched.insert(normalize_abs_path(
                    &record.metadata.workspace_root.join(from),
                ));
            }
        }
    }
    loop {
        let mut added = false;
        for record in records {
            for file in &record.files {
                let Some(from) = file.moved_from.as_deref() else {
                    continue;
                };
                let dest_abs = normalize_abs_path(&file.abs_path);
                let src_abs = normalize_abs_path(&record.metadata.workspace_root.join(from));
                if (matched.contains(&dest_abs) && matched.insert(src_abs.clone()))
                    || (matched.contains(&src_abs) && matched.insert(dest_abs))
                {
                    added = true;
                }
            }
        }
        if !added {
            break;
        }
    }
    Some(matched)
}

enum CompositionMode<'a> {
    StrictRead,
    Review(&'a mut dyn FnMut(ChangeHistoryError)),
    Mutation,
}

pub(crate) fn compose_mutation_transitions(
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
    path_filters: &[String],
) -> Result<Vec<ComposedFileTransition>, ChangeHistoryError> {
    compose_transitions(store, records, path_filters, CompositionMode::Mutation)
}

fn compose_transitions(
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
    path_filters: &[String],
    mode: CompositionMode<'_>,
) -> Result<Vec<ComposedFileTransition>, ChangeHistoryError> {
    let mutation = matches!(mode, CompositionMode::Mutation);
    fold_transitions(records, path_filters, mode, |record, file| {
        let before = store.read_file_state(&record.id, &file.before)?;
        let after = store.read_file_state(&record.id, &file.after)?;
        Ok(
            (mutation || !(before.is_binary_snapshot() || after.is_binary_snapshot()))
                .then_some((before, after)),
        )
    })
}

fn fold_transitions<'a, T: Eq>(
    records: &'a [ChangeRecord],
    path_filters: &[String],
    mut mode: CompositionMode<'_>,
    mut states: impl FnMut(
        &ChangeRecord,
        &'a FileEvidence,
    ) -> Result<Option<(T, T)>, ChangeHistoryError>,
) -> Result<Vec<ComposedFileTransition<T>>, ChangeHistoryError> {
    let require_continuity = matches!(mode, CompositionMode::Mutation);
    let mut ordered: Vec<&ChangeRecord> = records.iter().collect();
    ordered.sort_by_key(|r| r.sequence);
    let matched_abs = select_matching_abs_paths(&ordered, path_filters);

    let mut by_path: BTreeMap<PathBuf, (u64, ComposedFileTransition<T>)> = BTreeMap::new();
    for record in ordered {
        for file in &record.files {
            if !require_continuity && file.is_binary() {
                continue;
            }
            let key = normalize_abs_path(&file.abs_path);
            if let Some(allowed) = &matched_abs
                && !allowed.contains(&key)
            {
                continue;
            }
            let (before, after) = match states(record, file) {
                Ok(Some(pair)) => pair,
                Ok(None) => continue,
                Err(err) => match &mut mode {
                    CompositionMode::Review(report) => {
                        report(err);
                        continue;
                    }
                    CompositionMode::StrictRead | CompositionMode::Mutation => return Err(err),
                },
            };
            let note = match &file.coverage {
                CoverageStatus::Complete => None,
                CoverageStatus::Partial { reason } => {
                    Some(format!("{}: partial ({reason})", record.id))
                }
                CoverageStatus::MissingBaseline { reason } => {
                    Some(format!("{}: missing baseline ({reason})", record.id))
                }
            };
            if let Some((last_seq, existing)) = by_path.get_mut(&key) {
                if *last_seq == record.sequence {
                    // Duplicate path spelling within the same record: coalesce without
                    // treating the two snapshots as sequential edits.
                    if let Some(note) = note {
                        existing.coverage_notes.push(note);
                    }
                    continue;
                }
                if existing.after != before {
                    if require_continuity {
                        return Err(ChangeHistoryError::DriftConflict {
                            path: file.abs_path.clone(),
                            reason: format!(
                                "discontinuous selection for `{}`: skipped intermediate edits before `{}`",
                                file.rel_path, record.id
                            ),
                        });
                    }
                    existing.coverage_notes.push(format!(
                        "{}: discontinuous baseline (unobserved write before this change)",
                        record.id
                    ));
                }
                *last_seq = record.sequence;
                existing.change_ids.push(record.id.clone());
                existing.after = after;
                existing.rel_path = file.rel_path.clone();
                existing.abs_path = file.abs_path.clone();
                if existing.moved_from.is_none() {
                    existing.moved_from = file.moved_from.clone();
                }
                if let Some(note) = note {
                    existing.coverage_notes.push(note);
                }
            } else {
                let mut coverage_notes = Vec::new();
                if let Some(note) = note {
                    coverage_notes.push(note);
                }
                by_path.insert(
                    key,
                    (
                        record.sequence,
                        ComposedFileTransition {
                            rel_path: file.rel_path.clone(),
                            abs_path: file.abs_path.clone(),
                            moved_from: file.moved_from.clone(),
                            before,
                            after,
                            coverage_notes,
                            scope: file.scope,
                            change_ids: vec![record.id.clone()],
                        },
                    ),
                );
            }
        }
    }

    Ok(by_path.into_values().map(|(_, tr)| tr).collect())
}

/// Compose unified diffs across `records` (in capture order), optionally filtered by `path_filters`.
pub fn compose_diff(
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
    path_filters: &[String],
) -> Result<Vec<ComposedFileDiff>, ChangeHistoryError> {
    compose_diffs(store, records, path_filters, CompositionMode::StrictRead)
}

/// Compose diffs with the readable file evidence, reporting each unreadable transition.
pub fn compose_review_diff(
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
    path_filters: &[String],
    report: &mut dyn FnMut(ChangeHistoryError),
) -> Result<Vec<ComposedFileDiff>, ChangeHistoryError> {
    compose_diffs(
        store,
        records,
        path_filters,
        CompositionMode::Review(report),
    )
}

fn compose_diffs(
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
    path_filters: &[String],
    mode: CompositionMode<'_>,
) -> Result<Vec<ComposedFileDiff>, ChangeHistoryError> {
    Ok(compose_changed_files(store, records, path_filters, mode)?
        .map(ComposedFileTransition::into_diff)
        .collect())
}

/// Reviewable files within one capture, in the same order as its composed diff.
/// Group equivalent path spellings without reading any snapshot bytes.
pub fn captured_diff_files(record: &ChangeRecord) -> impl Iterator<Item = Vec<&FileEvidence>> {
    let mut by_path = BTreeMap::<_, Vec<_>>::new();
    for file in &record.files {
        if file.is_binary() {
            continue;
        }
        by_path
            .entry(normalize_abs_path(&file.abs_path))
            .or_default()
            .push(file);
    }
    by_path.into_values().filter(|files| {
        let first = files[0];
        first.before != first.after
            || first.moved_from.is_some()
            || files.iter().any(|file| !file.coverage.is_complete())
    })
}

/// Render a UTF-8 range of one captured file's patch in a single diff pass,
/// charging each written character against `max_budget` via `char_cost`.
/// The returned cursor is a raw UTF-8 byte offset in that patch.
pub fn captured_diff_range_by(
    store: &ChangeHistoryStore,
    record: &ChangeRecord,
    files: &[&FileEvidence],
    offset: usize,
    max_budget: usize,
    char_cost: impl Fn(char) -> usize,
) -> Result<Option<(ComposedFileDiff, Option<usize>)>, ChangeHistoryError> {
    let Some(transition) = captured_file_transition(store, record, files)? else {
        return Ok(None);
    };
    let mut output = BudgetedDiffRange {
        text: String::new(),
        skip: offset,
        remaining: max_budget,
        char_cost,
    };
    let diff = transition.text_diff();
    let stopped = write_transition_diff(&mut output, &transition, diff.as_ref()).is_err();
    let text_counts = diff.as_ref().map(count_lines);
    if output.skip != 0 || (offset != 0 && output.text.is_empty()) {
        return Ok(None);
    }
    let next = stopped.then_some(offset + output.text.len());
    Ok(Some((
        ComposedFileDiff {
            unified_diff: output.text,
            stats: transition.into_stats(text_counts),
        },
        next,
    )))
}

/// Compute a captured file's status and line counts without rendering patch text.
pub fn captured_file_stats(
    store: &ChangeHistoryStore,
    record: &ChangeRecord,
    files: &[&FileEvidence],
) -> Result<Option<FileDiffStats>, ChangeHistoryError> {
    Ok(
        captured_file_transition(store, record, files)?.map(|transition| {
            let counts = transition.text_diff().as_ref().map(count_lines);
            transition.into_stats(counts)
        }),
    )
}

fn captured_file_transition(
    store: &ChangeHistoryStore,
    record: &ChangeRecord,
    files: &[&FileEvidence],
) -> Result<Option<ComposedFileTransition>, ChangeHistoryError> {
    let selected = ChangeRecord {
        schema_version: record.schema_version,
        id: record.id.clone(),
        sequence: record.sequence,
        recorded_at_ms: record.recorded_at_ms,
        metadata: record.metadata.clone(),
        files: files.iter().map(|file| (*file).clone()).collect(),
    };
    let transition = compose_changed_files(
        store,
        std::slice::from_ref(&selected),
        &[],
        CompositionMode::StrictRead,
    )?
    .next();
    Ok(transition)
}

/// Compute a composed summary across `records`, optionally filtered by `path_filters`.
pub fn compose_summary(
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
    path_filters: &[String],
) -> Result<ComposedSummary, ChangeHistoryError> {
    compose_summary_with_mode(store, records, path_filters, CompositionMode::StrictRead)
}

/// Summarize readable file evidence, reporting each unreadable transition.
pub fn compose_review_summary(
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
    path_filters: &[String],
    report: &mut dyn FnMut(ChangeHistoryError),
) -> Result<ComposedSummary, ChangeHistoryError> {
    compose_summary_with_mode(
        store,
        records,
        path_filters,
        CompositionMode::Review(report),
    )
}

fn compose_summary_with_mode(
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
    path_filters: &[String],
    mode: CompositionMode<'_>,
) -> Result<ComposedSummary, ChangeHistoryError> {
    let files: Vec<_> = compose_changed_files(store, records, path_filters, mode)?
        .map(|tr| {
            let text_counts = tr.text_diff().as_ref().map(count_lines);
            tr.into_stats(text_counts)
        })
        .collect();
    let total_additions = files.iter().map(|file| file.additions).sum();
    let total_deletions = files.iter().map(|file| file.deletions).sum();
    let ids = records.iter().map(|r| r.id.clone()).collect();
    Ok(ComposedSummary {
        ids,
        files,
        total_additions,
        total_deletions,
    })
}

fn compose_changed_files(
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
    path_filters: &[String],
    mode: CompositionMode<'_>,
) -> Result<impl Iterator<Item = ComposedFileTransition>, ChangeHistoryError> {
    Ok(compose_transitions(store, records, path_filters, mode)?
        .into_iter()
        .filter(ComposedFileTransition::has_change))
}

/// Render chronological per-record history (including diagnostic records and exit codes).
pub fn render_history(records: &[ChangeRecord], path_filters: &[String]) -> String {
    let mut ordered: Vec<&ChangeRecord> = records.iter().collect();
    ordered.sort_by_key(|r| r.sequence);
    let matched_abs = select_matching_abs_paths(&ordered, path_filters);

    let mut out = String::new();
    for record in ordered {
        let matched_files: Vec<_> = record
            .files
            .iter()
            .filter(|f| {
                !f.is_binary()
                    && match &matched_abs {
                        Some(allowed) => allowed.contains(&normalize_abs_path(&f.abs_path)),
                        None => true,
                    }
            })
            .collect();
        if matched_files.is_empty() {
            continue;
        }
        let exit_str = match record.metadata.exit_code {
            Some(code) => format!(" exit={code}"),
            None => String::new(),
        };
        let _ = writeln!(
            &mut out,
            "{} [{}] thread={} call={}{}",
            record.id,
            record.metadata.source_kind.label(),
            record.metadata.thread_id,
            record.metadata.call_id,
            exit_str
        );
        if let Some(summary) = &record.metadata.summary {
            let _ = writeln!(&mut out, "  summary: {summary}");
        }
        for file in matched_files {
            let coverage_suffix = match &file.coverage {
                CoverageStatus::Complete => String::new(),
                CoverageStatus::Partial { reason } => format!(" [partial: {reason}]"),
                CoverageStatus::MissingBaseline { reason } => {
                    format!(" [missing baseline: {reason}]")
                }
            };
            let _ = writeln!(
                &mut out,
                "  {:?} {}{}",
                file.kind, file.rel_path, coverage_suffix
            );
        }
    }
    out
}

/// Project an apply-patch move's two durable path effects into a logical
/// move for Saved Diff. Operation receipts and mutations keep the raw effects.
pub fn normalize_review_moves(record: &mut ChangeRecord) {
    if !record.files.iter().any(|file| file.moved_from.is_some()) {
        return;
    }
    let mut deleted: BTreeMap<_, _> = record
        .files
        .iter()
        .enumerate()
        .filter_map(|(index, file)| {
            matches!(
                (&file.before, &file.after),
                (FileState::Present { .. }, FileState::Missing)
            )
            .then(|| (normalize_abs_path(&file.abs_path), index))
        })
        .collect();
    let mut consumed = BTreeSet::new();
    for index in 0..record.files.len() {
        let destination = &record.files[index];
        let Some(from) = &destination.moved_from else {
            continue;
        };
        let Some(source) = deleted.remove(&normalize_abs_path(
            &record.metadata.workspace_root.join(from),
        )) else {
            continue;
        };
        let old = &record.files[source];
        if !matches!(destination.before, FileState::Missing) || destination.scope != old.scope {
            // Overwriting a destination changes its own baseline as well as
            // deleting the source. Keep both effects, also across scopes.
            let destination = &mut record.files[index];
            destination.kind = if matches!(destination.before, FileState::Missing) {
                crate::FileChangeKind::Add
            } else {
                crate::FileChangeKind::Modify
            };
            destination.moved_from = None;
            continue;
        }
        let before = old.before.clone();
        let coverage = old.coverage.clone().merge(destination.coverage.clone());
        let destination = &mut record.files[index];
        destination.before = before;
        destination.coverage = coverage;
        consumed.insert(source);
    }
    let mut index = 0;
    record.files.retain(|_| {
        let keep = !consumed.contains(&index);
        index += 1;
        keep
    });
}

/// Net workspace line totals across callers. Follow moves before comparing each
/// file's first and last captured endpoints; intermediate blobs and patch text
/// are unnecessary. A missing baseline makes the overall total unknown.
#[derive(Default)]
pub struct WorkspaceLineTotals {
    pub files: usize,
    pub additions: usize,
    pub deletions: usize,
    pub incomplete: bool,
}

/// The earliest and latest endpoint for a logical file, plus the provenance
/// and coverage of every selected capture between them. A move follows the
/// live source, not another file that later reuses the same name.
struct FileEndpoints<'a> {
    first: &'a FileEvidence,
    first_id: &'a ChangeId,
    first_path: PathBuf,
    first_rel_path: &'a str,
    last: &'a FileEvidence,
    last_id: &'a ChangeId,
    change_ids: Vec<ChangeId>,
    coverage_notes: Vec<String>,
}

impl FileEndpoints<'_> {
    fn moved(&self) -> bool {
        !matches!(self.first.before, FileState::Missing)
            && !matches!(self.last.after, FileState::Missing)
            && self.first_path != normalize_abs_path(&self.last.abs_path)
    }

    fn has_change(&self) -> bool {
        self.first.before != self.last.after || self.moved() || !self.coverage_notes.is_empty()
    }

    fn load(
        self,
        store: &ChangeHistoryStore,
    ) -> Result<ComposedFileTransition, ChangeHistoryError> {
        let moved_from = self.moved().then(|| self.first_rel_path.to_owned());
        let (rel_path, abs_path) = if matches!(self.last.after, FileState::Missing) {
            (self.first_rel_path.to_owned(), self.first_path)
        } else {
            (self.last.rel_path.clone(), self.last.abs_path.clone())
        };
        Ok(ComposedFileTransition {
            rel_path,
            abs_path,
            moved_from,
            before: store.read_file_state(self.first_id, &self.first.before)?,
            after: store.read_file_state(self.last_id, &self.last.after)?,
            change_ids: self.change_ids,
            coverage_notes: self.coverage_notes,
            scope: self.last.scope,
        })
    }
}

fn file_endpoints<'a>(
    records: impl IntoIterator<Item = &'a ChangeRecord>,
    scope: Option<ChangeScope>,
) -> Vec<FileEndpoints<'a>> {
    let mut current = BTreeMap::<PathBuf, usize>::new();
    let mut deleted = BTreeMap::<PathBuf, usize>::new();
    let mut files = Vec::<FileEndpoints<'_>>::new();
    // The store loads records in capture order. Match file-group navigation:
    // a recreation continues a deletion; reusing a move source starts a file.
    for record in records {
        for evidence in captured_diff_files(record) {
            let file = evidence[0];
            if scope.is_some_and(|scope| file.scope != scope) {
                continue;
            }
            let destination = normalize_abs_path(&file.abs_path);
            let source = file.moved_from.as_ref().map_or_else(
                || destination.clone(),
                |from| normalize_abs_path(&record.metadata.workspace_root.join(from)),
            );
            let previous = if matches!(file.before, FileState::Missing) {
                deleted.remove(&source).or_else(|| current.remove(&source))
            } else {
                current.remove(&source)
            };
            let index = if let Some(index) = previous {
                if files[index].last.after != file.before {
                    files[index].coverage_notes.push(format!(
                        "{}: discontinuous baseline (unobserved write before this change)",
                        record.id
                    ));
                }
                files[index].last = file;
                files[index].last_id = &record.id;
                index
            } else {
                files.push(FileEndpoints {
                    first: file,
                    first_id: &record.id,
                    first_path: source,
                    first_rel_path: file.moved_from.as_deref().unwrap_or(&file.rel_path),
                    last: file,
                    last_id: &record.id,
                    change_ids: Vec::new(),
                    coverage_notes: Vec::new(),
                });
                files.len() - 1
            };
            let group = &mut files[index];
            if group.change_ids.last() != Some(&record.id) {
                group.change_ids.push(record.id.clone());
            }
            group
                .coverage_notes
                .extend(evidence.iter().filter_map(|file| match &file.coverage {
                    CoverageStatus::Complete => None,
                    CoverageStatus::MissingBaseline { reason } => {
                        Some(format!("{}: missing baseline ({reason})", record.id))
                    }
                    CoverageStatus::Partial { reason } => {
                        Some(format!("{}: partial ({reason})", record.id))
                    }
                }));
            if matches!(file.after, FileState::Missing) {
                deleted.insert(destination, index);
            } else {
                deleted.remove(&destination);
                current.insert(destination, index);
            }
        }
    }
    files
}

/// Compose the net review of already-selected capture paths. Compare durable
/// identities for continuity; load blob contents only for surviving endpoints.
pub fn compose_endpoint_diff(
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
) -> Result<Vec<ComposedFileDiff>, ChangeHistoryError> {
    file_endpoints(records, None)
        .into_iter()
        .filter(FileEndpoints::has_change)
        .map(|group| group.load(store).map(ComposedFileTransition::into_diff))
        .collect()
}

pub fn workspace_line_totals(
    cache: &LineCountCache,
    store: &ChangeHistoryStore,
    records: &[ChangeRecord],
) -> Result<WorkspaceLineTotals, ChangeHistoryError> {
    let normalized: Vec<_> = records
        .iter()
        .map(|record| {
            if record.files.iter().any(|file| file.moved_from.is_some()) {
                let mut logical = record.clone();
                normalize_review_moves(&mut logical);
                std::borrow::Cow::Owned(logical)
            } else {
                std::borrow::Cow::Borrowed(record)
            }
        })
        .collect();
    let files = file_endpoints(
        normalized.iter().map(|record| record.as_ref()),
        Some(ChangeScope::Workspace),
    );
    let mut totals = WorkspaceLineTotals {
        files: files.iter().filter(|group| group.has_change()).count(),
        incomplete: files.iter().any(|group| !group.coverage_notes.is_empty()),
        ..Default::default()
    };
    if !totals.incomplete {
        for file in files {
            if file.first.before == file.last.after {
                continue;
            }
            let line_counts::PairStats::Counted { added, removed } = cache.inspect(
                store,
                file.first_id,
                &file.first.before,
                file.last_id,
                &file.last.after,
                line_counts::Inspect::CountLines,
            )?
            else {
                totals.incomplete = true;
                break;
            };
            totals.additions += added;
            totals.deletions += removed;
        }
    }
    Ok(totals)
}

fn snapshot_text_diff<'a>(
    before: &'a FileSnapshot,
    after: &'a FileSnapshot,
) -> Option<TextDiff<'a, 'a, 'a, str>> {
    fn text(snapshot: &FileSnapshot) -> Option<&str> {
        match snapshot {
            FileSnapshot::Missing => Some(""),
            FileSnapshot::Present(bytes) => FileSnapshot::decode_text(bytes),
        }
    }
    Some(TextDiff::from_lines(text(before)?, text(after)?))
}

impl ComposedFileTransition {
    fn text_diff(&self) -> Option<TextDiff<'_, '_, '_, str>> {
        snapshot_text_diff(&self.before, &self.after)
    }

    fn into_diff(self) -> ComposedFileDiff {
        let diff = self.text_diff();
        let unified_diff = render_transition_diff(&self, diff.as_ref());
        let counts = diff.as_ref().map(count_lines);
        ComposedFileDiff {
            unified_diff,
            stats: self.into_stats(counts),
        }
    }

    fn into_stats(self, text_counts: Option<(usize, usize)>) -> FileDiffStats {
        let status = if self.moved_from.is_some() {
            'R'
        } else {
            match (&self.before, &self.after) {
                (FileSnapshot::Missing, FileSnapshot::Present(_)) => 'A',
                (FileSnapshot::Present(_), FileSnapshot::Missing) => 'D',
                (FileSnapshot::Present(_), FileSnapshot::Present(_))
                | (FileSnapshot::Missing, FileSnapshot::Missing) => 'M',
            }
        };
        let (additions, deletions) = text_counts.unwrap_or_default();
        FileDiffStats {
            rel_path: self.rel_path,
            abs_path: self.abs_path,
            change_ids: self.change_ids,
            moved_from: self.moved_from,
            status,
            additions,
            deletions,
            is_binary: text_counts.is_none(),
            coverage_notes: self.coverage_notes,
            scope: self.scope,
        }
    }
}

fn count_lines(diff: &TextDiff<'_, '_, '_, str>) -> (usize, usize) {
    let mut additions = 0;
    let mut deletions = 0;
    for op in diff.ops() {
        let (tag, old, new) = op.as_tag_tuple();
        if tag != DiffTag::Equal {
            additions += new.len();
            deletions += old.len();
        }
    }
    (additions, deletions)
}

fn render_transition_diff<'a>(
    tr: &ComposedFileTransition,
    diff: Option<&'a TextDiff<'a, 'a, 'a, str>>,
) -> String {
    let mut out = String::new();
    let _ = write_transition_diff(&mut out, tr, diff);
    out
}

fn write_transition_diff<'a>(
    out: &mut impl fmt::Write,
    tr: &ComposedFileTransition,
    diff: Option<&'a TextDiff<'a, 'a, 'a, str>>,
) -> fmt::Result {
    let from_header = tr.moved_from.as_deref().unwrap_or(tr.rel_path.as_str());
    writeln!(out, "diff --git a/{from_header} b/{}", tr.rel_path)?;
    if let Some(from) = &tr.moved_from {
        writeln!(out, "rename from {from}")?;
        writeln!(out, "rename to {}", tr.rel_path)?;
    }
    for note in &tr.coverage_notes {
        writeln!(out, "# coverage: {note}")?;
    }

    if let Some(diff) = diff {
        write_text_hunks(
            out,
            diff,
            matches!(tr.before, FileSnapshot::Present(_)).then_some(from_header),
            matches!(tr.after, FileSnapshot::Present(_)).then_some(tr.rel_path.as_str()),
        )
    } else {
        let old_label = match &tr.before {
            FileSnapshot::Missing => "/dev/null".to_string(),
            FileSnapshot::Present(_) => format!("a/{from_header}"),
        };
        let new_label = match &tr.after {
            FileSnapshot::Missing => "/dev/null".to_string(),
            FileSnapshot::Present(_) => format!("b/{}", tr.rel_path),
        };
        writeln!(out, "Binary files {old_label} and {new_label} differ")
    }
}

struct BudgetedDiffRange<F> {
    text: String,
    skip: usize,
    remaining: usize,
    char_cost: F,
}

impl<F: Fn(char) -> usize> fmt::Write for BudgetedDiffRange<F> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        if self.skip >= value.len() {
            self.skip -= value.len();
            return Ok(());
        }
        let value = value.get(self.skip..).ok_or(fmt::Error)?;
        self.skip = 0;
        let mut take = 0;
        for (idx, ch) in value.char_indices() {
            let cost = (self.char_cost)(ch);
            if cost > self.remaining {
                self.text.push_str(&value[..take]);
                return Err(fmt::Error);
            }
            self.remaining -= cost;
            take = idx + ch.len_utf8();
        }
        self.text.push_str(value);
        Ok(())
    }
}

fn write_text_hunks<'a>(
    out: &mut impl fmt::Write,
    diff: &'a TextDiff<'a, 'a, 'a, str>,
    from: Option<&str>,
    to: Option<&str>,
) -> fmt::Result {
    let old_header = from.map_or_else(|| "/dev/null".to_string(), |path| format!("a/{path}"));
    let new_header = to.map_or_else(|| "/dev/null".to_string(), |path| format!("b/{path}"));
    write!(
        out,
        "{}",
        diff.unified_diff()
            .context_radius(3)
            .header(&old_header, &new_header)
    )
}

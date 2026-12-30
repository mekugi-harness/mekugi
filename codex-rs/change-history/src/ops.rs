mod entries;

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use crate::CapturedEvidence;
use crate::ChangeScope;
use crate::EntryKind;
use crate::FileChangeKind;
use crate::FileEvidence;
use crate::FileState;
use crate::diff::ComposedFileTransition;
use crate::diff::compose_mutation_transitions;
use crate::error::ChangeHistoryError;
use crate::identity::ChangeId;
use crate::model::ChangeMetadata;
use crate::model::ChangeRecord;
use crate::model::ChangeSourceKind;
use crate::model::CoverageStatus;
use crate::store::ChangeHistoryStore;
use entries::{conflict, storage};

// Resolve the closest checkout, not just any recorded ancestor. A newly
// nested checkout must not inherit permission to undo edits in its parent.
#[derive(Default)]
struct LiveCheckouts(BTreeMap<PathBuf, Option<crate::model::CheckoutIdentity>>);

impl LiveCheckouts {
    fn verify(
        &mut self,
        path: &Path,
        expected: Option<&BTreeMap<PathBuf, crate::model::CheckoutIdentity>>,
    ) -> Result<(), ChangeHistoryError> {
        let Some(expected) = expected else {
            return Err(conflict(
                path,
                "no original checkout information in legacy history",
            ));
        };
        for dir in path.ancestors().skip(1) {
            if !self.0.contains_key(dir) {
                let current = match crate::model::CheckoutIdentity::read(dir) {
                    Ok(identity) => Some(identity),
                    Err(err) if err.kind() == io::ErrorKind::NotFound => None,
                    Err(err) => return Err(conflict(dir, err.to_string())),
                };
                self.0.insert(dir.to_owned(), current);
            }
            let live = self.0[dir].as_ref();
            if live != expected.get(dir) {
                return Err(conflict(
                    dir,
                    "original checkout is missing or has been replaced",
                ));
            }
            if live.is_some() {
                break;
            }
        }
        Ok(())
    }
}

/// Direction for mutating the workspace from retained change evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MutationDirection {
    /// Undo selected changes (latest-first).
    Revert,
    /// Reapply selected changes (capture-order).
    Apply,
}

/// Result of a successful `revert` or `apply` operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MutationOutcome {
    /// The newly persisted change record capturing this revert/apply.
    pub recorded: Option<ChangeRecord>,
    /// Workspace-relative paths written or deleted.
    pub affected_paths: Vec<String>,
}

struct MutationPlan {
    writes: Vec<PlannedWrite>,
    shell_roots: BTreeMap<PathBuf, crate::model::ShellRoot>,
}

struct PlannedWrite {
    rel_path: String,
    abs_path: PathBuf,
    live_before: FileState,
    target_after: FileState,
    scope: ChangeScope,
    id: String,
}

impl ChangeHistoryStore {
    /// Check that the same evidence and live workspace state used by a mutation can
    /// be resolved without writing any files.
    pub fn validate_workspace_mutation(
        &self,
        direction: MutationDirection,
        records: &[ChangeRecord],
    ) -> Result<(), ChangeHistoryError> {
        self.plan_workspace_mutation(direction, records, &[])?;
        Ok(())
    }

    /// Revert or reapply the selected `ids` (optionally scoped to `path_filters`).
    ///
    /// All referenced records and blobs are verified and all target files are
    /// merged/validated in memory before any file is written to disk. On drift,
    /// missing evidence, or corrupt evidence, fails explicitly without writing
    /// conflict markers or partially mutating the workspace.
    pub fn mutate_workspace(
        &self,
        direction: MutationDirection,
        ids: &[ChangeId],
        path_filters: &[String],
        actor_thread_id: &str,
        actor_session_id: &str,
    ) -> Result<MutationOutcome, ChangeHistoryError> {
        let records = self.load_records(ids)?;
        self.mutate_workspace_records_with_ids(
            direction,
            &records,
            ids,
            path_filters,
            actor_thread_id,
            actor_session_id,
        )
    }

    /// Revert or reapply already-loaded (and optionally filtered) `records`.
    ///
    /// Callers such as thread rewind use this so `validate_workspace_mutation`
    /// and workspace mutation operate on the exact same filtered `ChangeRecord`
    /// slice without reloading excluded file evidence from disk.
    pub fn mutate_workspace_records(
        &self,
        direction: MutationDirection,
        records: &[ChangeRecord],
        path_filters: &[String],
        actor_thread_id: &str,
        actor_session_id: &str,
    ) -> Result<MutationOutcome, ChangeHistoryError> {
        if records.is_empty() {
            return Err(ChangeHistoryError::EmptySelection);
        }
        let ids: Vec<ChangeId> = records.iter().map(|record| record.id.clone()).collect();
        self.mutate_workspace_records_with_ids(
            direction,
            records,
            &ids,
            path_filters,
            actor_thread_id,
            actor_session_id,
        )
    }

    fn mutate_workspace_records_with_ids(
        &self,
        direction: MutationDirection,
        records: &[ChangeRecord],
        ids: &[ChangeId],
        path_filters: &[String],
        actor_thread_id: &str,
        actor_session_id: &str,
    ) -> Result<MutationOutcome, ChangeHistoryError> {
        let workspace_root = records
            .last()
            .map(|r| r.metadata.workspace_root.clone())
            .unwrap_or_else(|| PathBuf::from("."));
        let MutationPlan {
            writes: planned,
            shell_roots,
        } = self.plan_workspace_mutation(direction, records, path_filters)?;

        if planned.is_empty() {
            return Ok(MutationOutcome {
                recorded: None,
                affected_paths: vec![],
            });
        }
        let source_kind = match direction {
            MutationDirection::Revert => ChangeSourceKind::MchangesRevert,
            MutationDirection::Apply => ChangeSourceKind::MchangesApply,
        };
        let id_list = ids
            .iter()
            .map(ChangeId::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        let verb = match direction {
            MutationDirection::Revert => "revert",
            MutationDirection::Apply => "apply",
        };
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let recorded = self.install_plan(&planned, || {
            let files = planned
                .iter()
                .map(|write| FileEvidence {
                    rel_path: write.rel_path.clone(),
                    abs_path: write.abs_path.clone(),
                    moved_from: None,
                    kind: FileChangeKind::from_endpoints(&write.live_before, &write.target_after),
                    before: write.live_before.clone(),
                    after: write.target_after.clone(),
                    coverage: CoverageStatus::Complete,
                    scope: write.scope,
                })
                .collect();
            let mut evidence = CapturedEvidence::new(files, None, Vec::new());
            evidence.shell_roots = shell_roots;
            self.record_captured(
                ChangeMetadata {
                    thread_id: actor_thread_id.to_string(),
                    session_id: actor_session_id.to_string(),
                    turn_id: String::new(),
                    call_id: String::new(),
                    author: None,
                    source_kind,
                    workspace_root,
                    created_at,
                    exit_code: Some(0),
                    summary: Some(format!("mchanges {verb} {id_list}")),
                },
                evidence,
                None,
            )
        })?;
        Ok(MutationOutcome {
            recorded: Some(recorded),
            affected_paths: planned.into_iter().map(|write| write.rel_path).collect(),
        })
    }

    /// Undo one unpublished executor operation, including both sides of a
    /// rename. A cell unwinds these latest first. Never allocate a history ID
    /// or infer a missing parent that the operation did not itself change.
    pub fn rollback_captured(&self, evidence: &CapturedEvidence) -> Result<(), ChangeHistoryError> {
        if let Some(detail) = &evidence.incomplete {
            return Err(ChangeHistoryError::MissingEvidence {
                id: "fs rollback".into(),
                detail: detail.clone(),
            });
        }
        let mut transitions = Vec::with_capacity(evidence.files.len());
        let mut live = LiveCheckouts::default();
        for file in &evidence.files {
            live.verify(&file.abs_path, evidence.checkouts.as_ref())?;
            if !file.coverage.is_complete()
                || matches!(file.before, FileState::Unknown)
                || matches!(file.after, FileState::Unknown)
            {
                return Err(conflict(
                    &file.abs_path,
                    "incomplete filesystem observation",
                ));
            }
            transitions.push(ComposedFileTransition {
                abs_path: file.abs_path.clone(),
                rel_path: file.rel_path.clone(),
                moved_from: None,
                scope: file.scope,
                before: file.before.clone(),
                after: file.after.clone(),
                coverage_notes: Vec::new(),
                change_ids: Vec::new(),
            });
        }
        transitions.sort_by(|a, b| a.abs_path.cmp(&b.abs_path));
        let plan = self.plan_transitions(MutationDirection::Revert, transitions, &[])?;
        self.install_plan(&plan, || Ok(()))
    }

    fn install_plan<T>(
        &self,
        planned: &[PlannedWrite],
        publish: impl FnOnce() -> Result<T, ChangeHistoryError>,
    ) -> Result<T, ChangeHistoryError> {
        let steps = install_steps(planned);
        let mut written = 0;
        let result = (|| {
            for step in &steps {
                self.install(
                    &step.write.id,
                    &step.write.abs_path,
                    &step.before,
                    &step.after,
                )?;
                written += 1;
            }
            publish()
        })();
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                let mut failures = Vec::new();
                for step in steps[..written].iter().rev() {
                    let path = &step.write.abs_path;
                    let restored = (|| {
                        let live = self.live_entry(path)?;
                        let restore = self.resolve_entry(
                            &step.write.id,
                            path,
                            &step.after,
                            &step.before,
                            &live,
                        )?;
                        self.install(&step.write.id, path, &live, &restore)
                    })();
                    if let Err(err) = restored {
                        failures.push(err.to_string());
                    }
                }
                if failures.is_empty() {
                    Err(error)
                } else {
                    Err(ChangeHistoryError::Storage(format!(
                        "{error}; could not restore the workspace: {}",
                        failures.join("; ")
                    )))
                }
            }
        }
    }

    fn plan_workspace_mutation(
        &self,
        direction: MutationDirection,
        records: &[ChangeRecord],
        path_filters: &[String],
    ) -> Result<MutationPlan, ChangeHistoryError> {
        for record in records {
            if let Some(detail) = &record.incomplete {
                return Err(ChangeHistoryError::MissingEvidence {
                    id: record.id.to_string(),
                    detail: detail.clone(),
                });
            }
        }
        let transitions = compose_mutation_transitions(self, records, path_filters)?;
        if transitions.is_empty() {
            return Err(ChangeHistoryError::NoMatchingPaths);
        }
        // Distinct projects (including plain directories) can give the
        // same name to different targets. Require a narrower ID selection.
        if !path_filters.is_empty() {
            let mut names = HashSet::new();
            for tr in &transitions {
                if !names.insert(&tr.rel_path) {
                    return Err(conflict(
                        &tr.abs_path,
                        "ambiguous path filter across directories; select fewer change IDs",
                    ));
                }
            }
        }
        // Only validate retained targets in this selection. Never substitute the
        // caller's cwd or recreate a vanished worktree as a plain directory.
        let selected: HashSet<_> = transitions
            .iter()
            .filter(|tr| tr.before != tr.after)
            .map(|tr| tr.abs_path.as_path())
            .collect();
        let mut live = LiveCheckouts::default();
        let mut shell_roots = BTreeMap::new();
        for record in records {
            for file in &record.files {
                if !selected.contains(file.abs_path.as_path()) {
                    continue;
                }
                live.verify(&file.abs_path, record.checkouts.as_ref())?;
                if record.shell_roots.is_empty() {
                    continue;
                }
                // Revert/apply may combine several launch directories. Carry
                // every applicable pin into the new, itself reversible record.
                for dir in file.abs_path.ancestors().skip(1) {
                    let Some(expected) = record.shell_roots.get(dir) else {
                        continue;
                    };
                    if !shell_roots.contains_key(dir) {
                        let current = crate::model::ShellRoot::read(dir)
                            .map_err(|err| conflict(dir, err.to_string()))?;
                        shell_roots.insert(dir.to_owned(), current);
                    }
                    if shell_roots.get(dir) != Some(expected) {
                        return Err(conflict(
                            dir,
                            "original shell directory or checkout has been replaced",
                        ));
                    }
                }
            }
        }
        let writes = self.plan_transitions(direction, transitions, records)?;
        Ok(MutationPlan {
            writes,
            shell_roots,
        })
    }

    fn plan_transitions(
        &self,
        direction: MutationDirection,
        transitions: Vec<ComposedFileTransition<FileState>>,
        records: &[ChangeRecord],
    ) -> Result<Vec<PlannedWrite>, ChangeHistoryError> {
        // Git records entries, not directories. A file-to-tree replacement has
        // a missing file plus descendant additions at that endpoint.
        let mut required_dirs = HashSet::new();
        let mut baseline_dirs = HashSet::new();
        for tr in &transitions {
            let (before, after) = match direction {
                MutationDirection::Revert => (&tr.after, &tr.before),
                MutationDirection::Apply => (&tr.before, &tr.after),
            };
            for (dirs, state) in [(&mut required_dirs, after), (&mut baseline_dirs, before)] {
                if !matches!(state, FileState::Missing) {
                    dirs.extend(tr.abs_path.ancestors().skip(1).map(Path::to_owned));
                }
            }
        }
        let mut planned: BTreeMap<PathBuf, PlannedWrite> = BTreeMap::new();
        for tr in transitions {
            if !tr.coverage_notes.is_empty() {
                return Err(ChangeHistoryError::MissingEvidence {
                    id: tr.rel_path,
                    detail: tr.coverage_notes.join("; "),
                });
            }
            if tr.before == tr.after {
                continue;
            }
            let id = tr
                .change_ids
                .first()
                .map_or("fs rollback", ChangeId::as_str);
            let path = &tr.abs_path;
            if !path.is_absolute() {
                return Err(conflict(path, "evidence has no absolute workspace path"));
            }
            let (mut expected, mut desired) = match direction {
                MutationDirection::Revert => (tr.after, tr.before),
                MutationDirection::Apply => (tr.before, tr.after),
            };
            let mut missing_parent = false;
            let mut ancestors: Vec<_> = path.ancestors().skip(1).collect();
            ancestors.reverse();
            for ancestor in ancestors {
                if let Some(ancestor_write) = planned.get(ancestor) {
                    // The child's live entry is absent under a captured file or
                    // link. Do not traverse through it to another tree.
                    missing_parent |= !ancestor_write.live_before.is_directory();
                    continue;
                }
                let dir = if missing_parent {
                    false
                } else {
                    match fs::symlink_metadata(ancestor) {
                        Ok(meta) if meta.is_dir() => true,
                        Ok(_) => {
                            return Err(conflict(ancestor, "an ancestor is no longer a directory"));
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                        Err(e) => return Err(storage(ancestor, e)),
                    }
                };
                missing_parent |= !dir;
                let create = !dir && required_dirs.contains(ancestor);
                let remove = dir
                    && !required_dirs.contains(ancestor)
                    && ancestor.ancestors().skip(1).any(|parent| {
                        planned.get(parent).is_some_and(|p| {
                            p.live_before.is_directory() && !p.target_after.is_directory()
                        })
                    });
                if create || remove {
                    if records.is_empty() {
                        return Err(conflict(ancestor, "uncaptured directory changed"));
                    }
                    let (before, after) = if create {
                        (
                            FileState::Missing,
                            self.stage_blob(io::empty(), EntryKind::Directory { mode: 0o755 })?,
                        )
                    } else {
                        (self.live_entry(ancestor)?, FileState::Missing)
                    };
                    let relative = records
                        .iter()
                        .find(|r| r.id.as_str() == id)
                        .and_then(|r| ancestor.strip_prefix(&r.metadata.workspace_root).ok())
                        .unwrap_or(ancestor);
                    planned.insert(
                        ancestor.to_owned(),
                        PlannedWrite {
                            rel_path: relative.display().to_string(),
                            abs_path: ancestor.to_owned(),
                            id: id.to_owned(),
                            live_before: before,
                            target_after: after,
                            scope: tr.scope,
                        },
                    );
                }
            }
            let live_before = if missing_parent {
                FileState::Missing
            } else {
                self.live_entry(path)?
            };
            if matches!(expected, FileState::Missing)
                && baseline_dirs.contains(path)
                && live_before.is_directory()
            {
                expected = live_before.clone();
            }
            if matches!(desired, FileState::Missing) && required_dirs.contains(path) {
                desired = self.stage_blob(io::empty(), EntryKind::Directory { mode: 0o755 })?;
            }
            let target_after = self.resolve_entry(id, path, &expected, &desired, &live_before)?;
            if live_before.compatible(&target_after) {
                continue;
            }
            planned.insert(
                path.clone(),
                PlannedWrite {
                    rel_path: tr.rel_path,
                    abs_path: tr.abs_path,
                    live_before,
                    target_after,
                    scope: tr.scope,
                    id: id.to_owned(),
                },
            );
        }
        for write in planned.values() {
            if write.live_before.is_directory() && !write.target_after.is_directory() {
                for child in
                    fs::read_dir(&write.abs_path).map_err(|e| storage(&write.abs_path, e))?
                {
                    let path = child.map_err(|e| storage(&write.abs_path, e))?.path();
                    if !planned
                        .get(&path)
                        .is_some_and(|w| matches!(w.target_after, FileState::Missing))
                    {
                        return Err(conflict(&path, "directory contains an unrelated entry"));
                    }
                }
            }
        }
        Ok(planned.into_values().collect())
    }
}

struct Step<'a> {
    write: &'a PlannedWrite,
    before: FileState,
    after: FileState,
}

// Open directories top-down before children, close them bottom-up afterwards.
// Splitting file/directory replacements into steps gives rollback the same
// dependency order in reverse. No unrecorded descendant is removed.
fn install_steps(planned: &[PlannedWrite]) -> Vec<Step<'_>> {
    let mut open = Vec::new();
    let mut remove = Vec::new();
    let mut create = Vec::new();
    let mut close = Vec::new();
    for write in planned {
        let step = |before: &FileState, after: &FileState| Step {
            write,
            before: before.clone(),
            after: after.clone(),
        };
        let mut before = write.live_before.clone();
        let after = &write.target_after;
        if let Some(EntryKind::Directory { mode }) = before.entry_kind()
            && mode & 0o700 != 0o700
        {
            let writable = before.with_mode(EntryKind::Directory {
                mode: *mode | 0o700,
            });
            open.push(step(&before, &writable));
            before = writable;
        }
        if (before.is_directory() != after.is_directory() || matches!(after, FileState::Missing))
            && !matches!(before, FileState::Missing)
        {
            remove.push(step(&before, &FileState::Missing));
            before = FileState::Missing;
        }
        if let Some(EntryKind::Directory { mode }) = after.entry_kind() {
            if !before.is_directory() {
                let working = after.with_mode(EntryKind::Directory {
                    mode: *mode | 0o700,
                });
                create.push(step(&before, &working));
                before = working;
            }
            if &before != after {
                close.push(step(&before, after));
            }
        } else if !matches!(after, FileState::Missing) {
            create.push(step(&before, after));
        }
    }
    open.extend(remove.into_iter().rev());
    open.extend(create);
    open.extend(close.into_iter().rev());
    open
}

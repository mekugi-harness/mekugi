//! Observe only Main's task files. A batch stays private until its original
//! filesystem journal commits. A shell watch lives until exit, not yield.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use codex_change_history::{
    ChangeHistoryError, ChangeHistoryStore, ChangeMetadata, ChangeRecord, ChangeScope,
    ChangeSourceKind, CoverageStatus, EntryKind, FileChangeKind, FileEvidence, FileSnapshot,
    FileState, task_ledger,
};
use codex_protocol::items::{FileChangeItem, TurnItem};
use codex_protocol::protocol::{
    Event, EventMsg, ItemCompletedEvent, PatchApplyStatus, WarningEvent,
};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::Operation;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::turn_timing::now_unix_timestamp_ms;

#[derive(Clone, PartialEq, Eq)]
struct Image {
    bytes: Arc<[u8]>,
    mode: u32,
}

type Files = BTreeMap<PathBuf, Image>;

// An empty directory and a missing directory have different rollback
// semantics, even when their file maps are identical.
#[derive(Default)]
struct Sample {
    directory: Option<PathBuf>,
    files: Files,
}

fn snapshot(operation: &Operation) -> anyhow::Result<Sample> {
    let mut files = Files::new();
    let Some(dir) = operation.task_directory.as_deref() else {
        return Ok(Sample::default());
    };
    // Retain the same directory identity as the executor. Rewind refuses
    // symlink ancestors, including aliases that have since been retargeted.
    let directory = match dir.canonicalize() {
        Ok(directory) => directory,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Sample::default()),
        Err(error) => return Err(error.into()),
    };
    for path in task_ledger::paths(&directory, &operation.metadata.session_id)? {
        let meta = fs::symlink_metadata(&path)?;
        anyhow::ensure!(
            meta.is_file(),
            "not a regular task file: {}",
            path.display()
        );
        #[cfg(unix)]
        let mode = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o7777;
        #[cfg(not(unix))]
        let mode = if meta.permissions().readonly() {
            0o444
        } else {
            0o666
        };
        let bytes = fs::read(&path)?.into();
        files.insert(path, Image { bytes, mode });
    }
    Ok(Sample {
        directory: Some(directory),
        files,
    })
}

#[derive(Default, Clone)]
pub(crate) struct Observer(Arc<ObserverState>);

#[derive(Default)]
struct ObserverState {
    history: Mutex<History>,
    delivery: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct History {
    initialized: bool,
    files: Files,
    retained: Files,
    valid: Files,
    group: Group,
    queue: VecDeque<Queued>,
    gaps: BTreeSet<PathBuf>,
}

// The weak lifetime expires even if approval is canceled or spawn fails.
// Once intervals overlap no participant can claim the next observed write.
#[derive(Default)]
struct Group {
    lifetime: Weak<()>,
    started_at_ms: i64,
    turn: String,
    calls: Vec<String>,
    crossed_turns: bool,
}

pub(crate) struct Watch {
    lifetime: Arc<()>,
    operation: Operation,
    journal: Option<Pending>,
}

pub(crate) struct Pending {
    slots: Vec<Slot>,
    mutation_start: Arc<()>,
    owner: Weak<Session>,
    turn: String,
}

struct Slot {
    id: Arc<()>,
    decision: oneshot::Sender<()>,
}

struct Queued {
    id: Arc<()>,
    observation: Option<Observation>,
    decision: oneshot::Receiver<()>,
}

struct Observation {
    directory: Option<PathBuf>,
    operation: Operation,
    changes: Arc<[Change]>,
    incomplete: Option<String>,
}

#[derive(Clone)]
struct Change {
    path: PathBuf,
    before: Option<Image>,
    after: Option<Image>,
}

impl History {
    // A failed directory scan is not evidence of absence. Establish the
    // baseline at the first successful boundary, even after startup.
    fn establish_baseline(
        &mut self,
        observation: &Operation,
        current: &Sample,
    ) -> anyhow::Result<()> {
        if self.initialized {
            return Ok(());
        }
        let mut initial = History::default();
        let known = initial.restore(observation)?;
        let mut baseline = Vec::new();
        for (path, image) in &current.files {
            if !known.contains(path) {
                initial.files.insert(path.clone(), image.clone());
                if task_ledger::parse(&image.bytes).is_ok() {
                    initial.valid.insert(path.clone(), image.clone());
                }
                baseline.push(Change {
                    path: path.clone(),
                    before: Some(image.clone()),
                    after: Some(image.clone()),
                });
            }
        }
        if !baseline.is_empty() {
            let mut start = Operation {
                metadata: observation.metadata.clone(),
                task_directory: observation.task_directory.clone(),
                store_dir: observation.store_dir.clone(),
                started_at_ms: observation.started_at_ms,
            };
            start.metadata.call_id = format!("task-ledger:baseline:{}", Uuid::new_v4());
            start.metadata.turn_id.clear();
            start.metadata.summary = Some("ledger baseline".to_owned());
            Observation {
                directory: current.directory.clone(),
                operation: start,
                changes: baseline.into(),
                incomplete: None,
            }
            .record(&Files::new())?;
        }

        initial.initialized = true;
        initial.retained.clone_from(&initial.files);
        *self = initial;
        Ok(())
    }

    fn restore(&mut self, operation: &Operation) -> anyhow::Result<BTreeSet<PathBuf>> {
        let mut known = BTreeSet::new();
        let store = match ChangeHistoryStore::open_existing(&operation.store_dir) {
            Ok(store) => store,
            Err(ChangeHistoryError::MissingStore(_)) => return Ok(known),
            Err(err) => return Err(err.into()),
        };
        let entries = store.list_entries()?;
        // Include task endpoints of mchanges reversals even if unattributed.
        // Walk newest first and only load still-needed endpoints.
        for entry in entries.iter().rev() {
            if !entry.file_paths.iter().any(|path| {
                let path = Path::new(path);
                operation.is_task_file(path)
                    && (!known.contains(path) || !self.valid.contains_key(path))
            }) {
                continue;
            }
            let Some(record) = store
                .load_indexed_records(std::slice::from_ref(&entry.id))?
                .pop()
            else {
                continue;
            };
            for file in record.files {
                if file.scope != ChangeScope::TaskLedger || !operation.is_task_file(&file.abs_path)
                {
                    continue;
                }
                let path = file.abs_path;
                let latest = known.insert(path.clone());
                if !latest && self.valid.contains_key(&path) {
                    continue;
                }
                if let FileSnapshot::Present(bytes) =
                    store.read_file_state(&record.id, &file.after)?
                {
                    let Some(EntryKind::Regular { mode }) = file.after.entry_kind() else {
                        anyhow::bail!("invalid retained task endpoint: {}", path.display());
                    };
                    let image = Image {
                        bytes: bytes.into(),
                        mode: *mode,
                    };
                    if !self.valid.contains_key(&path) && task_ledger::parse(&image.bytes).is_ok() {
                        self.valid.insert(path.clone(), image.clone());
                    }
                    if latest {
                        self.files.insert(path, image);
                    }
                }
            }
        }
        self.retained.clone_from(&self.files);
        Ok(known)
    }

    fn begin(&mut self, operation: Operation) -> Watch {
        let lifetime = match self.group.lifetime.upgrade() {
            Some(lifetime) => {
                self.group.crossed_turns |= self.group.turn != operation.metadata.turn_id;
                lifetime
            }
            None => {
                let lifetime = Arc::new(());
                self.group = Group {
                    lifetime: Arc::downgrade(&lifetime),
                    started_at_ms: operation.started_at_ms,
                    turn: operation.metadata.turn_id.clone(),
                    ..Default::default()
                };
                lifetime
            }
        };
        self.group.calls.push(operation.metadata.call_id.clone());
        Watch {
            lifetime,
            operation,
            journal: None,
        }
    }

    fn observe(&mut self, mut operation: Operation, sample: Sample) -> Option<Observation> {
        let Sample {
            directory,
            files: current,
        } = sample;
        if self.files == current {
            return None;
        }
        let mut incomplete = None;
        if self.group.lifetime.strong_count() > 0 && self.group.calls.len() > 1 {
            operation.started_at_ms = self.group.started_at_ms;
            operation.metadata.call_id = format!("task-ledger:group:{}", Uuid::new_v4());
            operation.metadata.summary =
                Some(format!("ledger group: {}", self.group.calls.join(", ")));
            if self.group.crossed_turns {
                incomplete = Some("Task writes overlap different turns".to_owned());
            }
        }
        let mut changes = Vec::new();
        for path in self
            .files
            .keys()
            .chain(current.keys())
            .collect::<BTreeSet<_>>()
        {
            let before = self.files.get(path);
            let after = current.get(path);
            if before == after {
                continue;
            }
            changes.push(Change {
                path: path.clone(),
                before: before.cloned(),
                after: after.cloned(),
            });
        }
        self.files = current;
        Some(Observation {
            directory,
            operation,
            changes: changes.into(),
            incomplete,
        })
    }
    fn enqueue(&mut self, observation: Option<Observation>) -> Slot {
        let (tx, decision) = oneshot::channel();
        let id = Arc::new(());
        self.queue.push_back(Queued {
            id: id.clone(),
            observation,
            decision,
        });
        Slot { id, decision: tx }
    }

    fn reserve(&mut self, observation: Observation, owner: Weak<Session>) -> Pending {
        let turn = observation.operation.metadata.turn_id.clone();
        self.reserve_pending(Some(observation), owner, turn)
    }

    fn reserve_fs(&mut self, owner: Weak<Session>, turn: String) -> Pending {
        // No retained observation may escape while an admitted filesystem
        // operation can still roll back, even before it samples its own end.
        self.reserve_pending(None, owner, turn)
    }

    fn reserve_pending(
        &mut self,
        observation: Option<Observation>,
        owner: Weak<Session>,
        turn: String,
    ) -> Pending {
        let slot = self.enqueue(observation);
        Pending {
            mutation_start: Arc::clone(&slot.id),
            slots: vec![slot],
            owner,
            turn,
        }
    }

    fn after_review(&mut self, pending: &mut Pending, before_grant: Option<(Operation, Sample)>) {
        if let Some((operation, files)) = before_grant
            && let Some(observation) = self.observe(operation, files)
        {
            // Keep the last pre-mutation image in chronology. The admission
            // barrier still protects publication while the cell can roll back.
            self.reserve(observation, pending.owner.clone()).release();
        }
        let boundary = self.enqueue(None);
        pending.mutation_start = Arc::clone(&boundary.id);
        pending.slots.push(boundary);
    }

    fn mutation_observations<'a>(
        &'a mut self,
        pending: &Pending,
    ) -> impl Iterator<Item = &'a mut Observation> + use<'a> {
        let start = Arc::clone(&pending.mutation_start);
        self.queue
            .iter_mut()
            .skip_while(move |queued| !Arc::ptr_eq(&start, &queued.id))
            .filter_map(|queued| queued.observation.as_mut())
    }

    fn rollback(
        &mut self,
        pending: &Pending,
        store: Option<&ChangeHistoryStore>,
        evidence: &[FileEvidence],
    ) -> Vec<String> {
        let files = evidence
            .iter()
            .map(|file| (file.abs_path.as_path(), file))
            .collect::<BTreeMap<_, _>>();
        let mut warnings = BTreeMap::<PathBuf, String>::new();
        for observation in self.mutation_observations(pending) {
            observation.changes = observation
                .changes
                .iter()
                .filter_map(|change| {
                    let Some(file) = files.get(change.path.as_path()) else {
                        return Some(change.clone());
                    };
                    // A present image cannot include a deletion. The helper
                    // may not have performed it yet even after grant dispatch.
                    if matches!(file.after, FileState::Missing) && change.after.is_some() {
                        return Some(change.clone());
                    }
                    match without_rollback_effect(store, file, change.after.as_ref()) {
                        Ok(after) => Some(Change {
                            after,
                            ..change.clone()
                        }),
                        Err(error) => {
                            warnings.insert(change.path.clone(), error.to_string());
                            observation.incomplete.get_or_insert_with(|| {
                                "An overlapping task rollback could not be separated".into()
                            });
                            // Never present the pre-rollback bytes as a completed edit.
                            None
                        }
                    }
                })
                .collect();
        }

        for file in evidence {
            let present = self.files.get(&file.abs_path);
            match without_rollback_effect(store, file, present) {
                Ok(Some(image)) => {
                    self.files.insert(file.abs_path.clone(), image);
                }
                Ok(None) => {
                    self.files.remove(&file.abs_path);
                }
                Err(error) => {
                    warnings.insert(file.abs_path.clone(), error.to_string());
                }
            }
        }
        self.gaps.extend(warnings.keys().cloned());
        warnings
            .into_iter()
            .map(|(path, error)| {
                format!(
                    "Could not separate a rolled-back task edit at {}: {error}",
                    path.display()
                )
            })
            .collect()
    }

    // An executor unlink captures the directory link, never its children.
    // Reconcile only images hidden by that link in this mutation interval.
    fn restore_alias(
        &mut self,
        pending: &Pending,
        directory: &Path,
        evidence: &[FileEvidence],
    ) -> anyhow::Result<()> {
        let restored = evidence.iter().any(|file| {
            file.before.entry_kind() == Some(&EntryKind::Symlink)
                && directory.ancestors().any(|part| {
                    part == file.abs_path
                        || (part.file_name() == file.abs_path.file_name()
                            && part.parent().and_then(|p| p.canonicalize().ok()).as_deref()
                                == file.abs_path.parent())
                })
        });
        if !restored {
            return Ok(());
        }
        // The link's return proves visibility, not authorship of any
        // intervening edits. Restore the previous comparison image; the
        // next boundary will report any real outside edit separately.
        let target = directory.canonicalize()?;
        let mut restored_files = Files::new();
        for observation in self.mutation_observations(pending) {
            // The alias may have been replaced by a different spelling of
            // the same target. A removal observed there was a real edit.
            if observation.directory.as_deref() == Some(target.as_path()) {
                continue;
            }
            for change in Arc::make_mut(&mut observation.changes) {
                if change.path.parent() == Some(target.as_path())
                    && change.after.is_none()
                    && let Some(before) = &change.before
                {
                    change.after = Some(before.clone());
                    restored_files.insert(change.path.clone(), before.clone());
                }
            }
        }
        for (path, image) in restored_files {
            self.files.entry(path).or_insert(image);
        }
        Ok(())
    }

    // Assign durable sequence only from the decided prefix. Returning on an
    // undecided entry keeps a later shell finish from blocking cell settlement.
    fn drain(&mut self) -> Vec<(String, anyhow::Result<ChangeRecord>)> {
        let mut deliveries = Vec::new();
        while let Some(next) = self.queue.front_mut() {
            let decision = match next.decision.try_recv() {
                Ok(decision) => Some(decision),
                Err(oneshot::error::TryRecvError::Closed) => None,
                Err(oneshot::error::TryRecvError::Empty) => break,
            };
            let Some(Queued { observation, .. }) = self.queue.pop_front() else {
                break;
            };
            let Some(observation) = observation else {
                continue;
            };
            let turn = observation.operation.metadata.turn_id.clone();
            match decision {
                Some(()) => {
                    if let Some(result) = self.commit(observation).transpose() {
                        deliveries.push((turn, result));
                    }
                }
                None => {
                    self.gaps
                        .extend(observation.changes.iter().map(|change| change.path.clone()));
                    deliveries.push((
                        turn,
                        Err(anyhow::anyhow!(
                            "A task edit did not settle before its operation ended"
                        )),
                    ));
                }
            }
        }
        deliveries
    }

    fn commit(&mut self, mut observation: Observation) -> anyhow::Result<Option<ChangeRecord>> {
        // Rebase on the durable image, not on a rolled-back or abandoned
        // observation. Parse-warning fallbacks likewise use retained states.
        let changes: Arc<[Change]> = observation
            .changes
            .iter()
            .filter_map(|change| {
                let before = self.retained.get(&change.path).cloned();
                (before != change.after).then(|| Change {
                    before,
                    ..change.clone()
                })
            })
            .collect();
        if changes.is_empty() {
            return Ok(None);
        }
        if observation.incomplete.is_none()
            && changes
                .iter()
                .any(|change| self.gaps.contains(&change.path))
        {
            observation.incomplete = Some("An earlier task edit could not be retained".into());
        }
        observation.changes = Arc::clone(&changes);
        match observation.record(&self.valid) {
            Ok(record) => {
                for change in changes.iter() {
                    self.gaps.remove(&change.path);
                    if let Some(image) = &change.after {
                        if task_ledger::parse(&image.bytes).is_ok() {
                            self.valid.insert(change.path.clone(), image.clone());
                        }
                        self.retained.insert(change.path.clone(), image.clone());
                    } else {
                        self.retained.remove(&change.path);
                    }
                }
                Ok(Some(record))
            }
            Err(error) => {
                self.gaps
                    .extend(changes.iter().map(|change| change.path.clone()));
                Err(error)
            }
        }
    }
}

impl Pending {
    fn release(mut self) {
        for slot in self.slots.drain(..) {
            let _ = slot.decision.send(());
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        // Closing the decision unblocks any ready successors even if this
        // operation was canceled before reaching its normal disposition.
        if !self.slots.is_empty() {
            self.slots.clear();
            if let Some(owner) = self.owner.upgrade()
                && let Ok(handle) = tokio::runtime::Handle::try_current()
            {
                drop(handle.spawn(async move { owner.flush_task_ledger().await }));
            }
        }
    }
}

// Project only the executor's successful inverse, using the exact same
// type/mode/content rules as the actual filesystem rollback.
fn without_rollback_effect(
    store: Option<&ChangeHistoryStore>,
    file: &FileEvidence,
    observed: Option<&Image>,
) -> anyhow::Result<Option<Image>> {
    let store = store.ok_or_else(|| anyhow::anyhow!("task history store is unavailable"))?;
    let observed = observed.map(|image| (image.bytes.as_ref(), image.mode));
    Ok(store
        .project_captured_rollback(file, observed)?
        .map(|(bytes, mode)| Image {
            bytes: bytes.into(),
            mode,
        }))
}

impl Observation {
    fn record(self, valid: &Files) -> anyhow::Result<ChangeRecord> {
        let mut operation = self.operation;
        let store = ChangeHistoryStore::open(operation.store_dir)?;
        let stage = |image: Option<&Image>| match image {
            Some(image) => store.stage_blob(
                image.bytes.as_ref(),
                EntryKind::Regular { mode: image.mode },
            ),
            None => Ok(FileState::Missing),
        };
        let mut files = Vec::new();
        for change in self.changes.iter() {
            let before = stage(change.before.as_ref())?;
            let after = stage(change.after.as_ref())?;
            files.push(FileEvidence {
                ui_spec: Some(crate::task_ledger_ui::project(
                    &change.path,
                    change.after.as_ref().map(|image| image.bytes.as_ref()),
                    valid.get(&change.path).map(|image| image.bytes.as_ref()),
                )),
                rel_path: change.path.display().to_string(),
                abs_path: change.path.clone(),
                moved_from: None,
                kind: FileChangeKind::from_endpoints(&before, &after),
                before,
                after,
                coverage: CoverageStatus::Complete,
                scope: ChangeScope::TaskLedger,
            });
        }
        operation.metadata.created_at = now_unix_timestamp_ms() / 1000;
        Ok(store.record_evidence(
            operation.metadata,
            files,
            Some(operation.started_at_ms),
            self.incomplete,
        )?)
    }
}

impl Session {
    fn ledger_boundary(&self, cwd: &Path, turn: String) -> Operation {
        let started_at_ms = now_unix_timestamp_ms();
        Operation {
            metadata: ChangeMetadata {
                thread_id: self.thread_id.to_string(),
                session_id: self.session_id().to_string(),
                turn_id: turn,
                call_id: format!("task-ledger:external:{}", Uuid::new_v4()),
                author: None,
                source_kind: ChangeSourceKind::AgentFs,
                workspace_root: cwd.to_path_buf(),
                created_at: started_at_ms / 1000,
                exit_code: None,
                summary: Some("ledger external".to_owned()),
            },
            task_directory: self.task_ledger_dir().map(Path::to_path_buf),
            store_dir: self.change_history_dir().to_path_buf(),
            started_at_ms,
        }
    }

    #[tracing::instrument(skip_all)]
    async fn ledger_error(&self, turn: &str, error: impl std::fmt::Display) {
        self.send_event_raw(Event {
            id: turn.to_owned(),
            msg: EventMsg::Warning(WarningEvent {
                message: format!("Task file history incomplete: {error}"),
            }),
        })
        .await;
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn open_task_ledger(self: &Arc<Self>, cwd: &Path) {
        if !self.is_ledger_main() || self.task_ledger_dir().is_none() {
            return;
        }
        let turn = self.last_started_turn_id().await;
        let observation = self.ledger_boundary(cwd, turn.clone());
        let observer = self.services.task_ledger.clone();
        let owner = Arc::downgrade(self);
        let result = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let mut history = observer.0.history.lock().unwrap_or_else(|e| e.into_inner());
            let current = snapshot(&observation)?;
            history.establish_baseline(&observation, &current)?;
            Ok(history
                .observe(observation, current)
                .map(|edit| history.reserve(edit, owner)))
        })
        .await;
        match result {
            Ok(Ok(Some(pending))) => self.publish_task_ledger(pending).await,
            Ok(Ok(None)) => (),
            Ok(Err(err)) => self.ledger_error(&turn, err).await,
            Err(err) => self.ledger_error(&turn, err).await,
        }
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn reconcile_task_ledger(self: &Arc<Self>, step: &StepContext) {
        let _ = self.watch_task_ledger(step, None).await;
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn watch_task_ledger(
        self: &Arc<Self>,
        step: &StepContext,
        source: Option<(&str, ChangeSourceKind)>,
    ) -> Option<Watch> {
        if !self.is_ledger_main() || self.task_ledger_dir().is_none() {
            return None;
        }
        let turn = &step.turn;
        let cwd = step
            .environments
            .primary()
            .and_then(|environment| environment.cwd().to_abs_path().ok())
            .unwrap_or_else(|| turn.config.cwd.clone());
        let observation = self.ledger_boundary(cwd.as_path(), turn.sub_id.clone());
        let operation = source.map(|(id, kind)| {
            let mut op = self.ledger_boundary(cwd.as_path(), turn.sub_id.clone());
            op.metadata.source_kind = kind;
            op.metadata.summary = None;
            op.metadata.call_id = if kind == ChangeSourceKind::AgentFs {
                format!("task-ledger:fs:{id}")
            } else {
                format!("task-ledger:{id}")
            };
            op
        });
        let observer = self.services.task_ledger.clone();
        let owner = Arc::downgrade(self);
        let result = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let mut history = observer.0.history.lock().unwrap_or_else(|e| e.into_inner());
            let files = snapshot(&observation)?;
            history.establish_baseline(&observation, &files)?;
            let mut watch = operation.map(|op| history.begin(op));
            let external = if history.group.lifetime.strong_count() == 0 || watch.is_some() {
                history
                    .observe(observation, files)
                    .map(|edit| history.reserve(edit, owner.clone()))
            } else {
                None
            };
            if let Some(watch) = &mut watch
                && watch.operation.metadata.source_kind == ChangeSourceKind::AgentFs
            {
                watch.journal =
                    Some(history.reserve_fs(owner, watch.operation.metadata.turn_id.clone()));
            }
            Ok((external, watch))
        })
        .await;
        match result {
            Ok(Ok((external, watch))) => {
                if let Some(pending) = external {
                    self.publish_task_ledger(pending).await;
                }
                return watch;
            }
            Ok(Err(err)) => self.ledger_error(&turn.sub_id, err).await,
            Err(err) => self.ledger_error(&turn.sub_id, err).await,
        }
        None
    }

    /// The helper is still paused after an approval request; take the last
    /// pre-mutation sample before letting its pending operation resume.
    #[tracing::instrument(skip_all)]
    pub(crate) async fn mark_reviewed_task_mutation(
        self: &Arc<Self>,
        watch: Option<Watch>,
    ) -> Option<Watch> {
        let mut watch = watch?;
        if watch.journal.is_none() {
            return Some(watch);
        }
        let turn = watch.operation.metadata.turn_id.clone();
        let boundary = self.ledger_boundary(&watch.operation.metadata.workspace_root, turn.clone());
        let observer = self.services.task_ledger.clone();
        let result = tokio::task::spawn_blocking(move || {
            let mut history = observer.0.history.lock().unwrap_or_else(|e| e.into_inner());
            let (before_grant, error) = match snapshot(&boundary) {
                Ok(files) => (Some((boundary, files)), None),
                Err(error) => (None, Some(error)),
            };
            if let Some(journal) = &mut watch.journal {
                history.after_review(journal, before_grant);
            }
            (watch, error)
        })
        .await;
        match result {
            Ok((watch, error)) => {
                if let Some(error) = error {
                    self.ledger_error(&turn, error).await;
                }
                Some(watch)
            }
            Err(error) => {
                self.ledger_error(&turn, error).await;
                None
            }
        }
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn finish_task_ledger(
        self: &Arc<Self>,
        watch: Option<Watch>,
        exit_code: Option<i32>,
    ) -> Option<Pending> {
        let Watch {
            lifetime,
            mut operation,
            mut journal,
        } = watch?;
        operation.metadata.exit_code = exit_code;
        let turn = operation.metadata.turn_id.clone();
        let observer = self.services.task_ledger.clone();
        let owner = Arc::downgrade(self);
        let result = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let mut history = observer.0.history.lock().unwrap_or_else(|e| e.into_inner());
            let files = snapshot(&operation)?;
            let pending = history
                .observe(operation, files)
                .map(|edit| history.reserve(edit, owner));
            drop(lifetime);
            Ok(pending)
        })
        .await;
        match result {
            Ok(Ok(Some(mut pending))) => {
                if let Some(journal) = &mut journal {
                    journal.slots.append(&mut pending.slots);
                } else {
                    return Some(pending);
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(err)) => self.ledger_error(&turn, err).await,
            Err(err) => self.ledger_error(&turn, err).await,
        }
        journal
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn publish_task_ledger(self: &Arc<Self>, pending: Pending) {
        pending.release();
        // The caller can stop waiting, but the decided prefix and its
        // transcript markers still belong to the session.
        let owner = self.clone();
        let _ = tokio::spawn(async move { owner.flush_task_ledger().await }).await;
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn rollback_task_ledger(
        self: &Arc<Self>,
        pending: Pending,
        evidence: Vec<FileEvidence>,
    ) {
        let observer = self.services.task_ledger.clone();
        let owner = self.clone();
        let turn = pending.turn.clone();
        let session = self.session_id().to_string();
        let directory = self.task_ledger_dir().map(Path::to_path_buf);
        let store_dir = self.change_history_dir().to_path_buf();
        let _ = tokio::spawn(async move {
            let rollback = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                if let Some(directory) = directory.as_deref()
                    && evidence
                        .iter()
                        .any(|file| file.before.entry_kind() == Some(&EntryKind::Symlink))
                {
                    observer
                        .0
                        .history
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .restore_alias(&pending, directory, &evidence)?;
                }
                let evidence = evidence
                    .into_iter()
                    .filter(|file| {
                        directory
                            .as_deref()
                            .is_some_and(|dir| task_ledger::matches(dir, &file.abs_path, &session))
                    })
                    .collect::<Vec<_>>();
                let warnings = if evidence.is_empty() {
                    Vec::new()
                } else {
                    let store = ChangeHistoryStore::open(store_dir);
                    observer
                        .0
                        .history
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .rollback(&pending, store.as_ref().ok(), &evidence)
                };
                // Only the executor's proven inverse is removed. A rollback of
                // a non-task FS operation may still have observed a shell edit.
                pending.release();
                Ok(warnings)
            })
            .await;
            match rollback {
                Ok(Ok(warnings)) => {
                    for warning in warnings {
                        owner.ledger_error(&turn, warning).await;
                    }
                }
                Ok(Err(error)) => owner.ledger_error(&turn, error).await,
                Err(error) => owner.ledger_error(&turn, error).await,
            }
            owner.flush_task_ledger().await;
        })
        .await;
    }

    #[tracing::instrument(skip_all)]
    async fn flush_task_ledger(self: &Arc<Self>) {
        let observer = self.services.task_ledger.clone();
        let _delivery = observer.0.delivery.lock().await;
        let observer = observer.clone();
        let deliveries = tokio::task::spawn_blocking(move || {
            observer
                .0
                .history
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .drain()
        })
        .await;
        match deliveries {
            Ok(deliveries) => {
                for (turn, result) in deliveries {
                    match result {
                        Ok(record) => self.deliver_task_ledger(turn, record).await,
                        Err(error) => self.ledger_error(&turn, error).await,
                    }
                }
            }
            Err(error) => tracing::warn!(%error, "could not save task evidence"),
        }
    }

    #[tracing::instrument(skip_all)]
    async fn deliver_task_ledger(&self, turn: String, record: ChangeRecord) {
        self.send_event_raw(Event {
            id: turn.clone(),
            msg: EventMsg::ItemCompleted(ItemCompletedEvent {
                thread_id: self.thread_id,
                turn_id: turn,
                item: TurnItem::FileChange(FileChangeItem {
                    id: record.metadata.call_id,
                    changes: Default::default(),
                    status: Some(PatchApplyStatus::Completed),
                    auto_approved: None,
                    stdout: None,
                    stderr: None,
                }),
                content_token_count: None,
                started_at_ms: record.started_at_ms,
                completed_at_ms: now_unix_timestamp_ms(),
            }),
        })
        .await;
    }
}

#[cfg(test)]
#[path = "task_ledger_tests.rs"]
mod tests;

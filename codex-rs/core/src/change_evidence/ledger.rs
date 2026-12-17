//! Observe only Main's task files. A batch stays private until its original
//! filesystem journal commits. A shell watch lives until exit, not yield.
use std::collections::{BTreeMap, BTreeSet};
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

fn snapshot(operation: &Operation) -> anyhow::Result<Files> {
    let mut files = Files::new();
    let Some(dir) = operation.task_directory.as_deref() else {
        return Ok(files);
    };
    for path in task_ledger::paths(dir, &operation.metadata.session_id)? {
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
    Ok(files)
}

#[derive(Default, Clone)]
pub(crate) struct Observer(Arc<Mutex<History>>);

#[derive(Default)]
struct History {
    initialized: bool,
    files: Files,
    valid: Files,
    group: Group,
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
}

pub(crate) struct Pending {
    operation: Operation,
    changes: Vec<Change>,
    incomplete: Option<String>,
}

struct Change {
    path: PathBuf,
    before: Option<Image>,
    after: Option<Image>,
    previous: Option<Image>,
}

impl History {
    // A failed directory scan is not evidence of absence. Establish the
    // baseline at the first successful boundary, even after startup.
    fn establish_baseline(
        &mut self,
        observation: &Operation,
        current: &Files,
    ) -> anyhow::Result<()> {
        if self.initialized {
            return Ok(());
        }
        let mut initial = History::default();
        let known = initial.restore(observation)?;
        let mut baseline = Vec::new();
        for (path, image) in current {
            if !known.contains(path) {
                initial.files.insert(path.clone(), image.clone());
                if task_ledger::parse(&image.bytes).is_ok() {
                    initial.valid.insert(path.clone(), image.clone());
                }
                baseline.push(Change {
                    path: path.clone(),
                    before: Some(image.clone()),
                    after: Some(image.clone()),
                    previous: None,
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
            Pending {
                operation: start,
                changes: baseline,
                incomplete: None,
            }
            .record()?;
        }

        initial.initialized = true;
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
        }
    }

    fn observe(&mut self, mut operation: Operation, current: Files) -> Option<Pending> {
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
            let previous = self.valid.get(path).cloned();
            if let Some(image) = after
                && task_ledger::parse(&image.bytes).is_ok()
            {
                self.valid.insert(path.clone(), image.clone());
            }
            changes.push(Change {
                path: path.clone(),
                before: before.cloned(),
                after: after.cloned(),
                previous,
            });
        }
        self.files = current;
        Some(Pending {
            operation,
            changes,
            incomplete,
        })
    }
}

impl Pending {
    pub(crate) fn rolled_back(self, observer: &Observer) {
        let mut history = observer.0.lock().unwrap_or_else(|e| e.into_inner());
        for change in self.changes {
            if history.files.get(&change.path) == change.after.as_ref() {
                history.files.remove(&change.path);
                history.valid.remove(&change.path);
                if let Some(image) = change.before {
                    history.files.insert(change.path.clone(), image);
                }
                if let Some(image) = change.previous {
                    history.valid.insert(change.path, image);
                }
            }
        }
    }

    fn record(self) -> anyhow::Result<ChangeRecord> {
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
        for change in self.changes {
            let before = stage(change.before.as_ref())?;
            let after = stage(change.after.as_ref())?;
            files.push(FileEvidence {
                ui_spec: Some(crate::task_ledger_ui::project(
                    &change.path,
                    change.after.as_ref().map(|image| image.bytes.as_ref()),
                    change.previous.as_ref().map(|image| image.bytes.as_ref()),
                )),
                rel_path: change.path.display().to_string(),
                abs_path: change.path,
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
    pub(crate) async fn open_task_ledger(&self, cwd: &Path) {
        if !self.is_ledger_main() || self.task_ledger_dir().is_none() {
            return;
        }
        let turn = self.last_started_turn_id().await;
        let observation = self.ledger_boundary(cwd, turn.clone());
        let observer = self.services.task_ledger.clone();
        let result = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let mut history = observer.0.lock().unwrap_or_else(|e| e.into_inner());
            let current = snapshot(&observation)?;
            history.establish_baseline(&observation, &current)?;
            Ok(history.observe(observation, current))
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
    pub(crate) async fn reconcile_task_ledger(&self, step: &StepContext) {
        let _ = self.watch_task_ledger(step, None).await;
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn watch_task_ledger(
        &self,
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
        let result = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let mut history = observer.0.lock().unwrap_or_else(|e| e.into_inner());
            let files = snapshot(&observation)?;
            history.establish_baseline(&observation, &files)?;
            let watch = operation.map(|op| history.begin(op));
            let external = if history.group.lifetime.strong_count() == 0 || watch.is_some() {
                history.observe(observation, files)
            } else {
                None
            };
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

    #[tracing::instrument(skip_all)]
    pub(crate) async fn finish_task_ledger(
        &self,
        watch: Option<Watch>,
        exit_code: Option<i32>,
    ) -> Option<Pending> {
        let Watch {
            lifetime,
            mut operation,
        } = watch?;
        operation.metadata.exit_code = exit_code;
        let turn = operation.metadata.turn_id.clone();
        let observer = self.services.task_ledger.clone();
        let result = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let mut history = observer.0.lock().unwrap_or_else(|e| e.into_inner());
            let files = snapshot(&operation)?;
            let pending = history.observe(operation, files);
            drop(lifetime);
            Ok(pending)
        })
        .await;
        match result {
            Ok(Ok(pending)) => return pending,
            Ok(Err(err)) => self.ledger_error(&turn, err).await,
            Err(err) => self.ledger_error(&turn, err).await,
        }
        None
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn publish_task_ledger(&self, pending: Pending) {
        let turn = pending.operation.metadata.turn_id.clone();
        let record = match tokio::task::spawn_blocking(move || pending.record()).await {
            Ok(Ok(record)) => record,
            Ok(Err(err)) => return self.ledger_error(&turn, err).await,
            Err(err) => return self.ledger_error(&turn, err).await,
        };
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

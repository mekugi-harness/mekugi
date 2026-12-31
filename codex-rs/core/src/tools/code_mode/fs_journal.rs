//! Serialize mutations within a cell and keep executor captures private until
//! completion. An observer can disappear while an admitted write is in flight.
use std::sync::{Arc, OnceLock, Weak};

use codex_change_history::{CapturedEvidence, ChangeHistoryStore};
use codex_code_mode::{CellId, FsDisposition};
use codex_file_system::{ExecutorFileSystem, RemoteFsJournal};
use codex_protocol::items::{FileChangeItem, TurnItem};
use codex_protocol::protocol::{
    ChangesUpdatedEvent, EventMsg, ItemCompletedEvent, PatchApplyStatus, WarningEvent,
};
use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use tokio::sync::Mutex;

use crate::change_evidence::Operation;
use crate::session::session::Session;
use crate::session::turn_context::TurnContext;

type Completion = Shared<BoxFuture<'static, Option<String>>>;

pub(super) struct Journal {
    cell_id: CellId,
    session: Weak<Session>,
    turn: Arc<TurnContext>,
    batch: Mutex<Option<Batch>>,
    completion: OnceLock<Completion>,
}

#[derive(Default)]
pub(super) struct Batch {
    edits: Vec<Edit>,
    remote: Option<Box<dyn RemoteFsJournal>>,
    shell: bool,
}

struct Edit {
    receipt: Operation,
    evidence: CapturedEvidence,
    is_rename: bool,
}

impl Journal {
    pub(super) fn new(cell_id: &CellId, session: &Arc<Session>, turn: &Arc<TurnContext>) -> Self {
        Self {
            cell_id: cell_id.clone(),
            session: Arc::downgrade(session),
            turn: Arc::clone(turn),
            batch: Mutex::new(Some(Batch::default())),
            completion: OnceLock::new(),
        }
    }

    #[tracing::instrument(skip_all)]
    pub(super) async fn admit(&self) -> Result<tokio::sync::MappedMutexGuard<'_, Batch>, String> {
        let guard = self.batch.lock().await;
        if self.completion.get().is_some() {
            return Err("filesystem cell closed".into());
        }
        tokio::sync::MutexGuard::try_map(guard, Option::as_mut)
            .map_err(|_| "filesystem cell closed".into())
    }

    #[tracing::instrument(skip_all)]
    pub(super) async fn report_interruption(&self, message: String) {
        if let Some(session) = self.session.upgrade() {
            session
                .send_event(&self.turn, EventMsg::Warning(WarningEvent { message }))
                .await;
        }
    }

    pub(super) fn is_settling(&self) -> bool {
        self.completion.get().is_some()
    }

    /// Flush before submitting a shell so its baseline and mchanges see all
    /// preceding writes. Later calls in this cell publish immediately.
    #[tracing::instrument(skip_all)]
    pub(super) async fn before_shell(&self) -> Result<(), String> {
        let mut batch = self.admit().await?;
        batch.shell = true;
        batch.remote = None;
        self.publish(std::mem::take(&mut batch.edits)).await;
        Ok(())
    }

    /// Run exactly once even if the observing exec/wait future is dropped.
    /// The terminal handler, interrupt and shutdown all join this same task.
    pub(super) fn finish(self: &Arc<Self>, disposition: FsDisposition) -> Completion {
        self.completion
            .get_or_init(|| {
                let journal = Arc::clone(self);
                tokio::spawn(async move { journal.settle(disposition).await })
                    .map(|result| {
                        result
                            .unwrap_or_else(|err| Some(format!("Filesystem cleanup failed: {err}")))
                    })
                    .boxed()
                    .shared()
            })
            .clone()
    }

    #[tracing::instrument(skip_all)]
    async fn settle(&self, disposition: FsDisposition) -> Option<String> {
        let mut batch = self.batch.lock().await.take()?;
        if batch.edits.is_empty() {
            return None;
        }
        if disposition == FsDisposition::Commit {
            self.publish(batch.edits).await;
            return None;
        }
        let mut failures = Vec::new();
        let mut first_error = None;
        for mut edit in batch.edits.drain(..).rev() {
            let result = if let Some(remote) = &batch.remote {
                remote
                    .rollback(edit.receipt.metadata.call_id.clone())
                    .await
                    .map_err(|err| err.to_string())
            } else {
                let dir = edit.receipt.store_dir.clone();
                let evidence = edit.evidence;
                let restored = tokio::task::spawn_blocking(move || {
                    let result = ChangeHistoryStore::open_existing(dir)
                        .and_then(|store| store.rollback_captured(&evidence));
                    (evidence, result)
                })
                .await;
                match restored {
                    Ok((evidence, result)) => {
                        edit.evidence = evidence;
                        result.map_err(|err| err.to_string())
                    }
                    Err(err) => {
                        edit.evidence =
                            CapturedEvidence::new(Vec::new(), Some(err.to_string()), Vec::new());
                        Err(err.to_string())
                    }
                }
            };
            if let Err(error) = result {
                first_error.get_or_insert(error);
                failures.push(edit);
            }
        }
        let status = match first_error {
            None => "Filesystem edits rolled back.".to_string(),
            Some(error) => {
                failures.reverse();
                self.publish(failures).await;
                format!("Filesystem rollback incomplete: {error}")
            }
        };
        Some(status)
    }

    #[tracing::instrument(skip_all)]
    async fn publish(&self, edits: Vec<Edit>) {
        let Some(first) = edits.first() else {
            return;
        };
        let dir = first.receipt.store_dir.clone();
        // One journal belongs to one session. Keep one receipt per
        // operation, even when several write the same path.
        let (renames, captures): (Vec<_>, Vec<_>) = edits
            .into_iter()
            .filter_map(|edit| {
                debug_assert_eq!(dir, edit.receipt.store_dir);
                edit.receipt
                    .prepare(edit.evidence)
                    .map(|capture| (edit.is_rename, capture))
            })
            .unzip();
        if captures.is_empty() {
            return;
        }
        let publication = tokio::task::spawn_blocking(move || {
            let store = ChangeHistoryStore::open(dir)?;
            let records = store.record_captured_batch(captures)?;
            Ok::<Vec<_>, codex_change_history::ChangeHistoryError>(
                records
                    .into_iter()
                    .zip(renames)
                    .map(|(record, is_rename)| {
                        record
                            .map(|record| {
                                let keys = super::fs_receipt::collect_record_mutated_keys(&record);
                                (record, is_rename, keys)
                            })
                            .map_err(|err| err.to_string())
                    })
                    .collect(),
            )
        })
        .await;
        let Some(session) = self.session.upgrade() else {
            return;
        };
        let turn = &self.turn;
        let cell_id = &self.cell_id;
        let results = publication
            .map_err(|err| err.to_string())
            .and_then(|r| r.map_err(|err| err.to_string()))
            .unwrap_or_else(|message| vec![Err(message)]);
        let mut updated = false;
        for result in results {
            match result {
                Ok((record, is_rename, mutated_keys)) => {
                    updated = true;
                    session.services.code_mode_service.record_fs_record(
                        cell_id,
                        is_rename,
                        &record,
                        mutated_keys,
                    );
                    if record.files.iter().any(|file| file.coverage.is_complete()) {
                        session
                            .send_event(
                                turn,
                                EventMsg::ItemCompleted(ItemCompletedEvent {
                                    thread_id: session.thread_id,
                                    turn_id: record.metadata.turn_id,
                                    item: TurnItem::FileChange(FileChangeItem {
                                        id: record.metadata.call_id,
                                        // Review reads the original capture by this item ID.
                                        changes: Default::default(),
                                        status: Some(PatchApplyStatus::Completed),
                                        auto_approved: None,
                                        stdout: None,
                                        stderr: None,
                                    }),
                                    content_token_count: None,
                                    started_at_ms: record.started_at_ms,
                                    completed_at_ms: crate::turn_timing::now_unix_timestamp_ms(),
                                }),
                            )
                            .await;
                    }
                }
                Err(message) => {
                    session
                        .send_event(
                            turn,
                            EventMsg::Warning(WarningEvent {
                                message: format!("Could not save filesystem evidence: {message}"),
                            }),
                        )
                        .await;
                }
            }
        }
        if updated {
            session
                .send_event(
                    turn,
                    EventMsg::ChangesUpdated(ChangesUpdatedEvent {
                        thread_id: session.thread_id,
                    }),
                )
                .await;
        }
    }
}

impl Batch {
    #[tracing::instrument(skip_all)]
    pub(super) async fn remote(
        &mut self,
        filesystem: &dyn ExecutorFileSystem,
    ) -> Result<Option<&dyn RemoteFsJournal>, String> {
        if self.shell {
            return Ok(None);
        }
        if self.remote.is_none() {
            self.remote = Some(
                filesystem
                    .remote_fs_journal()
                    .await
                    .map_err(|err| err.to_string())?,
            );
        }
        Ok(self.remote.as_deref())
    }

    #[tracing::instrument(skip_all)]
    pub(super) async fn record(
        &mut self,
        journal: &Journal,
        receipt: Operation,
        evidence: CapturedEvidence,
        is_rename: bool,
    ) {
        let edit = Edit {
            receipt,
            evidence,
            is_rename,
        };
        if self.shell {
            journal.publish(vec![edit]).await;
        } else {
            self.edits.push(edit);
        }
    }
}

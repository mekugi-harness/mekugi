//! Publish verified operation endpoints without changing the tool's result.
mod task_ledger_ui;

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;

use codex_change_history::{
    CapturedEvidence, ChangeHistoryStore, ChangeMetadata, ChangeRecord, ChangeScope,
    ChangeSourceKind, task_ledger::TaskLedger,
};

use crate::session::session::Session;
use crate::session::step_context::StepContext;

/// Lightweight metadata fingerprint of `index.json` used to detect subprocess
/// writes (such as `mchanges`) without loading change records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IndexStamp {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    len: u64,
    modified: Option<SystemTime>,
}

pub(crate) fn index_stamp(store_dir: &Path) -> Option<IndexStamp> {
    let meta = std::fs::metadata(store_dir.join("index.json")).ok()?;
    Some(IndexStamp {
        #[cfg(unix)]
        dev: meta.dev(),
        #[cfg(unix)]
        ino: meta.ino(),
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

pub(crate) struct Operation {
    pub(crate) metadata: ChangeMetadata,
    pub(crate) store_dir: PathBuf,
    started_at_ms: i64,
    task_ledger: Option<TaskLedger>,
}

impl Operation {
    pub(crate) fn start(
        session: &Session,
        step: &StepContext,
        environment: &codex_exec_server::Environment,
        call_id: String,
        source_kind: ChangeSourceKind,
        workspace_root: PathBuf,
    ) -> Self {
        let started_at_ms = crate::turn_timing::now_unix_timestamp_ms();
        let session_id = session.session_id();
        Self {
            store_dir: session.change_history_dir().to_path_buf(),
            started_at_ms,
            // The native ledger is a family-host file. A remote executor
            // can have the same spelled path without sharing that file.
            task_ledger: if source_kind != ChangeSourceKind::AgentFs || environment.is_remote() {
                None
            } else {
                session.task_ledger.clone()
            },
            metadata: ChangeMetadata {
                thread_id: session.thread_id.to_string(),
                session_id: session_id.to_string(),
                turn_id: step.turn.sub_id.clone(),
                call_id,
                author: None,
                source_kind,
                workspace_root,
                created_at: started_at_ms / 1000,
                exit_code: None,
                summary: None,
            },
        }
    }

    pub(crate) fn publish(
        mut self,
        mut evidence: CapturedEvidence,
    ) -> Result<Option<ChangeRecord>, codex_change_history::ChangeHistoryError> {
        if evidence.files.is_empty() && evidence.incomplete.is_none() {
            return Ok(None);
        }
        self.metadata.created_at = crate::turn_timing::now_unix_timestamp_ms() / 1000;
        let store = ChangeHistoryStore::open(&self.store_dir)?;
        if let Some(ledger) = &self.task_ledger {
            for file in evidence
                .files
                .iter_mut()
                .filter(|file| ledger.owns_path(&file.abs_path))
            {
                file.scope = ChangeScope::TaskLedger;
                let name = file
                    .abs_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("Task file");
                let call = &self.metadata.call_id;
                let ui =
                    task_ledger_ui::project(name, store.task_endpoint(call, &file.after), || {
                        store.last_valid_task(call, file)
                    });
                match serde_json::to_value(ui) {
                    Ok(value) => file.ui_spec = Some(value),
                    Err(err) => tracing::warn!(%err, "could not encode task-file preview"),
                }
            }
        }
        let record = store.record_evidence(
            self.metadata,
            evidence.files,
            Some(self.started_at_ms),
            evidence.incomplete,
        )?;
        Ok(Some(record))
    }
}

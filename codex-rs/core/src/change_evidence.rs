//! Publish verified operation endpoints without changing the tool's result.
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::time::SystemTime;

use codex_change_history::{
    CapturedEvidence, ChangeHistoryStore, ChangeMetadata, ChangeRecord, ChangeSourceKind,
};
use codex_protocol::SessionId;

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

pub(crate) fn index_stamp(session_id: SessionId) -> Option<IndexStamp> {
    let meta =
        std::fs::metadata(crate::exec_env::change_history_dir(session_id).join("index.json"))
            .ok()?;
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
    pub(crate) session_id: SessionId,
    started_at_ms: i64,
}

impl Operation {
    pub(crate) fn start(
        session: &Session,
        step: &StepContext,
        call_id: String,
        source_kind: ChangeSourceKind,
        workspace_root: PathBuf,
    ) -> Self {
        let started_at_ms = crate::turn_timing::now_unix_timestamp_ms();
        let session_id = session.session_id();
        Self {
            session_id,
            started_at_ms,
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
        evidence: CapturedEvidence,
    ) -> Result<Option<ChangeRecord>, codex_change_history::ChangeHistoryError> {
        if evidence.files.is_empty() && evidence.incomplete.is_none() {
            return Ok(None);
        }
        self.metadata.created_at = crate::turn_timing::now_unix_timestamp_ms() / 1000;
        let store = ChangeHistoryStore::open(crate::exec_env::change_history_dir(self.session_id))?;
        let record = store.record_evidence(
            self.metadata,
            evidence.files,
            Some(self.started_at_ms),
            evidence.incomplete,
        )?;
        Ok(Some(record))
    }
}

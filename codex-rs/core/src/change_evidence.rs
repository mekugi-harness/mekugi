//! Publish verified operation endpoints without changing the tool's result.
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;

use codex_change_history::{
    CapturedEvidence, ChangeHistoryStore, ChangeMetadata, ChangeRecord, ChangeSourceKind,
    PendingCapture,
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
            store_dir: session.change_history_dir().to_path_buf(),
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

    pub(crate) fn prepare(mut self, evidence: CapturedEvidence) -> Option<PendingCapture> {
        if evidence.files.is_empty() && evidence.incomplete.is_none() {
            return None;
        }
        self.metadata.created_at = crate::turn_timing::now_unix_timestamp_ms() / 1000;
        Some(PendingCapture {
            metadata: self.metadata,
            evidence,
            started_at_ms: Some(self.started_at_ms),
        })
    }

    pub(crate) fn publish(
        self,
        evidence: CapturedEvidence,
    ) -> Result<Option<ChangeRecord>, codex_change_history::ChangeHistoryError> {
        let dir = self.store_dir.clone();
        let Some(capture) = self.prepare(evidence) else {
            return Ok(None);
        };
        ChangeHistoryStore::open(dir)?
            .record_captured(capture.metadata, capture.evidence, capture.started_at_ms)
            .map(Some)
    }
}

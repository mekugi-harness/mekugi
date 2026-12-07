//! Host-side sink for executor observations. The helper cannot name or write the store.
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

use crate::protocol::FsEvidenceFrame;
use codex_change_history::{
    CapturedEvidence, ChangeHistoryStore, ChangeScope, CoverageStatus, FileChangeKind,
    FileEvidence, FileState, StagedBlobWriter,
};
use codex_file_system::{AgentFsOp, AgentFsRequest, AgentFsResult};

pub(crate) struct Receipt {
    store: Result<ChangeHistoryStore, String>,
    endpoints: BTreeMap<String, Endpoints>,
    writing: Option<Writing>,
    after: bool,
    incomplete: Option<String>,
}

struct Endpoints {
    rel_path: String,
    scope: ChangeScope,
    hard_linked: bool,
    before: FileState,
    after: FileState,
}

struct Writing {
    path: String,
    writer: Option<StagedBlobWriter>,
    state: FileState,
}

impl Receipt {
    pub(crate) async fn for_request(request: &AgentFsRequest) -> Option<Self> {
        if !request.capture || matches!(request.op, AgentFsOp::ReadFile { .. }) {
            return None;
        }
        let dir = codex_protocol::shell_environment::session_tmp_path(request.session_id)
            .join("change-history");
        let store = tokio::task::spawn_blocking(move || ChangeHistoryStore::open(dir))
            .await
            .map_err(|err| err.to_string())
            .and_then(|result| result.map_err(|err| err.to_string()));
        Some(Self {
            store,
            endpoints: BTreeMap::new(),
            writing: None,
            after: false,
            incomplete: None,
        })
    }

    pub(crate) fn ingest(&mut self, frame: FsEvidenceFrame) {
        match frame {
            FsEvidenceFrame::After => self.after = true,
            FsEvidenceFrame::Exclude { path } => {
                if self.endpoints.remove(&path).is_some() {
                    self.incomplete
                        .get_or_insert_with(|| "entry became excluded".into());
                }
            }
            FsEvidenceFrame::Incomplete { reason } => {
                self.writing = None;
                self.incomplete.get_or_insert(reason);
            }
            FsEvidenceFrame::Begin {
                path,
                rel_path,
                scope,
                entry,
                hard_linked,
            } => {
                let endpoints = self.endpoints.entry(path.clone()).or_insert(Endpoints {
                    rel_path,
                    scope,
                    hard_linked: false,
                    before: FileState::Unknown,
                    after: FileState::Unknown,
                });
                endpoints.hard_linked |= hard_linked;
                let state = if entry.is_none() {
                    FileState::Missing
                } else {
                    FileState::Unknown
                };
                let writer = entry.and_then(|entry| {
                    let result =
                        self.store.as_ref().map_err(Clone::clone).and_then(|store| {
                            store.blob_writer(entry).map_err(|err| err.to_string())
                        });
                    match result {
                        Ok(writer) => Some(writer),
                        Err(err) => {
                            self.incomplete.get_or_insert(err);
                            None
                        }
                    }
                });
                self.writing = Some(Writing {
                    path,
                    writer,
                    state,
                });
            }
            FsEvidenceFrame::Bytes { chunk } => {
                if let Some(writing) = &mut self.writing
                    && let Some(writer) = &mut writing.writer
                    && let Err(err) = writer.write_all(chunk.as_ref())
                {
                    writing.writer = None;
                    self.incomplete.get_or_insert_with(|| err.to_string());
                }
            }
            FsEvidenceFrame::End => {
                if let Some(Writing {
                    path,
                    writer,
                    state,
                }) = self.writing.take()
                {
                    let state = match writer.map(StagedBlobWriter::finish).transpose() {
                        Ok(result) => result.unwrap_or(state),
                        Err(err) => {
                            self.incomplete.get_or_insert_with(|| err.to_string());
                            FileState::Unknown
                        }
                    };
                    if let Some(endpoints) = self.endpoints.get_mut(&path) {
                        if self.after {
                            endpoints.after = state;
                        } else {
                            endpoints.before = state;
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn finish(self, result: AgentFsResult) -> AgentFsResult {
        // A rejected tree or an unstarted atomic operation is not an edit.
        if !self.after {
            return result;
        }
        let mut incomplete = self.incomplete;
        let mut files = Vec::new();
        let mut unchanged = Vec::new();
        for (path, endpoints) in self.endpoints {
            let Endpoints {
                rel_path,
                scope,
                before,
                after,
                hard_linked,
            } = endpoints;
            if before == after {
                if !matches!(before, FileState::Unknown | FileState::Missing) {
                    unchanged.push(rel_path);
                }
                continue;
            }
            if hard_linked && before.content_hash() != after.content_hash() {
                incomplete.get_or_insert_with(|| "cannot restore all hard links".into());
            }
            let coverage =
                if matches!(before, FileState::Unknown) || matches!(after, FileState::Unknown) {
                    let reason = incomplete
                        .get_or_insert_with(|| "incomplete filesystem observation".into());
                    CoverageStatus::Partial {
                        reason: reason.clone(),
                    }
                } else {
                    CoverageStatus::Complete
                };
            let abs_path = PathBuf::from(path);
            let kind = FileChangeKind::from_endpoints(&before, &after);
            files.push(FileEvidence {
                abs_path,
                rel_path,
                moved_from: None,
                scope,
                kind,
                before,
                after,
                coverage,
            });
        }
        if files.is_empty() && incomplete.is_none() && unchanged.is_empty() {
            return result;
        }
        AgentFsResult::Captured {
            result: Box::new(result),
            evidence: CapturedEvidence {
                files,
                incomplete,
                unchanged,
            },
        }
    }
}

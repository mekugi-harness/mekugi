//! A shell run owns its two working-tree endpoints, not the working directory
//! chosen by the command. Only evidence acquisition uses the private index.
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use codex_change_history::{
    CapturedEvidence, ChangeHistoryStore, ChangeRecord, ChangeSourceKind, GitWorkspace,
};
use codex_file_system::FileSystemSandboxContext;
use codex_protocol::SessionId;
use codex_utils_path_uri::PathUri;

use super::{ExecCommandRequest, UnifiedExecContext};
use crate::change_evidence::{IndexStamp, Operation, index_stamp};
use crate::environment_selection::TurnEnvironmentSnapshot;

#[derive(Clone)]
struct Root {
    workspace: PathBuf,
    private: PathBuf,
}

#[derive(Default)]
pub(crate) struct ShellEvidenceRoots(HashMap<String, Root>);

impl ShellEvidenceRoots {
    pub(crate) async fn at_session_start(
        environments: &TurnEnvironmentSnapshot,
        session: SessionId,
    ) -> Self {
        let selections = environments.all_selections();
        tokio::task::spawn_blocking(move || {
            let mut roots = HashMap::new();
            for env in selections {
                let Ok(cwd) = env.cwd.to_abs_path() else {
                    continue;
                };
                match GitWorkspace::discover(cwd.as_path()) {
                    Ok(Some(workspace)) => {
                        use sha1::{Digest, Sha1};
                        let key = Sha1::digest(workspace.as_os_str().as_encoded_bytes());
                        let private = crate::exec_env::session_tmp_path(session)
                            .join("shell-index")
                            .join(format!("{key:x}"));
                        roots.insert(env.environment_id, Root { workspace, private });
                    }
                    Ok(None) => {}
                    Err(err) => tracing::warn!(%err, "could not identify Git evidence root"),
                }
            }
            Self(roots)
        })
        .await
        .unwrap_or_default()
    }

    pub(super) async fn watch(
        &self,
        request: &ExecCommandRequest,
        context: &UnifiedExecContext,
    ) -> ShellChangeWatch {
        let store_dir = context.session.change_history_dir().to_path_buf();
        let stamp_dir = store_dir.clone();
        let before_stamp = tokio::task::spawn_blocking(move || index_stamp(&stamp_dir))
            .await
            .ok()
            .flatten();
        let interval = self.begin(request, context).await;
        let ledger = context
            .session
            .watch_task_ledger(
                &context.step_context,
                Some((&context.call_id, ChangeSourceKind::GitShell)),
            )
            .await;
        ShellChangeWatch {
            store_dir,
            before_stamp,
            interval,
            ledger,
        }
    }

    async fn begin(
        &self,
        request: &ExecCommandRequest,
        context: &UnifiedExecContext,
    ) -> Option<ShellInterval> {
        let environment = &request.prepared.turn_environment;
        let id = &environment.selection.environment_id;
        let root = self.0.get(id)?.clone();
        let grants = context.step_context.turn.granted_permissions(id);
        let sandbox = environment.sandbox_context(grants);
        let mut operation = Operation::start(
            &context.session,
            &context.step_context,
            context.call_id.clone(),
            ChangeSourceKind::GitShell,
            root.workspace.clone(),
        );
        operation.metadata.summary = Some(request.prepared.hook_command.clone());
        let scan_root = root.clone();
        let scan_sandbox = sandbox.clone();
        let before = tokio::task::spawn_blocking(move || scan_root.snapshot(&scan_sandbox))
            .await
            .map_err(io::Error::other)
            .and_then(|r| r);
        Some(ShellInterval {
            root,
            sandbox,
            before,
            operation,
        })
    }
}

impl Root {
    fn snapshot(&self, sandbox: &FileSystemSandboxContext) -> io::Result<String> {
        let policy = sandbox.permissions.file_system_sandbox_policy();
        let matcher = policy.prepare_local_matching(&sandbox.policy_context())?;
        let readable = |path: &Path| {
            PathUri::from_host_native_path(path).is_ok_and(|uri| {
                matcher.resolve_access(&uri).can_read()
                    && matcher.is_read_denied(&uri).is_ok_and(|denied| !denied)
            })
        };
        GitWorkspace::snapshot(&self.workspace, &self.private, readable)
    }
}

pub(super) struct ShellChangeWatch {
    pub(super) ledger: Option<crate::change_evidence::ledger::Watch>,
    store_dir: PathBuf,
    before_stamp: Option<IndexStamp>,
    interval: Option<ShellInterval>,
}

pub(super) struct ShellEvidenceFinish {
    pub(super) record: Option<ChangeRecord>,
    pub(super) store_updated: bool,
}

impl ShellChangeWatch {
    pub(super) fn finish(
        self,
        exit_code: Option<i32>,
    ) -> Result<ShellEvidenceFinish, codex_change_history::ChangeHistoryError> {
        let record = match self.interval {
            Some(interval) => interval.finish(exit_code)?,
            None => None,
        };
        let store_updated = record.is_some() || index_stamp(&self.store_dir) != self.before_stamp;
        Ok(ShellEvidenceFinish {
            record,
            store_updated,
        })
    }
}

struct ShellInterval {
    root: Root,
    sandbox: FileSystemSandboxContext,
    before: io::Result<String>,
    operation: Operation,
}

impl ShellInterval {
    fn finish(
        mut self,
        exit_code: Option<i32>,
    ) -> Result<Option<ChangeRecord>, codex_change_history::ChangeHistoryError> {
        self.operation.metadata.exit_code = exit_code;
        let files = (|| {
            if exit_code.is_none() {
                return Err(io::Error::other("shell exit was not confirmed"));
            }
            let before = self.before?;
            let after = self.root.snapshot(&self.sandbox)?;
            if before == after {
                return Ok(Vec::new());
            }
            let store =
                ChangeHistoryStore::open(&self.operation.store_dir).map_err(io::Error::other)?;
            GitWorkspace::compare(
                &self.root.workspace,
                &self.root.private,
                &before,
                &after,
                &store,
            )
        })();
        let evidence = match files {
            Ok(files) => CapturedEvidence {
                files,
                incomplete: None,
                unchanged: Vec::new(),
            },
            Err(err) => CapturedEvidence {
                files: Vec::new(),
                incomplete: Some(err.to_string()),
                unchanged: Vec::new(),
            },
        };
        self.operation.publish(evidence)
    }
}

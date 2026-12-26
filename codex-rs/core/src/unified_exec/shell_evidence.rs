//! A shell run owns its two working-tree endpoints, not the working directory
//! chosen by the command. Only evidence acquisition uses the private index.
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use codex_change_history::{
    CapturedEvidence, ChangeHistoryStore, ChangeRecord, ChangeSourceKind, GitAction, GitActivity,
    GitSnapshot, GitWorkspace,
};
use codex_file_system::FileSystemSandboxContext;
use codex_protocol::SessionId;
use codex_utils_path_uri::PathUri;

use super::{ExecCommandRequest, UnifiedExecContext};
use crate::change_evidence::{IndexStamp, Operation, index_stamp};
use crate::environment_selection::TurnEnvironmentSnapshot;

/// Command names only select which Git facts to check. Never drop a whole
/// shell interval: even a successful checkout can also contain real edits.
fn git_activity(script: &str, cwd: &PathUri) -> GitActivity {
    use codex_shell_command::bash::{git_command_hints, literal_command_words};
    use codex_shell_command::git_argv::scan_git_invocation;

    let mut activity = GitActivity::default();
    let hints = git_command_hints(script);
    for args in &hints {
        let Some(inv) = scan_git_invocation(args, &[]) else {
            continue;
        };
        let sub = inv.command.as_str();
        match sub {
            // A newly authored commit can make an unrelated edit look like
            // a clean HEAD transition. Retain ambiguous compound scripts.
            "commit" => return GitActivity::default(),
            "worktree"
                if matches!(
                    inv.rest.first().map(String::as_str),
                    Some("add" | "move" | "remove" | "repair" | "prune" | "lock" | "unlock")
                ) =>
            {
                activity.worktrees = true
            }
            "checkout" | "reset" | "switch" | "merge" | "rebase" | "pull" | "cherry-pick"
            | "revert" => activity.update = true,
            _ => {}
        }
        let action = match sub {
            "restore" | "checkout" | "reset" => GitAction::Restore,
            "clean" if !inv.rest.iter().any(|s| s == "--dry-run" || s == "-n") => GitAction::Clean,
            "stash" => match inv.rest.first().map(String::as_str) {
                None | Some("push" | "save") => GitAction::StashPush,
                Some("pop" | "apply") => GitAction::StashApply,
                _ => continue,
            },
            _ => continue,
        };
        // With no HEAD transition, require a single literal invocation. An
        // unexecuted conditional or a second writer is not enough evidence.
        if hints.len() == 1
            && literal_command_words(script).is_some()
            && let Ok(cwd) = cwd.to_abs_path()
            && !inv
                .globals
                .iter()
                .any(|arg| arg.starts_with("--git-dir") || arg.starts_with("--work-tree"))
        {
            let mut dir = cwd.as_path().to_owned();
            let mut globals = inv.globals.iter();
            while let Some(arg) = globals.next() {
                if arg.as_str() == "-C"
                    && let Some(path) = globals.next()
                {
                    dir.push(path);
                }
            }
            activity.standalone = Some((action, dir));
        }
    }
    activity
}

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
        ShellChangeWatch {
            store_dir,
            before_stamp,
            interval,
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
        let activity = git_activity(&request.prepared.hook_command, &request.prepared.cwd);
        let scan_activity = activity.clone();
        let scan_root = root.clone();
        let scan_sandbox = sandbox.clone();
        let before =
            tokio::task::spawn_blocking(move || scan_root.snapshot(&scan_sandbox, scan_activity))
                .await
                .map_err(io::Error::other)
                .and_then(|r| r);
        Some(ShellInterval {
            root,
            sandbox,
            activity,
            before,
            operation,
        })
    }
}

impl Root {
    fn snapshot(
        &self,
        sandbox: &FileSystemSandboxContext,
        activity: GitActivity,
    ) -> io::Result<GitSnapshot> {
        let policy = sandbox.permissions.file_system_sandbox_policy();
        let matcher = policy.prepare_local_matching(&sandbox.policy_context())?;
        let readable = |path: &Path| {
            PathUri::from_host_native_path(path).is_ok_and(|uri| {
                matcher.resolve_access(&uri).can_read()
                    && matcher.is_read_denied(&uri).is_ok_and(|denied| !denied)
            })
        };
        GitWorkspace::snapshot(&self.workspace, &self.private, readable, activity)
    }
}

pub(super) struct ShellChangeWatch {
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
    activity: GitActivity,
    before: io::Result<GitSnapshot>,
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
            let after = self.root.snapshot(&self.sandbox, self.activity)?;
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

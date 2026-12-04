//! Acquire real mutation endpoints in the operation's sandbox. Captures never run on replay.
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use codex_change_history::{ChangeScope, EntryKind, EvidenceExclusions, classify_change_scope};
use codex_file_system::{AgentFsOp, AgentFsWriteFlag, FileSystemSandboxContext};
use codex_protocol::permissions::LocalFileSystemPolicyMatcher;
use codex_utils_path_uri::PathUri;
use serde::{Deserialize, Serialize};

use crate::protocol::FsEvidenceFrame;

/// Authored paths may name stdout. Only helper-originated frames may supply evidence.
#[derive(Serialize, Deserialize)]
pub(crate) struct HelperEvidence {
    pub(crate) token: uuid::Uuid,
    pub(crate) frame: FsEvidenceFrame,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct CaptureContext {
    pub(crate) sandbox: FileSystemSandboxContext,
    pub(crate) session_tmp: PathBuf,
    pub(crate) token: uuid::Uuid,
}

enum Targets {
    Follow(PathBuf),
    Copy(PathBuf),
    Named(PathBuf),
    Tree(PathBuf),
    Move(PathBuf, PathBuf),
    Ancestors(PathBuf),
}

pub(crate) struct Capture {
    context: CaptureContext,
    targets: Targets,
    paths: BTreeSet<PathBuf>,
    started: bool,
}

impl Capture {
    pub(crate) fn new(context: CaptureContext, cwd: &Path, op: &AgentFsOp) -> Option<Self> {
        let path = |name: &str| crate::agent_fs_ops::resolve(cwd, name);
        let targets = match op {
            AgentFsOp::ReadFile { .. } => return None,
            AgentFsOp::WriteFile {
                path: name,
                flag: AgentFsWriteFlag::W,
                ..
            }
            | AgentFsOp::Chmod { path: name, .. } => Targets::Follow(path(name)),
            AgentFsOp::CopyFile { dest, .. } => Targets::Copy(path(dest)),
            AgentFsOp::WriteFile {
                path: name,
                flag: AgentFsWriteFlag::Wx,
                ..
            }
            | AgentFsOp::Rm {
                path: name,
                recursive: false,
                ..
            }
            | AgentFsOp::Mkdir {
                path: name,
                recursive: false,
            } => Targets::Named(path(name)),
            AgentFsOp::Mkdir {
                path: name,
                recursive: true,
            } => Targets::Ancestors(path(name)),
            AgentFsOp::Rm {
                path: name,
                recursive: true,
                ..
            } => Targets::Tree(path(name)),
            AgentFsOp::Rename { old_path, new_path } => {
                Targets::Move(path(old_path), path(new_path))
            }
        };
        Some(Self {
            context,
            targets,
            paths: BTreeSet::new(),
            started: false,
        })
    }

    pub(crate) fn before(&mut self) {
        self.started = true;
        self.capture(false);
    }

    pub(crate) fn after(&mut self) {
        if self.started {
            self.capture(true);
        }
    }

    fn capture(&mut self, after: bool) {
        let token = self.context.token;
        let send = |frame| -> io::Result<()> {
            let mut out = io::stdout().lock();
            serde_json::to_writer(&mut out, &HelperEvidence { token, frame })?;
            out.write_all(b"\n")?;
            out.flush()
        };
        if after && send(FsEvidenceFrame::After).is_err() {
            return;
        }
        let result = (|| -> io::Result<()> {
            let policy = self
                .context
                .sandbox
                .permissions
                .file_system_sandbox_policy();
            let matching = policy.prepare_local_matching(&self.context.sandbox.policy_context())?;
            let cwd = self.context.sandbox.cwd.to_abs_path()?;
            let mut roots = self
                .context
                .sandbox
                .workspace_roots
                .iter()
                .map(|root| fs::canonicalize(root.to_abs_path()?))
                .collect::<io::Result<Vec<_>>>()?;
            if roots.is_empty() {
                roots.push(fs::canonicalize(&cwd)?);
            }
            let mut observation = Observation {
                exclusions: EvidenceExclusions::new(roots.clone()),
                roots,
                matching,
                session_tmp: &self.context.session_tmp,
                send: &send,
            };
            if !after {
                observation.plan(&self.targets, &mut self.paths)?;
            }
            for path in &self.paths {
                if let Err(err) = observation.snapshot(path) {
                    send(FsEvidenceFrame::Incomplete {
                        reason: format!("observe {}: {err}", path.display()),
                    })?;
                }
            }
            Ok(())
        })();
        if let Err(err) = result {
            let _ = send(FsEvidenceFrame::Incomplete {
                reason: err.to_string(),
            });
        }
    }
}

struct Observation<'a> {
    exclusions: EvidenceExclusions,
    roots: Vec<PathBuf>,
    matching: LocalFileSystemPolicyMatcher<'a>,
    session_tmp: &'a Path,
    send: &'a dyn Fn(FsEvidenceFrame) -> io::Result<()>,
}

impl Observation<'_> {
    fn eligible(&mut self, path: &Path, directory: bool) -> io::Result<bool> {
        let readable = |path: &Path| {
            PathUri::from_host_native_path(path)
                .ok()
                .is_some_and(|uri| {
                    self.matching
                        .is_read_denied(&uri)
                        .is_ok_and(|denied| !denied)
                        && self.matching.resolve_access(&uri).can_read()
                })
        };
        if !readable(path) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "evidence read not permitted",
            ));
        }
        Ok(!self.exclusions.ignored_with(path, directory, readable)?)
    }

    fn endpoint(&mut self, operand: &Path, follow: bool) -> io::Result<Option<PathBuf>> {
        if operand.as_os_str().is_empty() {
            return Ok(None);
        }
        // The admission spelling and the actual endpoint are independent exclusions.
        let directory = fs::metadata(operand).is_ok_and(|m| m.is_dir());
        if !self.eligible(operand, directory)? {
            return Ok(None);
        }
        let path = resolve_endpoint(operand, follow)?;
        Ok(self.eligible(&path, directory)?.then_some(path))
    }

    fn plan(&mut self, targets: &Targets, paths: &mut BTreeSet<PathBuf>) -> io::Result<()> {
        match targets {
            Targets::Follow(operand) => paths.extend(self.endpoint(operand, true)?),
            Targets::Copy(operand) => {
                // libuv can unlink the destination entry after a failed copy through a link.
                paths.extend(self.endpoint(operand, false)?);
                paths.extend(self.endpoint(operand, true)?);
            }
            Targets::Named(operand) => paths.extend(self.endpoint(operand, false)?),
            Targets::Ancestors(operand) => {
                for ancestor in operand.ancestors() {
                    match fs::symlink_metadata(ancestor) {
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {
                            paths.extend(self.endpoint(ancestor, false)?)
                        }
                        Ok(_) => break,
                        Err(err) => return Err(err),
                    }
                }
            }
            Targets::Tree(operand) => {
                if let Some(root) = self.endpoint(operand, false)? {
                    self.tree(&root, None, paths)?;
                }
            }
            Targets::Move(from, to) => {
                let from = self.endpoint(from, false)?;
                let to = self.endpoint(to, false)?;
                if let (Some(root), other) = (&from, &to) {
                    self.tree(root, other.as_deref(), paths)?;
                }
                if let Some(dest) = &to {
                    paths.insert(dest.clone());
                    // A rename may replace an empty directory but not a populated one.
                    if from.is_none() {
                        (self.send)(FsEvidenceFrame::Incomplete {
                            reason: "rename includes an excluded source".into(),
                        })?;
                    }
                } else if from.is_some() {
                    (self.send)(FsEvidenceFrame::Incomplete {
                        reason: "rename includes an excluded destination".into(),
                    })?;
                }
            }
        }
        Ok(())
    }

    fn tree(
        &mut self,
        root: &Path,
        other: Option<&Path>,
        paths: &mut BTreeSet<PathBuf>,
    ) -> io::Result<()> {
        let mut pending = vec![root.to_owned()];
        while let Some(path) = pending.pop() {
            let result = (|| -> io::Result<()> {
                let directory = match fs::symlink_metadata(&path) {
                    Ok(meta) => meta.is_dir(),
                    Err(err) if err.kind() == io::ErrorKind::NotFound => false,
                    Err(err) => return Err(err),
                };
                let included = self.eligible(&path, directory)?;
                if let Some(dest) = other {
                    let mut peer = dest.to_owned();
                    peer.extend(
                        path.strip_prefix(root)
                            .map_err(io::Error::other)?
                            .components(),
                    );
                    if self.eligible(&peer, directory)? {
                        paths.insert(peer);
                    } else {
                        (self.send)(FsEvidenceFrame::Incomplete {
                            reason: "tree includes excluded entries".into(),
                        })?;
                    }
                }
                if !included {
                    (self.send)(FsEvidenceFrame::Incomplete {
                        reason: "tree includes excluded entries".into(),
                    })?;
                    return Ok(());
                }
                paths.insert(path.clone());
                if directory {
                    for child in fs::read_dir(&path)? {
                        match child {
                            Ok(child) => pending.push(child.path()),
                            Err(err) => (self.send)(FsEvidenceFrame::Incomplete {
                                reason: err.to_string(),
                            })?,
                        }
                    }
                }
                Ok(())
            })();
            if let Err(err) = result {
                (self.send)(FsEvidenceFrame::Incomplete {
                    reason: format!("enumerate {}: {err}", path.display()),
                })?;
            }
        }
        Ok(())
    }

    fn snapshot(&mut self, path: &Path) -> io::Result<()> {
        // Do not reinterpret a substituted parent as the same recorded endpoint.
        if resolve_endpoint(path, false)? != path {
            return Err(io::Error::other("endpoint parent changed"));
        }
        let path_str = path
            .to_str()
            .ok_or_else(|| io::Error::other("unrepresentable evidence path"))?;
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => Some(meta),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err),
        };
        if !self.eligible(path, meta.as_ref().is_some_and(fs::Metadata::is_dir))? {
            return (self.send)(FsEvidenceFrame::Exclude {
                path: path_str.to_string(),
            });
        }
        let root = self.roots.iter().find(|root| path.starts_with(root));
        let rel_path = root
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned();
        let scope = if path.starts_with(self.session_tmp) {
            ChangeScope::Ephemeral
        } else if root.is_some() {
            ChangeScope::Workspace
        } else {
            classify_change_scope(
                path.parent().unwrap_or(path),
                &self.roots[0],
                Some(self.session_tmp),
            )
        };
        let kind = meta
            .as_ref()
            .map(|m| {
                #[cfg(unix)]
                let mode = {
                    use std::os::unix::fs::PermissionsExt;
                    m.permissions().mode() & 0o7777
                };
                #[cfg(not(unix))]
                let mode = if m.permissions().readonly() {
                    0o444
                } else {
                    0o666
                };
                if m.is_dir() {
                    Ok(EntryKind::Directory { mode })
                } else if m.is_symlink() {
                    Ok(EntryKind::Symlink)
                } else if m.is_file() {
                    Ok(EntryKind::Regular { mode })
                } else {
                    Err(io::Error::other("special entry cannot be restored"))
                }
            })
            .transpose()?;
        #[cfg(unix)]
        let hard_linked = {
            use std::os::unix::fs::MetadataExt;
            meta.as_ref().is_some_and(|m| !m.is_dir() && m.nlink() > 1)
        };
        #[cfg(not(unix))]
        let hard_linked = false;
        (self.send)(FsEvidenceFrame::Begin {
            hard_linked,
            path: path_str.into(),
            rel_path,
            scope,
            entry: kind.clone(),
        })?;
        match kind {
            Some(EntryKind::Regular { .. }) => {
                let mut file = crate::no_follow::open_file(path)?;
                let mut bytes = vec![0; codex_file_system::FILE_READ_CHUNK_SIZE];
                loop {
                    match file.read(&mut bytes) {
                        Ok(0) => break,
                        Ok(n) => (self.send)(FsEvidenceFrame::Bytes {
                            chunk: bytes[..n].to_vec().into(),
                        })?,
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                        Err(err) => return Err(err),
                    }
                }
            }
            Some(EntryKind::Symlink) => {
                let link = fs::read_link(path)?;
                (self.send)(FsEvidenceFrame::Bytes {
                    chunk: link.as_os_str().as_encoded_bytes().to_vec().into(),
                })?;
            }
            _ => {}
        }
        (self.send)(FsEvidenceFrame::End)
    }
}

// Preserve missing targets of dangling links. Canonicalizing only the longest
// existing parent would capture the link itself instead of the file created.
fn resolve_endpoint(path: &Path, follow: bool) -> io::Result<PathBuf> {
    let mut pending = path.to_owned();
    // Track followed missing-target links for cycle detection without copying file content.
    let mut seen = BTreeSet::new();
    let mut suffix = Vec::new();
    let mut follow = follow;
    loop {
        if follow {
            match fs::canonicalize(&pending) {
                Ok(mut path) => {
                    path.extend(suffix.iter().rev());
                    return Ok(path);
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        let Some(parent) = pending.parent() else {
            return Err(io::Error::other("no endpoint parent"));
        };
        if follow && let Ok(target) = fs::read_link(&pending) {
            if !seen.insert(pending.clone()) {
                return Err(io::Error::other("evidence link cycle"));
            }
            pending = parent.join(target);
        } else if let Some(name) = pending.file_name() {
            suffix.push(name.to_owned());
            pending = parent.to_owned();
            follow = true;
        } else {
            return fs::canonicalize(pending);
        }
    }
}

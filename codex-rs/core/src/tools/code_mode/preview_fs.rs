//! A replay reads a cell's immutable executor observations and changes only
//! its own overlay. No authored filesystem operation is dispatched here.

mod baseline;
mod operations;

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use codex_code_mode::CodeModePreviewFs;
use codex_code_mode::CodeModeSessionResultFuture;
use codex_file_system::AgentFsOp;
use codex_file_system::PreviewEntry;
use codex_file_system::PreviewEntryKind as Kind;
use serde_json::Value;
use serde_json::json;

pub(super) use baseline::Baseline;

// Resource limits belong to disposable preview, never to actual fs operations.
const MAX_ENTRIES: usize = 1024;
const MAX_BYTES: usize = 4 << 20;

/// Exact endpoints for a reached entry, independent of its display encoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PreviewImage {
    Missing,
    File { bytes: Arc<[u8]>, mode: u32 },
    Directory { mode: u32 },
    Symlink { target: Arc<str> },
}

#[derive(Clone, Debug)]
pub(super) struct PreviewChange {
    /// Resolved target, relative to the executor cwd when beneath it.
    pub(super) path: String,
    pub(super) before: PreviewImage,
    pub(super) after: PreviewImage,
    /// State immediately before a reached synthetic writeFile. Complete
    /// writes and unreached provisional operations never set this field.
    pub(super) before_last_write: Option<PreviewImage>,
}

#[derive(Clone)]
struct Node {
    facts: PreviewEntry,
    projected_mode: bool,
}

impl From<PreviewEntry> for Node {
    fn from(facts: PreviewEntry) -> Self {
        Self {
            facts,
            projected_mode: false,
        }
    }
}

impl Node {
    fn image(&self) -> Result<PreviewImage, Stop> {
        let mode = self.facts.mode & 0o7777;
        Ok(match self.facts.kind {
            Kind::Missing => PreviewImage::Missing,
            Kind::File => PreviewImage::File {
                bytes: self.facts.bytes.clone().ok_or(Stop::Unavailable)?,
                mode,
            },
            Kind::Directory => PreviewImage::Directory { mode },
            Kind::Symlink => PreviewImage::Symlink {
                target: self.facts.link.as_deref().ok_or(Stop::Unavailable)?.into(),
            },
        })
    }

    fn missing(mut self) -> Self {
        self.facts.kind = Kind::Missing;
        self.facts.identity = None;
        self.facts.link = None;
        self.facts.writable = self.facts.entry_writable;
        self.facts.bytes = None;
        self.facts.children = None;
        self.projected_mode = false;
        self
    }

    fn set_mode(&mut self, mode: u32) {
        self.facts.mode = mode & 0o7777;
        self.projected_mode = true;
        // For chmod the executor established ownership, or the caller is
        // privileged. An uncertain access after removing bits stops replay.
        let write_bits = if self.facts.kind == Kind::Directory {
            0o300
        } else {
            0o200
        };
        self.facts.writable &= mode & write_bits == write_bits;
    }
}

#[derive(Clone)]
struct Draft {
    before: PreviewImage,
    after: Node,
}

pub(super) struct Overlay {
    baseline: Arc<Baseline>,
    drafts: BTreeMap<PathBuf, Draft>,
    // Read/write aliases share the changed inode even when only one name was
    // mentioned by a mutator. Unlink and rename change names, not inode data.
    inodes: HashMap<(u64, u64), Node>,
    draft_names: HashMap<(u64, u64), usize>,
    last_write: Option<(PathBuf, PreviewImage)>,
    written_bytes: usize,
}

impl Overlay {
    pub(super) fn new(baseline: Arc<Baseline>) -> Self {
        Self {
            baseline,
            drafts: BTreeMap::new(),
            inodes: HashMap::new(),
            draft_names: HashMap::new(),
            last_write: None,
            written_bytes: 0,
        }
    }

    pub(super) fn changes(&self) -> Vec<PreviewChange> {
        self.drafts
            .iter()
            .filter_map(|(path, draft)| {
                let after = self.current(draft.after.clone()).image().ok()?;
                let before_last_write = self
                    .last_write
                    .as_ref()
                    .filter(|(target, _)| target == path)
                    .map(|(_, before)| before.clone());
                // A partial overwrite that currently equals the baseline can
                // still need its preceding complete draft at the open frontier.
                if after == draft.before
                    && before_last_write
                        .as_ref()
                        .is_none_or(|prior| prior == &after)
                {
                    return None;
                }
                let display_path = self
                    .baseline
                    .cwd_if_known()
                    .and_then(|cwd| path.strip_prefix(cwd).ok())
                    .unwrap_or(path);
                Some(PreviewChange {
                    path: if display_path.as_os_str().is_empty() {
                        ".".into()
                    } else {
                        display_path.to_str()?.into()
                    },
                    before: draft.before.clone(),
                    after,
                    before_last_write,
                })
            })
            .collect()
    }

    fn current(&self, mut node: Node) -> Node {
        if let Some(inode) = node.facts.identity.and_then(|id| self.inodes.get(&id)) {
            node.facts.mode = inode.facts.mode;
            node.facts.size = inode.facts.size;
            node.projected_mode = inode.projected_mode;
            if inode.projected_mode {
                node.facts.writable &= inode.facts.writable;
            }
            node.facts.bytes.clone_from(&inode.facts.bytes);
        }
        node
    }

    async fn node(&self, path: &Path, contents: bool) -> Result<Node, Stop> {
        let node = if let Some(draft) = self.drafts.get(path) {
            let node = &draft.after;
            if !contents || node.facts.kind != Kind::Directory || node.facts.children.is_some() {
                node.clone()
            } else {
                let mut dir = node.clone();
                dir.facts.children = self.baseline.entry(path, true).await?.facts.children;
                dir
            }
        } else {
            self.baseline.entry(path, contents).await?
        };
        Ok(self.current(node))
    }

    async fn resolve(&self, name: &str, follow: bool) -> Result<(PathBuf, Node), Stop> {
        if name.is_empty() {
            return Err(Stop::Missing);
        }
        if name.len() > 4096 {
            return Err(Stop::Unavailable);
        }
        let cwd = self.baseline.cwd().await?;
        let mut path = if name.starts_with('/') {
            PathBuf::from("/")
        } else {
            cwd.to_owned()
        };
        let mut parts = VecDeque::new();
        prepend(name, &mut parts);
        let mut links = 0;
        while let Some(part) = parts.pop_front() {
            let parent = self.node(&path, false).await?;
            if parent.projected_mode
                && parent.facts.kind == Kind::Directory
                && parent.facts.mode & 0o100 == 0
            {
                return Err(Stop::Unavailable);
            }
            match parent.facts.kind {
                Kind::Directory => {}
                Kind::Missing => return Err(Stop::Missing),
                _ => return Err(Stop::NotDirectory),
            }
            match part.as_str() {
                "." => continue,
                ".." => {
                    path.pop();
                    continue;
                }
                _ => path.push(part),
            }
            let node = self.node(&path, false).await?;
            if node.facts.kind == Kind::Symlink && (follow || !parts.is_empty()) {
                links += 1;
                if links > 40 {
                    return Err(Stop::Unavailable);
                }
                let node = self.endpoint(&path, node).await?;
                let link = node.facts.link.as_deref().ok_or(Stop::Unavailable)?;
                if link.starts_with('/') {
                    path = PathBuf::from("/");
                } else {
                    path.pop();
                }
                prepend(link, &mut parts);
            }
        }
        let node = self.node(&path, false).await?;
        // Preserve exclusions on the authored side of a followed directory
        // link as well as exclusions on the resolved target. Don't normalize
        // a link/.. pair against the controller's filesystem.
        let spelled = cwd.join(name);
        if spelled != path {
            if spelled
                .components()
                .any(|part| part == std::path::Component::ParentDir)
            {
                // The resolver already admitted each actually traversed entry.
                // For alias/child/.., also check the lexical prefix up to .. .
                let mut prefix = PathBuf::new();
                for part in spelled.components() {
                    if part == std::path::Component::ParentDir {
                        break;
                    }
                    prefix.push(part);
                }
                self.baseline.admit_path(&prefix, true).await?;
            } else {
                self.baseline
                    .admit_path(&spelled, node.facts.kind == Kind::Directory)
                    .await?;
            }
        }
        Ok((path, node))
    }

    async fn endpoint(&self, path: &Path, node: Node) -> Result<Node, Stop> {
        if node.facts.kind == Kind::File && node.facts.bytes.is_none()
            || node.facts.kind == Kind::Symlink && node.facts.link.is_none()
        {
            self.node(path, true).await
        } else {
            Ok(node)
        }
    }

    // All unavailable dependencies are checked before publishing a mutation.
    fn put(&mut self, path: PathBuf, before: PreviewImage, after: Node) {
        let old = self
            .drafts
            .get(&path)
            .and_then(|draft| draft.after.facts.identity);
        if old != after.facts.identity {
            if let Some(names) = old.and_then(|id| self.draft_names.get_mut(&id)) {
                *names -= 1;
            }
            if let Some(id) = after.facts.identity {
                *self.draft_names.entry(id).or_default() += 1;
            }
        }
        self.drafts
            .entry(path)
            .and_modify(|draft| draft.after = after.clone())
            .or_insert(Draft { before, after });
    }

    async fn original(&self, path: &Path, node: &Node) -> Result<PreviewImage, Stop> {
        if let Some(draft) = self.drafts.get(path) {
            return Ok(draft.before.clone());
        }
        if node
            .facts
            .identity
            .is_some_and(|id| self.inodes.contains_key(&id))
        {
            // Another name for this inode was already edited. Its projected
            // bytes cannot stand in for this entry's original baseline.
            return self
                .baseline
                .entry(path, node.facts.kind == Kind::File)
                .await?
                .image();
        }
        node.image()
    }

    fn new_alias_cost(&self, path: &Path, node: &Node) -> usize {
        if !self.drafts.contains_key(path)
            && node
                .facts
                .identity
                .is_some_and(|id| self.inodes.contains_key(&id))
        {
            node.facts.bytes.as_deref().map_or(0, <[u8]>::len)
        } else {
            0
        }
    }
}

fn prepend(name: &str, parts: &mut VecDeque<String>) {
    if name.ends_with('/') && name != "/" {
        parts.push_front(".".into());
    }
    for part in name.split('/').rev().filter(|part| !part.is_empty()) {
        parts.push_front(part.to_owned());
    }
}

#[derive(Clone, Copy)]
enum Stop {
    Unavailable,
    Missing,
    Exists,
    CrossDevice,
    NotDirectory,
    IsDirectory,
}

fn reply(error: Stop, op: &AgentFsOp) -> Option<Value> {
    // These errno values are identical on the
    // supported POSIX executors. Other failures stop the revision.
    let errno = match error {
        Stop::Unavailable => return None,
        Stop::Missing => libc::ENOENT,
        Stop::Exists => libc::EEXIST,
        Stop::CrossDevice => libc::EXDEV,
        Stop::NotDirectory => libc::ENOTDIR,
        Stop::IsDirectory => libc::EISDIR,
    };
    let (syscall, path, dest) = match op {
        AgentFsOp::ReadFile { .. } if matches!(error, Stop::IsDirectory) => ("read", None, None),
        AgentFsOp::ReadFile { path } | AgentFsOp::WriteFile { path, .. } => {
            ("open", Some(path), None)
        }
        AgentFsOp::CopyFile { src, dest } => ("copyfile", Some(src), Some(dest)),
        AgentFsOp::Rename { old_path, new_path } => ("rename", Some(old_path), Some(new_path)),
        AgentFsOp::Rm { path, .. } if matches!(error, Stop::IsDirectory) => {
            ("rm", Some(path), None)
        }
        AgentFsOp::Rm { path, .. } => ("lstat", Some(path), None),
        AgentFsOp::Mkdir { path, .. } => ("mkdir", Some(path), None),
        AgentFsOp::Chmod { path, .. } => ("chmod", Some(path), None),
    };
    let error = codex_exec_server::agent_fs_syscall_error(
        errno,
        syscall,
        path.map(String::as_str),
        dest.map(String::as_str),
    );
    Some(json!({"error":error}))
}

impl CodeModePreviewFs for Overlay {
    fn apply<'a>(&'a mut self, op: Value) -> CodeModeSessionResultFuture<'a, Option<Value>> {
        Box::pin(async move {
            let partial = op.get("partial").and_then(Value::as_bool) == Some(true);
            let Ok(op) = serde_json::from_value::<AgentFsOp>(op) else {
                return Ok(None);
            };
            let result = self.execute(&op, partial).await;
            if partial {
                // The V8 side must not resume from provisional syntax.
                return Ok(None);
            }
            Ok(match result {
                Ok(value) => Some(json!({"value":value})),
                Err(error) => reply(error, &op),
            })
        })
    }
}

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use codex_file_system::ExecutorFileSystem;
use codex_file_system::FileSystemSandboxContext;
use codex_file_system::PreviewEntryRequest;
use codex_protocol::SessionId;
use futures::FutureExt;
use futures::future::BoxFuture;
use futures::future::Shared;
use tokio::sync::Mutex;

use super::Kind;
use super::MAX_BYTES;
use super::MAX_ENTRIES;
use super::Node;
use super::Stop;
use crate::session::step_context::StepContext;
use crate::tools::handlers::resolve_tool_environment;

/// Immutable, lazily acquired input shared by all revisions of one cell.
pub(in crate::tools::code_mode) struct Baseline {
    executor: Option<(Arc<dyn ExecutorFileSystem>, FileSystemSandboxContext)>,
    session_id: SessionId,
    task_directory: Option<PathBuf>,
    cwd: Shared<BoxFuture<'static, Option<Arc<PathBuf>>>>,
    cache: Mutex<Cache>,
}

#[cfg(all(test, unix))]
#[path = "overlay_tests.rs"]
mod tests;

#[derive(Default)]
struct Cache {
    // Keep one admitted read alive across superseded callers. Polling is
    // serialized by the cache lock. Retiring the cell drops the read itself.
    pending: Option<(PathBuf, bool, BoxFuture<'static, Option<Node>>)>,
    nodes: HashMap<PathBuf, Option<Node>>,
    file_images: HashMap<(u64, u64), Node>,
    bytes: usize,
}

impl Baseline {
    pub(super) fn is_task_file(&self, path: &Path) -> bool {
        self.task_directory.as_deref().is_some_and(|dir| {
            codex_change_history::task_ledger::matches(dir, path, &self.session_id.to_string())
        })
    }

    pub(in crate::tools::code_mode) fn new(
        step: Arc<StepContext>,
        session_id: SessionId,
        task_directory: Option<&Path>,
    ) -> Self {
        let executor = resolve_tool_environment(&step.environments, None)
            .ok()
            .map(|env| {
                let grants = step.turn.granted_permissions(&env.selection.environment_id);
                (
                    env.environment().get_filesystem(),
                    env.sandbox_context(grants),
                )
            });
        Self::with_executor(executor, session_id, task_directory)
    }

    fn with_executor(
        executor: Option<(Arc<dyn ExecutorFileSystem>, FileSystemSandboxContext)>,
        session_id: SessionId,
        task_directory: Option<&Path>,
    ) -> Self {
        let source = executor.clone();
        let cwd = async move {
            let (fs, sandbox) = source?;
            if !cfg!(unix) {
                return None;
            }
            let canonical = fs.canonicalize(&sandbox.cwd, Some(&sandbox)).await.ok()?;
            Some(Arc::new(canonical.to_abs_path().ok()?.into_path_buf()))
        }
        .boxed()
        .shared();
        Self {
            executor,
            session_id,
            task_directory: task_directory.map(Path::to_path_buf),
            cwd,
            cache: Mutex::default(),
        }
    }

    pub(super) fn cwd_if_known(&self) -> Option<&Path> {
        Some(self.cwd.peek()?.as_ref()?.as_path())
    }

    pub(super) async fn cwd(&self) -> Result<&Path, Stop> {
        self.cwd.clone().await.ok_or(Stop::Unavailable)?;
        self.cwd_if_known().ok_or(Stop::Unavailable)
    }

    #[expect(
        clippy::await_holding_invalid_type,
        reason = "serialize baseline cache misses across concurrent revisions"
    )]
    pub(super) async fn entry(&self, path: &Path, contents: bool) -> Result<Node, Stop> {
        // Serialize misses (including lazy directory listings) across concurrent
        // revisions. Cancellation while acquiring an entry publishes nothing.
        let mut cache = self.cache.lock().await;
        self.acquire(&mut cache, path, contents).await
    }

    async fn acquire(&self, cache: &mut Cache, path: &Path, contents: bool) -> Result<Node, Stop> {
        if let Some(node) = cache.nodes.get(path) {
            let node = node.as_ref().ok_or(Stop::Unavailable)?;
            if contents
                && node.facts.kind == Kind::File
                && node.facts.bytes.is_none()
                && let Some(image) = node
                    .facts
                    .identity
                    .and_then(|id| cache.file_images.get(&id))
            {
                let mut snapshot = node.clone();
                snapshot.facts.bytes.clone_from(&image.facts.bytes);
                snapshot.facts.mode = image.facts.mode;
                snapshot.facts.size = image.facts.size;
                // Shared storage still represents a separate path in a
                // directory move or removal shown by the renderer.
                let cost = snapshot.facts.bytes.as_deref().map_or(0, <[u8]>::len);
                if cost > MAX_BYTES.saturating_sub(cache.bytes) {
                    return Err(Stop::Unavailable);
                }
                cache.bytes += cost;
                cache.nodes.insert(path.to_owned(), Some(snapshot.clone()));
                return Ok(snapshot);
            }
            if !contents
                || match node.facts.kind {
                    Kind::File => node.facts.bytes.is_some(),
                    Kind::Directory => node.facts.children.is_some(),
                    Kind::Symlink => node.facts.link.is_some(),
                    Kind::Missing => true,
                }
            {
                return Ok(node.clone());
            }
        } else if cache.nodes.len() >= MAX_ENTRIES {
            return Err(Stop::Unavailable);
        }
        let (fs, sandbox) = self.executor.as_ref().ok_or(Stop::Unavailable)?;
        let remaining = MAX_BYTES.saturating_sub(cache.bytes);
        if cache
            .pending
            .as_ref()
            .is_none_or(|(previous, full, _)| previous != path || *full != contents)
        {
            let request = PreviewEntryRequest {
                path: path.to_str().ok_or(Stop::Unavailable)?.to_owned(),
                sandbox: sandbox.clone(),
                session_id: Some(self.session_id),
                contents,
                max_bytes: remaining,
            };
            let fs = Arc::clone(fs);
            let read = async move {
                fs.preview_entry(request)
                    .await
                    .ok()
                    .flatten()
                    .map(Node::from)
            }
            .boxed();
            cache.pending = Some((path.to_owned(), contents, read));
        }
        let observed = cache
            .pending
            .as_mut()
            .ok_or(Stop::Unavailable)?
            .2
            .as_mut()
            .await;
        cache.pending = None;
        let observed = observed.filter(|node| {
            cache
                .nodes
                .get(path)
                .and_then(Option::as_ref)
                .is_none_or(|old| {
                    old.facts.kind == node.facts.kind
                        && old.facts.identity == node.facts.identity
                        && old.facts.mode == node.facts.mode
                })
        });
        if let Some(node) = &observed {
            let cost = node.facts.bytes.as_ref().map_or(0, |b| b.len())
                + node.facts.children.as_ref().map_or(0, |names| {
                    names.iter().map(|n| n.len() + size_of::<String>()).sum()
                });
            if cost > remaining {
                return Err(Stop::Unavailable);
            }
            cache.bytes += cost;
            if node.facts.kind == Kind::File
                && node.facts.bytes.is_some()
                && let Some(id) = node.facts.identity
            {
                cache.file_images.insert(id, node.clone());
            }
        }
        cache.nodes.insert(path.to_owned(), observed.clone());
        observed.ok_or(Stop::Unavailable)
    }
}

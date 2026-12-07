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
use ignore::gitignore::Gitignore;
use ignore::gitignore::GitignoreBuilder;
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
    cwd: Shared<BoxFuture<'static, Option<Arc<PathBuf>>>>,
    roots: Shared<BoxFuture<'static, Option<Arc<[PathBuf]>>>>,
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
    rules: HashMap<PathBuf, [Gitignore; 2]>,
    admitted: HashMap<(PathBuf, bool), bool>,
    bytes: usize,
    rule_bytes: usize,
}

impl Baseline {
    pub(in crate::tools::code_mode) fn new(step: Arc<StepContext>, session_id: SessionId) -> Self {
        let executor = resolve_tool_environment(&step.environments, None)
            .ok()
            .map(|env| {
                let grants = step.turn.granted_permissions(&env.selection.environment_id);
                (
                    env.environment().get_filesystem(),
                    env.sandbox_context(grants),
                )
            });
        Self::with_executor(executor, session_id)
    }

    fn with_executor(
        executor: Option<(Arc<dyn ExecutorFileSystem>, FileSystemSandboxContext)>,
        session_id: SessionId,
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
        let cwd_root = cwd.clone();
        let source = executor.clone();
        let roots = async move {
            let (fs, sandbox) = source?;
            let mut roots = Vec::new();
            for root in &sandbox.workspace_roots {
                if root == &sandbox.cwd {
                    roots.push((*cwd_root.clone().await?).clone());
                } else {
                    roots.push(
                        fs.canonicalize(root, Some(&sandbox))
                            .await
                            .ok()?
                            .to_abs_path()
                            .ok()?
                            .into_path_buf(),
                    );
                }
            }
            if roots.is_empty() {
                roots.push((*cwd_root.await?).clone());
            }
            Some(Arc::from(roots))
        }
        .boxed()
        .shared();
        Self {
            executor,
            session_id,
            cwd,
            roots,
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
        let node = self.acquire(&mut cache, path, false).await?;
        self.admit(&mut cache, path, node.facts.kind == Kind::Directory)
            .await?;
        if !contents {
            return Ok(node);
        }
        self.acquire(&mut cache, path, true).await
    }

    #[expect(
        clippy::await_holding_invalid_type,
        reason = "serialize baseline cache admission across concurrent revisions"
    )]
    pub(super) async fn admit_path(&self, path: &Path, dir: bool) -> Result<(), Stop> {
        let mut cache = self.cache.lock().await;
        self.admit(&mut cache, path, dir).await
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

    async fn admit(&self, cache: &mut Cache, path: &Path, dir: bool) -> Result<(), Stop> {
        let key = (path.to_owned(), dir);
        if let Some(allowed) = cache.admitted.get(&key) {
            return allowed.then_some(()).ok_or(Stop::Unavailable);
        }
        if cache.admitted.len() >= MAX_ENTRIES * 2 {
            return Err(Stop::Unavailable);
        }
        let result = self.evaluate_rules(cache, path, dir).await;
        cache.admitted.insert(key, result.is_ok());
        result
    }

    async fn evaluate_rules(&self, cache: &mut Cache, path: &Path, dir: bool) -> Result<(), Stop> {
        let roots = self.roots.clone().await.ok_or(Stop::Unavailable)?;
        let Some(root) = roots
            .iter()
            .filter(|r| path.starts_with(r))
            .min_by_key(|r| r.components().count())
        else {
            return Ok(());
        };
        let mut parent = root.to_owned();
        let mut matchers = Vec::new();
        for part in path
            .strip_prefix(root)
            .map_err(|_| Stop::Unavailable)?
            .iter()
        {
            if !cache.rules.contains_key(&parent) {
                let mut compiled = [Gitignore::empty(), Gitignore::empty()];
                for (name, slot) in [".ignore", ".gitignore"].into_iter().zip(&mut compiled) {
                    let file = parent.join(name);
                    let meta = self.acquire(cache, &file, false).await?;
                    if meta.facts.kind == Kind::File {
                        let node = self.acquire(cache, &file, true).await?;
                        let bytes = node.facts.bytes.ok_or(Stop::Unavailable)?;
                        // Compiling globs can cost substantially more memory
                        // than retaining their text, especially many tiny rules.
                        cache.rule_bytes += bytes.len();
                        if cache.rule_bytes > 256 << 10 {
                            return Err(Stop::Unavailable);
                        }
                        let rules = str::from_utf8(&bytes).map_err(|_| Stop::Unavailable)?;
                        let mut builder = GitignoreBuilder::new(&parent);
                        for rule in rules.lines() {
                            builder
                                .add_line(None, rule)
                                .map_err(|_| Stop::Unavailable)?;
                        }
                        *slot = builder.build().map_err(|_| Stop::Unavailable)?;
                    }
                }
                cache.rules.insert(parent.clone(), compiled);
            }
            matchers.push(parent.clone());
            parent.push(part);
            // .ignore has priority over .gitignore. Within each class the
            // deepest match wins. An ignored directory is never traversed.
            let mut decided = false;
            for i in 0..2 {
                for directory in matchers.iter().rev() {
                    let rule = cache.rules[directory][i].matched(&parent, parent != path || dir);
                    if rule.is_ignore() {
                        return Err(Stop::Unavailable);
                    }
                    if rule.is_whitelist() {
                        decided = true;
                        break;
                    }
                }
                if decided {
                    break;
                }
            }
        }
        Ok(())
    }
}

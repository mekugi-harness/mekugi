use super::*;
use base64::Engine as _;
use codex_file_system::AgentFsEncoding;
use codex_file_system::AgentFsWriteFlag;
use std::collections::BTreeSet;

impl Overlay {
    pub(super) async fn execute(
        &mut self,
        op: &AgentFsOp,
        partial: bool,
        decoding: TextDecoding,
    ) -> Result<Option<String>, Stop> {
        match op {
            AgentFsOp::ReadFile { path, encoding } => {
                let (path, node) = self.resolve(path, true).await?;
                match node.facts.kind {
                    Kind::Missing => return Err(Stop::Missing),
                    Kind::Directory => return Err(Stop::IsDirectory),
                    Kind::Symlink => return Err(Stop::Unavailable),
                    Kind::File => {
                        if node.projected_mode && node.facts.mode & 0o400 == 0 {
                            return Err(Stop::Unavailable);
                        }
                        let node = self.endpoint(&path, node).await?;
                        let bytes = node.facts.bytes.ok_or(Stop::Unavailable)?;
                        if *encoding == Some(AgentFsEncoding::Base64) {
                            return Ok(Some(
                                base64::engine::general_purpose::STANDARD.encode(&bytes),
                            ));
                        }
                        return match (std::str::from_utf8(&bytes), decoding) {
                            (Ok(text), _) => Ok(Some(text.to_owned())),
                            (Err(_), TextDecoding::Strict) => Err(Stop::InvalidUtf8),
                            (Err(_), TextDecoding::Lossy) => {
                                Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
                            }
                        };
                    }
                }
            }
            AgentFsOp::WriteFile {
                path,
                data,
                flag,
                mode,
                encoding,
            } => {
                let exclusive = *flag == AgentFsWriteFlag::Wx;
                let (target, node) = self.resolve(path, !exclusive).await?;
                if exclusive && node.facts.kind != Kind::Missing {
                    return Err(Stop::Exists);
                }
                let bytes: std::borrow::Cow<'_, [u8]> = match encoding {
                    Some(AgentFsEncoding::Base64) => {
                        let decoded = base64::engine::general_purpose::STANDARD
                            .decode(data.as_bytes())
                            .map_err(|_| Stop::Unavailable)?;
                        std::borrow::Cow::Owned(decoded)
                    }
                    Some(AgentFsEncoding::Utf8) | None => {
                        std::borrow::Cow::Borrowed(data.as_bytes())
                    }
                };
                if bytes.len() > MAX_BYTES {
                    return Err(Stop::Unavailable);
                }
                let before = self
                    .replace_file(&target, node, bytes.as_ref().into(), *mode)
                    .await?;
                if partial {
                    self.last_write = Some((target, before));
                }
            }
            AgentFsOp::CopyFile { src, dest } => {
                let (source_path, source) = self.resolve(src, true).await?;
                match source.facts.kind {
                    Kind::Missing => return Err(Stop::Missing),
                    // Some platform copy failures have partial effects.
                    Kind::Directory | Kind::Symlink => return Err(Stop::Unavailable),
                    Kind::File => {}
                }
                let source = self.endpoint(&source_path, source).await?;
                if source.projected_mode && source.facts.mode & 0o400 == 0 {
                    return Err(Stop::Unavailable);
                }
                let (target, node) = self.resolve(dest, true).await?;
                if !node.facts.writable {
                    return Err(Stop::Unavailable);
                }
                if source_path != target && !same_inode(&source, &node) {
                    // libuv copies at most the source's initial stat length.
                    // A readable pseudo-file can report a length of zero.
                    let bytes = source.facts.bytes.ok_or(Stop::Unavailable)?;
                    let limit = usize::try_from(source.facts.size).unwrap_or(usize::MAX);
                    let bytes = if bytes.len() > limit {
                        Arc::from(&bytes[..limit])
                    } else {
                        bytes
                    };
                    self.replace_file(&target, node, bytes, Some(source.facts.mode))
                        .await?;
                }
            }
            AgentFsOp::Chmod { path, mode } => {
                let (path, node) = self.resolve(path, true).await?;
                if node.facts.kind == Kind::Missing {
                    return Err(Stop::Missing);
                }
                if !node.facts.chmodable {
                    return Err(Stop::Unavailable);
                }
                let mut node = self.endpoint(&path, node).await?;
                if node.facts.mode == mode & 0o7777 {
                    return Ok(None);
                }
                let cost = self.new_alias_cost(&path, &node);
                if cost > MAX_BYTES - self.written_bytes {
                    return Err(Stop::Unavailable);
                }
                let before = self.original(&path, &node).await?;
                node.set_mode(*mode);
                self.written_bytes += cost;
                self.record_inode(&node);
                self.put(path, before, node);
            }
            AgentFsOp::Mkdir {
                path, recursive, ..
            } => return self.mkdir(path, *recursive).await,
            AgentFsOp::Rm {
                path,
                recursive,
                force,
            } => self.remove(path, *recursive, *force).await?,
            AgentFsOp::Rename { old_path, new_path } => self.rename(old_path, new_path).await?,
        }
        Ok(None)
    }

    fn record_inode(&mut self, node: &Node) {
        if let Some(id) = node.facts.identity {
            self.inodes.insert(id, node.clone());
        }
    }

    async fn replace_file(
        &mut self,
        path: &Path,
        node: Node,
        bytes: Arc<[u8]>,
        mode: Option<u32>,
    ) -> Result<PreviewImage, Stop> {
        match node.facts.kind {
            Kind::Directory => return Err(Stop::IsDirectory),
            Kind::Symlink => return Err(Stop::Unavailable),
            _ => {}
        }
        if !node.facts.writable {
            return Err(Stop::Unavailable);
        }
        let mut node = self.endpoint(path, node).await?;
        let before = node.image()?;
        if node.facts.bytes.as_deref() == Some(&*bytes)
            && mode.is_none_or(|mode| mode == node.facts.mode)
        {
            return Ok(before);
        }
        // The renderer receives logical targets, not the shared Arc. A write
        // through a hardlink also updates other already-displayed names.
        let names = node
            .facts
            .identity
            .and_then(|id| self.draft_names.get(&id))
            .copied()
            .unwrap_or(0);
        let names = (names + usize::from(!self.drafts.contains_key(path))).max(1);
        let cost = bytes.len().saturating_mul(names);
        if cost > MAX_BYTES - self.written_bytes {
            return Err(Stop::Unavailable);
        }
        let original = self.original(path, &node).await?;
        if node.facts.mode & 0o6000 != 0 {
            // A write may clear set-ID bits depending on executor privileges.
            return Err(Stop::Unavailable);
        }
        if node.facts.kind == Kind::Missing {
            self.check_parent(path).await?;
            node.facts.kind = Kind::File;
            node.set_mode(node.facts.default_file_mode);
            node.facts.chmodable = true;
        }
        if let Some(mode) = mode {
            node.set_mode(mode);
        }
        node.facts.size = bytes.len() as u64;
        node.facts.bytes = Some(bytes);
        self.record_inode(&node);
        self.put(path.to_owned(), original, node);
        self.written_bytes += cost;
        Ok(before)
    }

    async fn check_parent(&self, path: &Path) -> Result<Node, Stop> {
        let parent = self
            .node(path.parent().ok_or(Stop::Unavailable)?, false)
            .await?;
        if parent.facts.kind == Kind::Missing {
            return Err(Stop::Missing);
        }
        if parent.facts.kind != Kind::Directory {
            return Err(Stop::NotDirectory);
        }
        if !parent.facts.writable {
            return Err(Stop::Unavailable);
        }
        Ok(parent)
    }

    async fn mkdir(&mut self, name: &str, recursive: bool) -> Result<Option<String>, Stop> {
        // Peel exactly one separator per ENOENT, preserving the first created
        // name's spelling just as the real executor does.
        let mut pending = vec![name];
        let mut first = None;
        let mut journal = Vec::new();
        let result = async {
            while let Some(name) = pending.pop() {
                let stripped = name.trim_end_matches('/');
                let lookup = if stripped.is_empty() { name } else { stripped };
                let (path, mut node) = match self.resolve(lookup, false).await {
                    Err(Stop::Missing) if recursive => {
                        let (parent, _) = name.rsplit_once('/').ok_or(Stop::Missing)?;
                        if parent.is_empty() {
                            return Err(Stop::Missing);
                        }
                        pending.extend([name, parent]);
                        continue;
                    }
                    result => result?,
                };
                if node.facts.kind != Kind::Missing {
                    if !recursive {
                        return Err(Stop::Exists);
                    }
                    if node.facts.kind == Kind::Symlink {
                        (_, node) = self.resolve(lookup, true).await?;
                    }
                    match node.facts.kind {
                        Kind::Directory => continue,
                        _ if !pending.is_empty() => return Err(Stop::NotDirectory),
                        Kind::Missing => return Err(Stop::Missing),
                        _ => return Err(Stop::Exists),
                    }
                }
                if !node.facts.entry_writable {
                    return Err(Stop::Unavailable);
                }
                let parent = self.check_parent(&path).await?;
                node.facts.kind = Kind::Directory;
                node.facts.chmodable = true;
                node.facts.writable = true;
                node.set_mode(node.facts.default_dir_mode);
                node.facts.local_tree = parent.facts.local_tree;
                node.facts.children = Some(Arc::from([]));
                journal.push((path.clone(), self.drafts.get(&path).cloned()));
                self.put(path, PreviewImage::Missing, node);
                if recursive && first.is_none() {
                    first = Some(name.to_owned());
                }
            }
            Ok(first)
        }
        .await;
        if result.is_err() {
            for (path, previous) in journal.into_iter().rev() {
                if let Some(draft) = previous {
                    self.drafts.insert(path, draft);
                } else {
                    self.drafts.remove(&path);
                }
            }
        }
        result
    }

    async fn children(&self, path: &Path) -> Result<BTreeSet<String>, Stop> {
        let dir = self.node(path, true).await?;
        let mut names: BTreeSet<_> = dir
            .facts
            .children
            .ok_or(Stop::Unavailable)?
            .iter()
            .cloned()
            .collect();
        for (entry, draft) in self.drafts.range(path.to_owned()..) {
            if !entry.starts_with(path) {
                break;
            }
            if entry.parent() == Some(path) {
                let name = entry
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or(Stop::Unavailable)?;
                if draft.after.facts.kind == Kind::Missing {
                    names.remove(name);
                } else {
                    names.insert(name.to_owned());
                }
            }
        }
        Ok(names)
    }

    async fn tree(&self, root: PathBuf, removal: bool) -> Result<Vec<(PathBuf, Node)>, Stop> {
        let mut result = Vec::new();
        let mut pending = vec![root];
        while let Some(path) = pending.pop() {
            if removal {
                // Do not list a directory that would require approval.
                let entry = self.node(&path, false).await?;
                if !entry.facts.entry_writable
                    || entry.facts.kind == Kind::Directory && !entry.facts.local_tree
                {
                    return Err(Stop::Unavailable);
                }
            }
            let node = self.node(&path, true).await?;
            if node.facts.kind == Kind::Missing {
                return Err(Stop::Unavailable);
            }
            if node.facts.kind == Kind::Directory {
                let names = self.children(&path).await?;
                if removal && !names.is_empty() && !node.facts.writable {
                    return Err(Stop::Unavailable);
                }
                if names.len() + pending.len() + result.len() >= MAX_ENTRIES {
                    return Err(Stop::Unavailable);
                }
                pending.extend(names.iter().map(|name| path.join(name)));
            }
            result.push((path, node));
        }
        Ok(result)
    }

    async fn remove(&mut self, name: &str, recursive: bool, force: bool) -> Result<(), Stop> {
        let (path, node) = match self.resolve(name, false).await {
            Err(Stop::Missing) if force => return Ok(()),
            result => result?,
        };
        if node.facts.kind == Kind::Missing {
            return if force { Ok(()) } else { Err(Stop::Missing) };
        }
        if node.facts.kind == Kind::Directory && !recursive {
            return Err(Stop::IsDirectory);
        }
        if ambiguous_entry(name) {
            // The directory selector in "link/" followed the final link
            // during lookup. Recursive removal must leave both entries alone.
            let entry = name.trim_end_matches('/');
            if recursive
                && node.facts.kind == Kind::Directory
                && node.facts.local_tree
                && !entry.is_empty()
                && entry != name
                && self.resolve(entry, false).await?.1.facts.kind == Kind::Symlink
            {
                return Ok(());
            }
            return Err(Stop::Unavailable);
        }
        self.check_parent(&path).await?;
        if !node.facts.entry_writable {
            return Err(Stop::Unavailable);
        }
        let entries = if node.facts.kind == Kind::Directory {
            self.tree(path, true).await?
        } else {
            vec![(path.clone(), self.endpoint(&path, node).await?)]
        };
        let mut removed = Vec::with_capacity(entries.len());
        for (path, node) in entries {
            let original = self.original(&path, &node).await?;
            removed.push((path, original, node.missing()));
        }
        for (path, original, missing) in removed {
            self.put(path, original, missing);
        }
        Ok(())
    }

    async fn rename(&mut self, old: &str, new: &str) -> Result<(), Stop> {
        if ambiguous_entry(old) || ambiguous_entry(new) {
            return Err(Stop::Unavailable);
        }
        let (from, source) = self.resolve(old, false).await?;
        if source.facts.kind == Kind::Missing {
            return Err(Stop::Missing);
        }
        let (to, destination) = self.resolve(new, false).await?;
        let old_parent = self.check_parent(&from).await?;
        let new_parent = self.check_parent(&to).await?;
        if !source.facts.entry_writable || !destination.facts.entry_writable {
            return Err(Stop::Unavailable);
        }
        if from == to || same_inode(&source, &destination) {
            return Ok(());
        }
        if old_parent
            .facts
            .identity
            .zip(new_parent.facts.identity)
            .is_some_and(|(a, b)| a.0 != b.0)
        {
            return Err(Stop::CrossDevice);
        }
        if from.starts_with(&to) || to.starts_with(&from) {
            return Err(Stop::Unavailable);
        }
        match (source.facts.kind, destination.facts.kind) {
            (Kind::Directory, Kind::Directory) if !self.children(&to).await?.is_empty() => {
                return Err(Stop::Unavailable);
            }
            (Kind::Directory, Kind::File | Kind::Symlink) => return Err(Stop::NotDirectory),
            (Kind::File | Kind::Symlink, Kind::Directory) => return Err(Stop::IsDirectory),
            _ => {}
        }
        let entries = self.tree(from.clone(), false).await?;
        let mut moved = Vec::with_capacity(entries.len());
        let mut cost = 0usize;
        for (src, node) in entries {
            cost += self.new_alias_cost(&src, &node);
            if cost > MAX_BYTES - self.written_bytes {
                return Err(Stop::Unavailable);
            }
            let dest = to.join(src.strip_prefix(&from).map_err(|_| Stop::Unavailable)?);
            // Path::join("") retains a trailing separator, which would change
            // the executor's lstat semantics for file and symlink entries.
            let dest = if src == from { to.clone() } else { dest };
            let previous = self.node(&dest, false).await?;
            if !previous.facts.entry_writable {
                return Err(Stop::Unavailable);
            }
            let prev = self.endpoint(&dest, previous).await?;
            let source_before = self.original(&src, &node).await?;
            let dest_before = self.original(&dest, &prev).await?;
            moved.push((src, source_before, node, dest, dest_before));
        }
        self.written_bytes += cost;
        for (src, original, mut node, dest, previous) in moved {
            self.put(src, original, node.clone().missing());
            // A local directory moved outside the exempt roots cannot confer
            // its old recursive-removal exemption at the new name.
            node.facts.local_tree &= new_parent.facts.local_tree;
            self.put(dest, previous, node);
        }
        Ok(())
    }
}

fn same_inode(left: &Node, right: &Node) -> bool {
    left.facts.identity.is_some() && left.facts.identity == right.facts.identity
}

// A trailing directory selector does not name the same link entry as lstat.
fn ambiguous_entry(name: &str) -> bool {
    matches!(name.rsplit('/').next(), Some("" | "." | ".."))
}

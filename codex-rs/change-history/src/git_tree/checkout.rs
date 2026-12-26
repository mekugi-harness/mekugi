//! Verify Git operations against private, byte-exact shell deltas. A command
//! name is only a hint; missing or ambiguous Git facts keep the evidence.
use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use super::{checked, git, invalid, oid, path_from_git};

/// Git facts worth sampling for this invocation. Ordinary commands need none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitActivity {
    pub worktrees: bool,
    pub update: bool,
    pub standalone: Option<(GitAction, PathBuf)>,
}

/// Actions that can change the working tree without moving HEAD. Use these
/// only for a single Git command in an identified working directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitAction {
    Restore,
    Clean,
    StashPush,
    StashApply,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Checkouts {
    heads: BTreeMap<PathBuf, String>,
    index: Option<Index>,
    stash: Option<(PathBuf, String)>,
}

#[derive(Debug, PartialEq, Eq)]
struct Index {
    root: PathBuf,
    action: GitAction,
    entries: BTreeMap<PathBuf, String>,
}

impl Checkouts {
    pub(super) fn capture(
        root: &Path,
        activity: &GitActivity,
        readable: &impl Fn(&Path) -> bool,
    ) -> Self {
        if activity == &GitActivity::default() {
            return Self::default();
        }
        Self::read(root, activity, readable).unwrap_or_default()
    }

    fn read(
        root: &Path,
        activity: &GitActivity,
        readable: &impl Fn(&Path) -> bool,
    ) -> io::Result<Self> {
        let output = checked(git(root).args(["worktree", "list", "--porcelain", "-z"]))?;
        let mut state = Self::default();
        let mut fields = output.split(|b| *b == 0);
        while let Some(record) = fields.next().filter(|r| !r.is_empty()) {
            let path = path_from_git(
                record
                    .strip_prefix(b"worktree ")
                    .ok_or_else(|| invalid("invalid worktree"))?,
            )?;
            let mut head = None;
            for field in fields.by_ref().take_while(|f| !f.is_empty()) {
                if let Some(id) = field.strip_prefix(b"HEAD ") {
                    head = Some(id);
                }
            }
            let (Ok(prefix), Some(head)) = (path.strip_prefix(root), head) else {
                continue;
            };
            if readable(&path) && path.canonicalize().is_ok_and(|real| real == path) {
                state.heads.insert(prefix.to_owned(), oid(head)?);
            }
        }
        if !state.heads.contains_key(Path::new("")) {
            return Err(invalid("missing session worktree"));
        }
        if let Some((action, cwd)) = &activity.standalone
            && cwd.starts_with(root)
            && readable(cwd)
            && let Ok(cwd) = cwd.canonicalize()
            && let Ok(relative) = cwd.strip_prefix(root)
            && let Some(prefix) = relative.ancestors().find(|p| state.heads.contains_key(*p))
        {
            match action {
                GitAction::Restore | GitAction::Clean => {
                    state.index = Index::read(root, prefix, *action).ok();
                }
                GitAction::StashApply | GitAction::StashPush => {
                    if let Ok(bytes) =
                        checked(git(root).args(["rev-parse", "--verify", "refs/stash"]))
                        && let Ok(id) = oid(&bytes)
                    {
                        state.stash = Some((prefix.to_owned(), id));
                    }
                }
            }
        }
        Ok(state)
    }

    pub(super) fn changes(&self, after: &Self, root: &Path, activity: &GitActivity) -> Changes {
        let mut changes = Changes::default();
        if self.heads.is_empty() || after.heads.is_empty() {
            return changes;
        }
        // The private Git repository always uses SHA-1. A missing linked
        // checkout has the empty tree as its baseline, not a missing index.
        const EMPTY: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
        for (path, old) in &self.heads {
            match after.heads.get(path) {
                Some(new) if activity.update && old != new => changes.add(root, path, old, new),
                None if activity.worktrees => changes.add(root, path, old, EMPTY),
                _ => {}
            }
        }
        if activity.worktrees {
            for (path, new) in &after.heads {
                if !self.heads.contains_key(path) {
                    changes.add(root, path, EMPTY, new);
                }
            }
        }
        match &activity.standalone {
            Some((GitAction::StashPush, _)) if self.stash != after.stash => {
                if let Some((path, stash)) = &after.stash
                    && let Some(head) = after.heads.get(path)
                {
                    changes.add(root, path, stash, head);
                }
            }
            Some((GitAction::StashApply, _)) => {
                if let Some((path, stash)) = &self.stash
                    && let Some(head) = self.heads.get(path)
                {
                    changes.add(root, path, head, stash);
                }
            }
            _ => {}
        }
        changes
    }

    pub(super) fn matches_index(&self, after: &Self, path: &Path, mode: &str, id: &str) -> bool {
        let (Some(old), Some(new)) = (&self.index, &after.index) else {
            return false;
        };
        if old.root != new.root
            || old.action != new.action
            || self.heads.get(&old.root) != after.heads.get(&new.root)
        {
            return false;
        }
        let Ok(name) = path.strip_prefix(&old.root) else {
            return false;
        };
        let before = old.entries.get(name);
        let after = new.entries.get(name);
        match old.action {
            GitAction::Clean => mode == "000000" && before.is_none() && after.is_none(),
            GitAction::Restore => {
                before == after && after.is_some_and(|entry| entry == &format!("{mode} {id} 0"))
            }
            GitAction::StashPush | GitAction::StashApply => false,
        }
    }
}

impl Index {
    fn read(root: &Path, prefix: &Path, action: GitAction) -> io::Result<Self> {
        let output = checked(git(&root.join(prefix)).args(["ls-files", "--stage", "-z"]))?;
        let mut entries = BTreeMap::new();
        for record in output.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let tab = record
                .iter()
                .position(|b| *b == b'\t')
                .ok_or_else(|| invalid("missing Git entry name"))?;
            let meta = std::str::from_utf8(&record[..tab]).map_err(io::Error::other)?;
            entries.insert(path_from_git(&record[tab + 1..])?, meta.to_owned());
        }
        Ok(Self {
            root: prefix.to_owned(),
            action,
            entries,
        })
    }
}

#[derive(Default)]
pub(super) struct Changes(BTreeMap<PathBuf, Vec<u8>>);

impl Changes {
    fn add(&mut self, root: &Path, prefix: &Path, old: &str, new: &str) {
        let Ok(diff) = checked(
            git(root)
                .env("GIT_NO_LAZY_FETCH", "1")
                .env("GIT_NO_REPLACE_OBJECTS", "1")
                .args([
                    "diff-tree",
                    "-r",
                    "--raw",
                    "-z",
                    "--no-renames",
                    "--no-abbrev",
                    old,
                    new,
                    "--",
                ]),
        ) else {
            return;
        };
        let mut fields = diff.split(|b| *b == 0);
        while let (Some(header), Some(path)) = (fields.next(), fields.next()) {
            if let Ok(name) = path_from_git(path) {
                self.0.insert(prefix.join(name), header.to_vec());
            }
        }
    }

    // Identical raw headers prove both endpoint modes and object IDs (or
    // absence) match. Never omit dirty files, untracked additions or conflicts
    // merely because they reside under a changed checkout.
    pub(super) fn matches(&self, path: &Path, header: &str) -> bool {
        self.0
            .get(path)
            .is_some_and(|expected| expected == header.as_bytes())
    }
}

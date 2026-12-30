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
    heads: BTreeMap<PathBuf, Head>,
    index: Option<Index>,
    stash: Option<(PathBuf, String)>,
}

#[derive(Debug, PartialEq, Eq)]
struct Index {
    root: PathBuf,
    action: GitAction,
    entries: BTreeMap<PathBuf, String>,
}

/// Git operations are local to each checkout in the inventory. Keep a
/// handle to its object store even if a linked worktree goes away.
#[derive(Debug, PartialEq, Eq)]
struct Head {
    common: PathBuf,
    linked: bool,
    id: String,
}

impl Head {
    fn read(dir: &Path, activity: &GitActivity) -> io::Result<Self> {
        let output = checked(git(dir).args([
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--verify",
            "HEAD",
        ]))?;
        // Split at the last separator: Git paths may themselves contain LF.
        let output = output.strip_suffix(b"\n").unwrap_or(&output);
        let mut lines = output.rsplitn(2, |b| *b == b'\n');
        let id = oid(lines.next().unwrap_or_default())?;
        let common = path_from_git(
            lines
                .next()
                .ok_or_else(|| invalid("missing Git directory"))?,
        )?;
        // A plain launch can contain the sole visible linked checkout.
        // Its Git directory, not a sibling checkout, proves registration.
        let linked = if activity.worktrees {
            let git_dir = checked(git(dir).args(["rev-parse", "--absolute-git-dir"]))?;
            path_from_git(git_dir.strip_suffix(b"\n").unwrap_or(&git_dir))?
                .starts_with(common.join("worktrees"))
        } else {
            false
        };
        Ok(Self { common, id, linked })
    }
}

impl Checkouts {
    pub(super) fn capture<'a>(
        root: &Path,
        directories: impl Iterator<Item = &'a Path>,
        activity: &GitActivity,
        readable: &impl Fn(&Path) -> bool,
    ) -> Self {
        let mut state = Self::default();
        if activity == &GitActivity::default() {
            return state;
        }
        for dir in directories {
            if let Ok(prefix) = dir.strip_prefix(root)
                && let Ok(head) = Head::read(dir, activity)
            {
                state.heads.insert(prefix.to_owned(), head);
            }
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
                    if let Ok(bytes) = checked(git(&root.join(prefix)).args([
                        "rev-parse",
                        "--verify",
                        "refs/stash",
                    ])) && let Ok(id) = oid(&bytes)
                    {
                        state.stash = Some((prefix.to_owned(), id));
                    }
                }
            }
        }
        state
    }

    pub(super) fn changes(&self, after: &Self, root: &Path, activity: &GitActivity) -> Changes {
        let mut changes = Changes::default();
        // The private Git repository always uses SHA-1. A missing linked
        // checkout has the empty tree as its baseline, not a missing index.
        const EMPTY: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
        for (path, old) in &self.heads {
            match after.heads.get(path) {
                Some(new) if activity.update && old.common == new.common && old.id != new.id => {
                    changes.add(root, path, new, &old.id, &new.id);
                }
                None if activity.worktrees && old.linked => {
                    changes.add(root, path, old, &old.id, EMPTY);
                }
                _ => {}
            }
        }
        if activity.worktrees {
            for (path, new) in &after.heads {
                if !self.heads.contains_key(path) && new.linked {
                    changes.add(root, path, new, EMPTY, &new.id);
                }
            }
        }
        match &activity.standalone {
            Some((GitAction::StashPush, _)) if self.stash != after.stash => {
                if let Some((path, stash)) = &after.stash
                    && let Some(head) = after.heads.get(path)
                {
                    changes.add(root, path, head, stash, &head.id);
                }
            }
            Some((GitAction::StashApply, _)) => {
                if let Some((path, stash)) = &self.stash
                    && let Some(head) = self.heads.get(path)
                {
                    changes.add(root, path, head, &head.id, stash);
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
    fn add(&mut self, root: &Path, prefix: &Path, head: &Head, old: &str, new: &str) {
        // Project just the launch subtree for an enclosing checkout; a
        // nested checkout contributes its entire tree under its prefix.
        let repo = if prefix.as_os_str().is_empty() {
            root
        } else {
            &head.common
        };
        let Ok(diff) = checked(
            git(repo)
                .env("GIT_NO_LAZY_FETCH", "1")
                .env("GIT_NO_REPLACE_OBJECTS", "1")
                .args([
                    "diff-tree",
                    "-r",
                    "--raw",
                    "-z",
                    "--no-renames",
                    "--no-abbrev",
                    if prefix.as_os_str().is_empty() {
                        "--relative"
                    } else {
                        "--no-relative"
                    },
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

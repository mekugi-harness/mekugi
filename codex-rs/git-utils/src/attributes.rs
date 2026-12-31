use std::borrow::Cow;
use std::path::Path;
use std::path::PathBuf;

use gix::Repository;
use gix::attrs::StateRef;
use gix::bstr::BStr;

const DIFF_COLLAPSE_ATTRIBUTES: [&str; 2] = ["linguist-generated", "mekugi-ignore"];

/// Evaluates Git attributes (`linguist-generated` and `mekugi-ignore`) for
/// paths inside a Git worktree without spawning subprocesses.
pub struct DiffAttributeMatcher {
    repo: Repository,
    work_dir: PathBuf,
    canonical_work_dir: Option<PathBuf>,
    stack: gix::worktree::Stack,
    outcome: gix::attrs::search::Outcome,
}

impl DiffAttributeMatcher {
    /// Opens the Git repository containing `workspace_root` and prepares a
    /// reusable attribute stack honoring `.gitattributes`,
    /// `.git/info/attributes`, and user Git attributes files (plus system
    /// Git attributes on non-Windows platforms; Windows skips system config to
    /// avoid spawning `git`).
    ///
    /// Returns `None` when `workspace_root` is not inside a Git worktree or
    /// the repository cannot be inspected.
    pub fn open(workspace_root: &Path) -> Option<Self> {
        let mut permissions = gix::open::Permissions::default();
        // On Windows, obtaining Git's installation-specific system config can launch Git.
        permissions.config.system = !cfg!(windows);
        permissions.attributes.system = !cfg!(windows);
        permissions.config.env = false;
        let options = gix::open::Options::default().permissions(permissions);
        let repo = gix::ThreadSafeRepository::discover_opts(
            workspace_root,
            Default::default(),
            gix::sec::trust::Mapping {
                full: options.clone(),
                reduced: options,
            },
        )
        .ok()?
        .to_thread_local();
        let work_dir = repo.workdir()?.to_path_buf();
        let canonical_work_dir = std::fs::canonicalize(&work_dir)
            .ok()
            .filter(|canonical| canonical != &work_dir);
        let index = repo.index_or_empty().ok()?;
        let stack = repo
            .attributes(
                &index,
                gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
                gix::worktree::stack::state::ignore::Source::IdMapping,
                None,
            )
            .ok()?
            .detach();
        let outcome = stack.selected_attribute_matches(DIFF_COLLAPSE_ATTRIBUTES);
        Some(Self {
            repo,
            work_dir,
            canonical_work_dir,
            stack,
            outcome,
        })
    }

    /// Returns `true` when `abs_path` lies within the repository worktree and
    /// either `linguist-generated` or `mekugi-ignore` is set or `true`.
    pub fn is_generated_or_ignored(&mut self, abs_path: &Path) -> bool {
        let Some(rel_path) = self.worktree_relative_path(abs_path) else {
            return false;
        };
        let Ok(platform) = self.stack.at_entry(
            rel_path.as_ref(),
            Some(gix::index::entry::Mode::FILE),
            &self.repo.objects,
        ) else {
            return false;
        };
        platform.matching_attributes(&mut self.outcome);
        self.outcome
            .iter_selected()
            .any(|entry| match entry.assignment.state {
                StateRef::Set => true,
                StateRef::Value(value) => value.as_bstr().eq_ignore_ascii_case(b"true"),
                StateRef::Unset | StateRef::Unspecified => false,
            })
    }

    fn worktree_relative_path<'a>(&self, abs_path: &'a Path) -> Option<Cow<'a, BStr>> {
        if let Some(rel) = abs_path.strip_prefix(&self.work_dir).ok().or_else(|| {
            self.canonical_work_dir
                .as_deref()
                .and_then(|canonical| abs_path.strip_prefix(canonical).ok())
        }) {
            if rel.as_os_str().is_empty() {
                return None;
            }
            let bstr = gix::path::os_str_into_bstr(rel.as_os_str()).ok()?;
            return Some(gix::path::to_unix_separators_on_windows(bstr));
        }
        let canonical = std::fs::canonicalize(abs_path).ok()?;
        let rel = canonical.strip_prefix(&self.work_dir).ok().or_else(|| {
            self.canonical_work_dir
                .as_deref()
                .and_then(|canonical_dir| canonical.strip_prefix(canonical_dir).ok())
        })?;
        if rel.as_os_str().is_empty() {
            return None;
        }
        let bstr = gix::path::os_str_into_bstr(rel.as_os_str()).ok()?;
        Some(Cow::Owned(
            gix::path::to_unix_separators_on_windows(bstr).into_owned(),
        ))
    }
}

#[cfg(test)]
#[path = "attributes_tests.rs"]
mod tests;

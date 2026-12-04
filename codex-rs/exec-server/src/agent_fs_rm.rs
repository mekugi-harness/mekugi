//! Classify recursive removals on the executor, retaining the directory
//! and its parent until the review decision has been consumed.
use serde::Deserialize;
use serde::Serialize;
#[cfg(not(unix))]
use std::io;
#[cfg(not(unix))]
use std::path::Path;
use std::path::PathBuf;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::PreparedTree;
#[cfg(unix)]
pub(crate) use unix::ProtectedHome;
#[cfg(unix)]
pub(crate) use unix::prepare;
#[cfg(unix)]
pub(crate) use unix::preview_local_tree;

/// Executor facts used only when the helper encounters an actual directory.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct RemovalRoots {
    pub(crate) home: Result<ProtectedHome, String>,
    pub(crate) session_tmp: PathBuf,
}

#[derive(Debug)]
pub(crate) enum Removal {
    Done,
    Review { path: PathBuf, tree: PreparedTree },
}

#[cfg(not(unix))]
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct ProtectedHome;

#[cfg(not(unix))]
impl ProtectedHome {
    pub(crate) fn capture(_path: &Path) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(not(unix))]
#[derive(Debug)]
pub(crate) struct PreparedTree;

#[cfg(not(unix))]
impl PreparedTree {
    pub(crate) fn remove(
        self,
        _home: &ProtectedHome,
        _before: impl FnOnce(),
    ) -> Result<(), crate::agent_fs_error::Failure> {
        Err(io::Error::from(io::ErrorKind::Unsupported).into())
    }
}

#[cfg(not(unix))]
pub(crate) fn prepare(
    _cwd: &Path,
    _roots: Option<&RemovalRoots>,
    _path: &str,
    _recursive: bool,
    _force: bool,
    _before: impl FnOnce(),
) -> Result<Removal, crate::agent_fs_error::Failure> {
    Err(io::Error::from(io::ErrorKind::Unsupported).into())
}

#[cfg(all(test, unix))]
#[path = "agent_fs_rm/removal_tests.rs"]
mod tests;

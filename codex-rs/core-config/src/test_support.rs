use codex_utils_absolute_path::AbsolutePathBuf;
pub use codex_utils_absolute_path::test_support::PathBufExt;
pub use codex_utils_absolute_path::test_support::PathExt;
use std::path::PathBuf;
use tempfile::TempDir;

pub fn test_absolute_path(unix_path: &str) -> AbsolutePathBuf {
    let path = if cfg!(windows) {
        let stripped = unix_path.trim_start_matches('/');
        PathBuf::from(format!(r"C:\{}", stripped.replace('/', r"\")))
    } else {
        PathBuf::from(unix_path)
    };
    AbsolutePathBuf::from_absolute_path(path).expect("test path should be absolute")
}

pub trait TempDirExt {
    fn abs(&self) -> AbsolutePathBuf;
}

impl TempDirExt for TempDir {
    fn abs(&self) -> AbsolutePathBuf {
        self.path().abs()
    }
}

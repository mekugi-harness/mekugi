use codex_utils_path::SymlinkWritePaths;
use codex_utils_path::resolve_symlink_write_paths;
use std::fs::File;
use std::fs::TryLockError;
use std::io;
use std::path::Path;
use std::time::Duration;
use std::time::Instant;
use tokio::task;

/// Exclusive access to a config target across cooperating processes. Acquire
/// before loading a layer for a version check and hold through publication.
/// The OS releases the lock on close or exit. Never unlink the sidecar, since
/// waiters must keep locking the same file across atomic config replacements.
#[must_use = "dropping the guard releases the config write lock"]
pub struct ConfigWriteLock {
    paths: SymlinkWritePaths,
    _file: File,
}

impl ConfigWriteLock {
    #[tracing::instrument(skip_all)]
    pub async fn acquire(config_path: &Path) -> io::Result<Self> {
        let config_path = config_path.to_owned();
        task::spawn_blocking(move || Self::acquire_blocking(&config_path))
            .await
            .map_err(io::Error::other)?
    }

    pub fn acquire_blocking(config_path: &Path) -> io::Result<Self> {
        let paths = resolve_symlink_write_paths(config_path)?;
        let lock_path = paths.write_path.with_added_extension("lock");
        if let Some(parent) = lock_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut options = File::options();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(&lock_path)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { paths, _file: file }),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("timed out locking {}", lock_path.display()),
                    ));
                }
                Err(TryLockError::Error(err)) => return Err(err),
            }
        }
    }

    /// Use the same target for the read, lock and atomic replacement.
    pub fn paths(&self) -> &SymlinkWritePaths {
        &self.paths
    }
}

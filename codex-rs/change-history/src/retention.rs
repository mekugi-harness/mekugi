//! Age-based removal of whole session stores under `CODEX_HOME/change-history`.
//! Archive and delete remove a thread's store directly; this bounds the rest.
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;

/// A store with no new record for this long is removed.
pub const STALE_STORE_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Outcome of [`prune_stale_stores`].
#[derive(Debug, Default)]
pub struct StorePrune {
    pub removed: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, io::Error)>,
}

/// Removes each store directory under `root` whose last record write is older
/// than `max_age` at `now`. Symlinks and files are left alone; a missing root
/// prunes nothing.
pub fn prune_stale_stores(
    root: &Path,
    max_age: Duration,
    now: SystemTime,
) -> io::Result<StorePrune> {
    let mut prune = StorePrune::default();
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(prune),
        Err(err) => return Err(err),
    };
    for entry in entries {
        let path = entry?.path();
        let stale = std::fs::symlink_metadata(&path).and_then(|metadata| {
            if !metadata.is_dir() {
                return Ok(false);
            }
            let written = last_write(&path, metadata.modified()?);
            Ok(now.duration_since(written).is_ok_and(|age| age > max_age))
        });
        match stale {
            Ok(false) => {}
            Ok(true) => match std::fs::remove_dir_all(&path) {
                Ok(()) => prune.removed.push(path),
                Err(err) => prune.failed.push((path, err)),
            },
            Err(err) => prune.failed.push((path, err)),
        }
    }
    Ok(prune)
}

/// Recording a change rewrites `index.json` and adds a file under `records/`,
/// so the newest of those and the store directory marks its last write.
fn last_write(store: &Path, directory: SystemTime) -> SystemTime {
    ["index.json", "records"]
        .into_iter()
        .filter_map(|name| std::fs::metadata(store.join(name)).ok()?.modified().ok())
        .fold(directory, SystemTime::max)
}

#[cfg(test)]
#[path = "retention_tests.rs"]
mod tests;

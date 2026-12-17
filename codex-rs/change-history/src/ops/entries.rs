use std::fs;
use std::io;
use std::path::Path;

use crate::ChangeHistoryError;
use crate::ChangeHistoryStore;
use crate::ChangeScope;
use crate::EntryKind;
use crate::FileState;

pub(super) fn conflict(path: &Path, reason: impl Into<String>) -> ChangeHistoryError {
    ChangeHistoryError::DriftConflict {
        path: path.to_owned(),
        reason: reason.into(),
    }
}

pub(super) fn storage(path: &Path, error: io::Error) -> ChangeHistoryError {
    ChangeHistoryError::Storage(format!("{}: {error}", path.display()))
}

#[cfg(unix)]
fn unix_mode(metadata: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o7777
}

#[cfg(not(unix))]
fn unix_mode(metadata: &fs::Metadata) -> u32 {
    if metadata.permissions().readonly() {
        0o444
    } else {
        0o666
    }
}

fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    let permissions = {
        use std::os::unix::fs::PermissionsExt;
        fs::Permissions::from_mode(mode)
    };
    #[cfg(not(unix))]
    let permissions = {
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_readonly(mode & 0o200 == 0);
        perms
    };
    fs::set_permissions(path, permissions)
}

impl ChangeHistoryStore {
    pub(super) fn live_entry(&self, path: &Path) -> Result<FileState, ChangeHistoryError> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(FileState::Missing);
            }
            Err(e) => return Err(storage(path, e)),
        };
        if meta.is_file() {
            let source = fs::File::open(path).map_err(|e| storage(path, e))?;
            self.stage_blob(
                source,
                EntryKind::Regular {
                    mode: unix_mode(&meta),
                },
            )
        } else if meta.is_dir() {
            self.stage_blob(
                io::empty(),
                EntryKind::Directory {
                    mode: unix_mode(&meta),
                },
            )
        } else if meta.is_symlink() {
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                let target = fs::read_link(path).map_err(|e| storage(path, e))?;
                self.stage_blob(target.as_os_str().as_bytes(), EntryKind::Symlink)
            }
            #[cfg(not(unix))]
            Err(conflict(
                path,
                "cannot restore symbolic links on this platform",
            ))
        } else {
            Err(conflict(
                path,
                "live entry is not a regular file, directory or symbolic link",
            ))
        }
    }

    pub(super) fn resolve_entry(
        &self,
        id: &str,
        path: &Path,
        expected: &FileState,
        desired: &FileState,
        live: &FileState,
    ) -> Result<FileState, ChangeHistoryError> {
        let mut target = desired.clone();
        if expected.compatible(live) {
            if expected.is_regular() {
                target.inherit_mode(live);
            }
            return Ok(target);
        }
        if ![expected, desired, live]
            .into_iter()
            .all(FileState::is_regular)
        {
            return Err(conflict(
                path,
                "live entry does not match the captured endpoint",
            ));
        }
        // Bytes and permissions change independently. Preserve live permissions
        // on a content-only edit and live bytes on a mode-only edit.
        let mut baseline_mode = expected.clone();
        baseline_mode.inherit_mode(live);
        target.inherit_mode(live);
        let target_mode = if baseline_mode.mode() == target.mode() {
            live.mode()
        } else if baseline_mode.mode() == live.mode() || target.mode() == live.mode() {
            target.mode()
        } else {
            return Err(conflict(
                path,
                "permissions conflict with the captured change",
            ));
        };
        let Some(mode) = target_mode else {
            return Err(conflict(
                path,
                "permissions conflict with the captured change",
            ));
        };
        let kind = EntryKind::Regular { mode };
        if expected.content_hash() == desired.content_hash() {
            return Ok(live.with_mode(kind));
        }
        if live.content_hash() == expected.content_hash()
            || live.content_hash() == desired.content_hash()
        {
            return Ok(desired.with_mode(kind));
        }
        if [expected, desired, live]
            .into_iter()
            .any(FileState::is_binary)
        {
            return Err(conflict(
                path,
                "binary file has drifted from expected snapshot",
            ));
        }
        let read_text = |state| {
            let mut bytes = Vec::new();
            self.copy_endpoint(id, state, &mut bytes)?;
            String::from_utf8(bytes)
                .map_err(|_| conflict(path, "non-UTF-8 content cannot be merged"))
        };
        let merged = diffy::merge(
            &read_text(expected)?,
            &read_text(live)?,
            &read_text(desired)?,
        )
        .map_err(|_| conflict(path, "overlapping edits conflict with workspace changes"))?;
        self.stage_blob(merged.as_bytes(), kind)
    }

    /// Install a single previously validated step. Never truncate live bytes
    /// with a partial or corrupt blob. Directory removals use rmdir, not a walk.
    pub(super) fn install(
        &self,
        scope: ChangeScope,
        id: &str,
        path: &Path,
        before: &FileState,
        after: &FileState,
    ) -> Result<(), ChangeHistoryError> {
        // Other writes and blob verification can take time after planning.
        // Recheck immediately before installing or removing a task endpoint.
        let check_task = || {
            if scope == ChangeScope::TaskLedger && !before.compatible(&self.live_entry(path)?) {
                return Err(conflict(path, "task file changed during rewind"));
            }
            Ok(())
        };
        if matches!(after, FileState::Missing) {
            check_task()?;
            return if before.is_directory() {
                fs::remove_dir(path)
            } else {
                fs::remove_file(path)
            }
            .map_err(|e| storage(path, e));
        }
        if let Some(EntryKind::Directory { mode }) = after.entry_kind() {
            if !before.is_directory() {
                fs::create_dir(path).map_err(|e| storage(path, e))?;
                if let Err(e) = set_mode(path, *mode) {
                    fs::remove_dir(path).map_err(|cleanup| storage(path, cleanup))?;
                    return Err(storage(path, e));
                }
                return Ok(());
            }
            return set_mode(path, *mode).map_err(|e| storage(path, e));
        }
        if before.is_regular()
            && after.is_regular()
            && before.content_hash() == after.content_hash()
            && let Some(mode) = after.mode()
        {
            check_task()?;
            return set_mode(path, mode).map_err(|e| storage(path, e));
        }
        let parent = path
            .parent()
            .ok_or_else(|| conflict(path, "no parent directory"))?;
        if matches!(after.entry_kind(), Some(EntryKind::Symlink)) {
            #[cfg(unix)]
            {
                use std::ffi::OsStr;
                use std::os::unix::ffi::OsStrExt;
                let mut bytes = Vec::new();
                self.copy_endpoint(id, after, &mut bytes)?;
                let dir = tempfile::tempdir_in(parent).map_err(|e| storage(path, e))?;
                let link = dir.path().join("link");
                std::os::unix::fs::symlink(OsStr::from_bytes(&bytes), &link)
                    .map_err(|e| storage(path, e))?;
                return fs::rename(link, path).map_err(|e| storage(path, e));
            }
            #[cfg(not(unix))]
            return Err(conflict(
                path,
                "cannot restore symbolic links on this platform",
            ));
        }
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(match after.mode() {
                Some(mode) => mode & 0o600,
                None if after.executable() == Some(true) => 0o777,
                None => 0o666,
            }));
        }
        let mut tmp = builder.tempfile_in(parent).map_err(|e| storage(path, e))?;
        self.copy_endpoint(id, after, &mut tmp)?;
        if let Some(mode) = after.mode() {
            set_mode(tmp.path(), mode).map_err(|e| storage(path, e))?;
        }
        check_task()?;
        if scope == ChangeScope::TaskLedger && matches!(before, FileState::Missing) {
            tmp.persist_noclobber(path)
                .map_err(|e| storage(path, e.error))?;
        } else {
            tmp.persist(path).map_err(|e| storage(path, e.error))?;
        }
        Ok(())
    }
}

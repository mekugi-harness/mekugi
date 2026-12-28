//! Runtime liveness and startup executable identity exposed on the private
//! Unix control socket (`GET /daemon/status`).
//!
//! Executable identities are captured once at startup so callers can detect
//! stale daemons even after on-disk binaries are atomically replaced.

use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::UNIX_EPOCH;

use serde::Deserialize;
use serde::Serialize;
use tokio::sync::watch;

const CODE_MODE_HOST_EXECUTABLE_NAME: &str = if cfg!(windows) {
    "codex-code-mode-host.exe"
} else {
    "codex-code-mode-host"
};

/// File identity captured at daemon startup for staleness comparison.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DaemonExecutableIdentity {
    pub(crate) path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) dev: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ino: Option<u64>,
    pub(crate) size: u64,
    pub(crate) mtime_unix_nano: i64,
}

impl DaemonExecutableIdentity {
    pub(crate) fn from_path(path: &Path) -> Option<Self> {
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let metadata = std::fs::metadata(&resolved).ok()?;
        let mtime_unix_nano = metadata
            .modified()
            .ok()
            .and_then(|modified| match modified.duration_since(UNIX_EPOCH) {
                Ok(duration) => i64::try_from(duration.as_nanos()).ok(),
                Err(before) => i64::try_from(before.duration().as_nanos())
                    .ok()
                    .and_then(i64::checked_neg),
            })
            .unwrap_or_default();

        #[cfg(unix)]
        let (dev, ino) = {
            use std::os::unix::fs::MetadataExt;
            (Some(metadata.dev()), Some(metadata.ino()))
        };
        #[cfg(not(unix))]
        let (dev, ino) = (None, None);

        Some(Self {
            path: resolved.to_string_lossy().into_owned(),
            dev,
            ino,
            size: metadata.len(),
            mtime_unix_nano,
        })
    }
}

/// JSON payload returned by local `GET /daemon/status`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DaemonStatusSnapshot {
    pub(crate) pid: u32,
    pub(crate) revision: String,
    pub(crate) managed_daemon: bool,
    pub(crate) draining: bool,
    pub(crate) connections: usize,
    pub(crate) running_turns: usize,
    pub(crate) active_admissions: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) server_executable: Option<DaemonExecutableIdentity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) code_mode_host_executable: Option<DaemonExecutableIdentity>,
}

/// Shared daemon lifecycle state observed by the local Unix-socket status route.
pub(crate) struct DaemonRuntimeStatus {
    pid: u32,
    managed_daemon: bool,
    connections: AtomicUsize,
    draining: AtomicBool,
    running_turns: OnceLock<watch::Receiver<usize>>,
    active_admissions: OnceLock<watch::Receiver<usize>>,
    server_executable: Option<DaemonExecutableIdentity>,
    code_mode_host_executable: Option<DaemonExecutableIdentity>,
}

impl DaemonRuntimeStatus {
    pub(crate) fn capture(managed_daemon: bool) -> Self {
        let server_path = std::env::current_exe().ok();
        Self::capture_from_executable(managed_daemon, server_path.as_deref())
    }

    pub(crate) fn capture_from_executable(
        managed_daemon: bool,
        server_executable_path: Option<&Path>,
    ) -> Self {
        let server_executable =
            server_executable_path.and_then(DaemonExecutableIdentity::from_path);
        let code_mode_host_executable = server_executable_path
            .and_then(resolve_sibling_code_mode_host)
            .and_then(|path| DaemonExecutableIdentity::from_path(&path));
        Self {
            pid: std::process::id(),
            managed_daemon,
            connections: AtomicUsize::new(0),
            draining: AtomicBool::new(false),
            running_turns: OnceLock::new(),
            active_admissions: OnceLock::new(),
            server_executable,
            code_mode_host_executable,
        }
    }

    pub(crate) fn attach_turn_watchers(
        &self,
        running_turns: watch::Receiver<usize>,
        active_admissions: watch::Receiver<usize>,
    ) {
        let _ = self.running_turns.set(running_turns);
        let _ = self.active_admissions.set(active_admissions);
    }

    pub(crate) fn set_connections(&self, count: usize) {
        self.connections.store(count, Ordering::Relaxed);
    }

    pub(crate) fn mark_draining(&self) {
        self.draining.store(true, Ordering::Relaxed);
    }

    pub(crate) fn snapshot(&self) -> DaemonStatusSnapshot {
        let running_turns = self
            .running_turns
            .get()
            .map(|rx| *rx.borrow())
            .unwrap_or_default();
        let active_admissions = self
            .active_admissions
            .get()
            .map(|rx| *rx.borrow())
            .unwrap_or_default();
        DaemonStatusSnapshot {
            pid: self.pid,
            revision: codex_build_info::BuildInfo::get().build_commit().to_owned(),
            managed_daemon: self.managed_daemon,
            draining: self.draining.load(Ordering::Relaxed),
            connections: self.connections.load(Ordering::Relaxed),
            running_turns,
            active_admissions,
            server_executable: self.server_executable.clone(),
            code_mode_host_executable: self.code_mode_host_executable.clone(),
        }
    }
}

pub(crate) fn resolve_sibling_code_mode_host(server_path: &Path) -> Option<PathBuf> {
    let resolved = std::fs::canonicalize(server_path).unwrap_or_else(|_| server_path.to_path_buf());
    let parent = resolved.parent()?;
    [
        parent
            .join("codex-resources")
            .join(CODE_MODE_HOST_EXECUTABLE_NAME),
        parent.join(CODE_MODE_HOST_EXECUTABLE_NAME),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
}

#[cfg(test)]
#[path = "daemon_status_tests.rs"]
mod tests;

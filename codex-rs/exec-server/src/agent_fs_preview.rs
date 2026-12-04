//! Read-only observations for disposable replay. Run in exactly the helper
//! namespace selected for the turn's authored operations.
use std::io;

use codex_file_system::PreviewEntry;
use codex_file_system::PreviewEntryRequest;

#[cfg(not(unix))]
use crate::agent_fs_rm::ProtectedHome;
use crate::fs_helper::FsHelperPayload;
use crate::fs_helper::FsHelperRequest;
use crate::sandboxed_file_system::SandboxedFileSystem;
use crate::sandboxed_file_system::map_sandbox_error;

pub(crate) const METHOD: &str = "fs/previewEntry";

#[tracing::instrument(name = "fs.preview_entry", skip_all)]
pub(crate) async fn execute(
    local: &SandboxedFileSystem,
    request: PreviewEntryRequest,
) -> io::Result<Option<PreviewEntry>> {
    request
        .sandbox
        .validate_file_system_paths_for_current_host()?;
    let command = local.agent_command(&request.sandbox).await?;
    let home = crate::agent_fs_dispatch::executor_home().await.ok();
    let session_tmp = request
        .session_id
        .map(codex_protocol::shell_environment::session_tmp_path);
    let bytes = serde_json::to_vec(&FsHelperRequest::PreviewEntry {
        request,
        home,
        session_tmp,
    })?;
    // Bound unavailable I/O, including an abandoned remote request. A cold
    // signed helper on macOS can take several seconds just to start.
    let Ok(response) = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        crate::fs_sandbox::run_command(command, bytes),
    )
    .await
    else {
        return Ok(None);
    };
    match response.map_err(map_sandbox_error)? {
        FsHelperPayload::PreviewEntry(entry) => Ok(entry),
        _ => Err(io::Error::other("unexpected preview helper response")),
    }
}

#[cfg(unix)]
#[path = "agent_fs_preview_unix.rs"]
mod unix;
#[cfg(unix)]
pub(crate) use unix::observe;

#[cfg(not(unix))]
pub(crate) fn observe(
    _: PreviewEntryRequest,
    _: Option<ProtectedHome>,
    _: Option<std::path::PathBuf>,
) -> Option<PreviewEntry> {
    None
}

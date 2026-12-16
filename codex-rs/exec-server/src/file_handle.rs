//! Connection-scoped file handles with bounded positional reads and writes.
//! Close frees an ID immediately, but a started open keeps its slot until I/O finishes.
//! Table locks never cross an await.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fs::File;
use std::future::Future;
use std::io;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::Weak;

use codex_file_system::FILE_READ_CHUNK_SIZE;
use codex_file_system::FILE_WRITE_CHUNK_SIZE;
use tokio::sync::OwnedSemaphorePermit;
use tokio::sync::Semaphore;

pub(crate) const MAX_OPEN_FILES: usize = 128;

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct FileReadBlock {
    pub(crate) bytes: Vec<u8>,
    pub(crate) eof: bool,
}

#[derive(Clone)]
pub(crate) struct FileHandleManager {
    handles: Arc<Mutex<HashMap<String, FileHandleEntry>>>,
    slots: Arc<Semaphore>,
}

impl Default for FileHandleManager {
    fn default() -> Self {
        Self {
            handles: Arc::default(),
            slots: Arc::new(Semaphore::new(MAX_OPEN_FILES)),
        }
    }
}

impl FileHandleManager {
    #[tracing::instrument(skip_all)]
    pub(crate) async fn open_journal(&self, handle_id: String) -> io::Result<()> {
        let registration = self.reserve(handle_id)?;
        let slot = registration
            .slot
            .upgrade()
            .ok_or_else(|| registration.closed_error())?;
        let journal = tokio::task::spawn_blocking(|| {
            let dir = tempfile::tempdir()?;
            let store = codex_change_history::ChangeHistoryStore::open(dir.path())
                .map_err(io::Error::other)?;
            Ok::<_, io::Error>(Journal {
                _dir: dir,
                store,
                entries: Mutex::default(),
            })
        })
        .await
        .map_err(io::Error::other)??;
        registration
            .install(Handle::Journal(Arc::new(journal)), slot)
            .map(drop)
    }

    fn journal(&self, id: &str) -> io::Result<Arc<Journal>> {
        match self.lock_handles().get(id).map(|entry| &entry.handle) {
            Some(Handle::Journal(journal)) => Ok(Arc::clone(journal)),
            _ => Err(unknown_handle_error(id)),
        }
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn rollback(&self, id: &str, key: &str) -> io::Result<()> {
        let journal = self.journal(id)?;
        let evidence = journal
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(key)
            .ok_or_else(|| unknown_handle_error(key))?;
        tokio::task::spawn_blocking(move || journal.store.rollback_captured(&evidence))
            .await
            .map_err(io::Error::other)?
            .map_err(io::Error::other)
    }

    pub(crate) async fn open_agent(
        &self,
        handle_id: String,
        journal: Option<(String, String)>,
        start: impl Future<Output = io::Result<crate::agent_fs_dispatch::AgentPipe>>,
    ) -> io::Result<()> {
        let registration = self.reserve(handle_id)?;
        let slot = registration
            .slot
            .upgrade()
            .ok_or_else(|| registration.closed_error())?;
        let journal = match journal {
            Some((id, key)) => {
                let journal = self.journal(&id)?;
                let receipt = crate::agent_fs_receipt::Receipt::new(Ok(journal.store.clone()));
                Some((journal, key, receipt))
            }
            None => None,
        };
        let pipe = AgentHandle {
            pipe: start.await?,
            journal,
        };
        let cancellation = tokio_util::sync::CancellationToken::new();
        registration
            .install(
                Handle::Agent {
                    pipe: Arc::new(tokio::sync::Mutex::new(pipe)),
                    _cancel_on_close: cancellation.clone().drop_guard(),
                    cancellation,
                },
                slot,
            )
            .map(drop)
    }

    #[expect(
        clippy::await_holding_invalid_type,
        reason = "serialize framed helper pipe steps across concurrent RPC calls"
    )]
    pub(crate) async fn agent_step(
        &self,
        handle_id: &str,
        command: crate::protocol::FsAgentCommand,
    ) -> io::Result<crate::protocol::FsAgentResponse> {
        let (pipe, cancellation) = match self
            .lock_handles()
            .get(handle_id)
            .map(|entry| &entry.handle)
        {
            Some(Handle::Agent {
                pipe, cancellation, ..
            }) => (Arc::clone(pipe), cancellation.clone()),
            _ => return Err(unknown_handle_error(handle_id)),
        };
        let result = tokio::select! {
            biased;
            _ = cancellation.cancelled() => return Err(unknown_handle_error(handle_id)),
            result = async { pipe.lock().await.step(command).await } => result,
        };
        if result
            .as_ref()
            .map_or(true, crate::agent_fs_dispatch::terminal)
        {
            let mut handles = self.lock_handles();
            // Concurrent close and reuse of this ID must not close the new handle.
            if matches!(handles.get(handle_id).map(|entry| &entry.handle), Some(Handle::Agent { pipe: current, .. }) if Arc::ptr_eq(current, &pipe))
            {
                handles.remove(handle_id);
            }
        }
        result
    }

    pub(crate) fn reserve(&self, handle_id: String) -> io::Result<FileOpenRegistration> {
        let mut handles = self.lock_handles();
        let Entry::Vacant(entry) = handles.entry(handle_id.clone()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("file handle `{handle_id}` already exists"),
            ));
        };
        let permit = Arc::clone(&self.slots).try_acquire_owned().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("at most {MAX_OPEN_FILES} file handles may be open per connection"),
            )
        })?;
        let entry = entry.insert(FileHandleEntry {
            slot: Arc::new(permit),
            handle: Handle::Opening,
        });
        Ok(FileOpenRegistration {
            manager: self.clone(),
            handle_id,
            slot: Arc::downgrade(&entry.slot),
        })
    }

    pub(crate) async fn read_block(
        &self,
        handle_id: &str,
        offset: u64,
        len: usize,
    ) -> io::Result<FileReadBlock> {
        validate_read_block_len(len)?;
        let file = self.get(handle_id)?;
        let result =
            match tokio::task::spawn_blocking(move || read_block_at(&file, offset, len)).await {
                Ok(result) => result,
                Err(error) => Err(io::Error::other(format!(
                    "file read task stopped unexpectedly: {error}"
                ))),
            };
        if result.is_err() {
            self.close(handle_id);
        }
        result
    }

    pub(crate) async fn write_block(
        &self,
        handle_id: &str,
        offset: u64,
        bytes: Vec<u8>,
    ) -> io::Result<()> {
        if !(1..=FILE_WRITE_CHUNK_SIZE).contains(&bytes.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("file write block length must be between 1 and {FILE_WRITE_CHUNK_SIZE}"),
            ));
        }
        // Native file offsets are signed; Windows interprets negative offsets as sentinels.
        let end = offset
            .checked_add(bytes.len() as u64)
            .and_then(|end| i64::try_from(end).ok())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "file write range exceeds the signed 64-bit file offset limit",
                )
            })? as u64;
        let file = self.get(handle_id)?;
        tokio::task::spawn_blocking(move || {
            let mut position = offset;
            while position < end {
                let written = (position - offset) as usize;
                #[cfg(unix)]
                let result = std::os::unix::fs::FileExt::write_at(
                    file.as_ref(),
                    &bytes[written..],
                    position,
                );
                #[cfg(windows)]
                let result = std::os::windows::fs::FileExt::seek_write(
                    file.as_ref(),
                    &bytes[written..],
                    position,
                );
                match result {
                    Ok(0) => {
                        return Err(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "failed to write file block",
                        ));
                    }
                    Ok(count) => position += count as u64,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| {
            io::Error::other(format!("file write task stopped unexpectedly: {error}"))
        })?
    }

    fn get(&self, handle_id: &str) -> io::Result<Arc<File>> {
        self.lock_handles()
            .get(handle_id)
            .and_then(|entry| match &entry.handle {
                Handle::File(file) => Some(Arc::clone(file)),
                Handle::Opening | Handle::Agent { .. } | Handle::Journal(_) => None,
            })
            .ok_or_else(|| unknown_handle_error(handle_id))
    }

    pub(crate) fn close(&self, handle_id: &str) {
        let _entry = self.lock_handles().remove(handle_id);
    }

    pub(crate) fn close_all(&self) {
        let _entries = std::mem::take(&mut *self.lock_handles());
    }

    fn lock_handles(&self) -> MutexGuard<'_, HashMap<String, FileHandleEntry>> {
        self.handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

struct Journal {
    _dir: tempfile::TempDir,
    store: codex_change_history::ChangeHistoryStore,
    entries: Mutex<HashMap<String, codex_change_history::CapturedEvidence>>,
}

struct AgentHandle {
    pipe: crate::agent_fs_dispatch::AgentPipe,
    journal: Option<(Arc<Journal>, String, crate::agent_fs_receipt::Receipt)>,
}

impl AgentHandle {
    // Only signed frames received from this executor's helper may authorize an
    // inverse. The client can name a capture, never supply paths or bytes.
    #[tracing::instrument(skip_all)]
    async fn step(
        &mut self,
        command: crate::protocol::FsAgentCommand,
    ) -> io::Result<crate::protocol::FsAgentResponse> {
        use crate::agent_fs_dispatch::AgentExchange;
        use codex_file_system::AgentFsResult;
        let response = self.pipe.step(command).await?;
        if let crate::protocol::FsAgentResponse::Evidence { frame } = &response
            && let Some((_, _, receipt)) = &mut self.journal
        {
            receipt.ingest(frame.clone());
        }
        if crate::agent_fs_dispatch::terminal(&response)
            && let Some((journal, key, receipt)) = self.journal.take()
            && let AgentFsResult::Captured { evidence, .. } =
                receipt.finish(AgentFsResult::Done { value: None })
        {
            journal
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(key, evidence);
        }
        Ok(response)
    }
}

enum Handle {
    Opening,
    File(Arc<File>),
    Journal(Arc<Journal>),
    Agent {
        pipe: Arc<tokio::sync::Mutex<AgentHandle>>,
        cancellation: tokio_util::sync::CancellationToken,
        _cancel_on_close: tokio_util::sync::DropGuard,
    },
}

pub(crate) struct FileOpenRegistration {
    manager: FileHandleManager,
    handle_id: String,
    // While queued, only the table owns the slot, so close can release it before admission.
    slot: Weak<OwnedSemaphorePermit>,
}

impl FileOpenRegistration {
    pub(crate) async fn open(
        self,
        open_file: impl Future<Output = io::Result<tokio::fs::File>>,
    ) -> io::Result<String> {
        let slot = self.slot.upgrade().ok_or_else(|| self.closed_error())?;
        // Dropping this future would leave blocking I/O free to truncate a subsequent retry.
        let file = open_file.await?.into_std().await;
        self.install(Handle::File(Arc::new(file)), slot)
    }

    fn install(mut self, handle: Handle, slot: Arc<OwnedSemaphorePermit>) -> io::Result<String> {
        let mut handles = self.manager.lock_handles();
        let entry = handles
            .get_mut(&self.handle_id)
            .filter(|entry| Arc::ptr_eq(&entry.slot, &slot))
            .ok_or_else(|| self.closed_error())?;
        entry.handle = handle;
        // The table now owns the open file. Disarm cleanup before returning its ID.
        self.slot = Weak::new();
        Ok(std::mem::take(&mut self.handle_id))
    }

    fn closed_error(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("file handle `{}` was closed while opening", self.handle_id),
        )
    }
}

impl Drop for FileOpenRegistration {
    fn drop(&mut self) {
        if self.slot.strong_count() == 0 {
            return;
        }
        let mut handles = self.manager.lock_handles();
        if let Some(entry) = handles.get(&self.handle_id)
            && matches!(entry.handle, Handle::Opening)
            && self.slot.ptr_eq(&Arc::downgrade(&entry.slot))
        {
            handles.remove(&self.handle_id);
        }
    }
}

struct FileHandleEntry {
    slot: Arc<OwnedSemaphorePermit>,
    handle: Handle,
}

fn read_block_at(file: &File, offset: u64, len: usize) -> io::Result<FileReadBlock> {
    let mut bytes = vec![0; len];
    let mut bytes_read = 0;
    while bytes_read < len {
        let read_offset = offset.checked_add(bytes_read as u64).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "file read offset overflowed")
        })?;
        match read_file_at(file, &mut bytes[bytes_read..], read_offset) {
            Ok(0) => break,
            Ok(read) => bytes_read += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    bytes.truncate(bytes_read);
    Ok(FileReadBlock {
        eof: bytes_read < len,
        bytes,
    })
}

#[cfg(unix)]
fn read_file_at(file: &File, bytes: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, bytes, offset)
}

#[cfg(windows)]
fn read_file_at(file: &File, bytes: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, bytes, offset)
}

fn validate_read_block_len(len: usize) -> io::Result<()> {
    if !(1..=FILE_READ_CHUNK_SIZE).contains(&len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("file read block length must be between 1 and {FILE_READ_CHUNK_SIZE}"),
        ));
    }
    Ok(())
}

fn unknown_handle_error(handle_id: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("unknown file handle `{handle_id}`"),
    )
}

#[cfg(test)]
#[path = "file_handle_tests.rs"]
mod tests;

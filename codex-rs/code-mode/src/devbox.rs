//! A ticket names a live, same-user turn socket, not a transcript or a cell.
//! Devbox forwards the call *before* execution. The native tool runtime owns
//! the execution, its receipts and the reply, including on interruption.

use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixListener;
use tokio::net::UnixStream;
use tokio::time::timeout;
use uuid::Uuid;

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum Call {
    Exec {
        input: String,
    },
    Wait {
        cell_id: String,
        yield_time_ms: u64,
        max_tokens: Option<usize>,
        terminate: bool,
    },
    ScheduleWakeup {
        at: String,
        reason: Option<String>,
    },
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
    pub success: bool,
    pub yielded: Option<String>,
}

pub struct TurnSocket {
    listener: UnixListener,
    path: PathBuf,
    ticket: Uuid,
}

pub struct Responder(UnixStream);

fn socket_path(ticket: Uuid) -> io::Result<PathBuf> {
    // A short, shared path also works for services with different TMPDIRs.
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let dir = PathBuf::from(format!("/tmp/mekugi-devbox-{uid}"));
    if let Err(error) = std::fs::DirBuilder::new().mode(0o700).create(&dir)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "insecure Devbox socket directory",
        ));
    }
    Ok(dir.join(ticket.simple().to_string()))
}

impl TurnSocket {
    pub fn bind() -> io::Result<Self> {
        let ticket = Uuid::new_v4();
        let path = socket_path(ticket)?;
        let listener = UnixListener::bind(&path)?;
        Ok(Self {
            listener,
            path,
            ticket,
        })
    }

    pub fn ticket(&self) -> Uuid {
        self.ticket
    }

    #[tracing::instrument(skip_all)]
    pub async fn accept(&self) -> io::Result<(Call, Responder)> {
        let (mut stream, _) = self.listener.accept().await?;
        let call = timeout(Duration::from_secs(10), read(&mut stream)).await??;
        Ok((call, Responder(stream)))
    }
}

impl Drop for TurnSocket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Responder {
    #[tracing::instrument(skip_all)]
    pub async fn respond(mut self, reply: Reply) -> io::Result<()> {
        timeout(Duration::from_secs(10), write(&mut self.0, reply)).await?
    }
}

impl Call {
    #[tracing::instrument(skip_all)]
    pub async fn invoke(self, ticket: Uuid) -> io::Result<Reply> {
        let mut stream = UnixStream::connect(socket_path(ticket)?).await?;
        write(&mut stream, self).await?;
        // The native call may wait for user approval. Closing the turn
        // drops the responder and unblocks the client without retrying.
        read(&mut stream).await
    }
}

const MAX_BYTES: u64 = 16 * 1024 * 1024;

async fn read<T: DeserializeOwned>(stream: &mut UnixStream) -> io::Result<T> {
    let mut bytes = Vec::new();
    stream.take(MAX_BYTES + 1).read_to_end(&mut bytes).await?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Devbox message too large",
        ));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

async fn write(stream: &mut UnixStream, message: impl Serialize) -> io::Result<()> {
    stream.write_all(&serde_json::to_vec(&message)?).await?;
    stream.shutdown().await
}

#[cfg(test)]
#[path = "devbox_tests.rs"]
mod tests;

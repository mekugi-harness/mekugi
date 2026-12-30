//! The private bridge can only submit work to a live, same-user turn.
//! The turn owns admission and retry state. Closing its socket revokes the
//! ticket, including any queued requests and cached reply.

use std::collections::HashSet;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::SystemTime;

use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::Digest;
use sha2::Sha256;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixListener;
use tokio::net::UnixStream;
use tokio::time::timeout;
use uuid::Uuid;

/// Includes queue time: a call queued behind an approval must not start
/// after the caller's deadline. Fingerprint before resolving relative times.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Request {
    id: Uuid,
    fingerprint: [u8; 32],
    expires: SystemTime,
}

impl Request {
    pub fn new(id: Uuid, body: &[u8], expires: SystemTime) -> Self {
        Self {
            id,
            fingerprint: Sha256::digest(body).into(),
            expires,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum Call {
    Exec {
        request: Request,
        input: String,
    },
    Wait {
        request: Request,
        cell_id: String,
        yield_time_ms: u64,
        max_tokens: Option<usize>,
        terminate: bool,
    },
    ScheduleWakeup {
        request: Request,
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
    admissions: Arc<Mutex<Admissions>>,
}

// A retry can recover the most recent result after a lost HTTP reply.
// Older IDs are tombstones, never an invitation to repeat side effects.
#[derive(Default)]
struct Admissions {
    seen: HashSet<Uuid>,
    last: Option<(Request, Arc<Reply>)>,
}

impl Admissions {
    fn admit(&mut self, request: Request) -> Option<Arc<Reply>> {
        let reject = |message: &str| {
            Arc::new(Reply {
                text: message.to_owned(),
                success: false,
                yielded: None,
            })
        };
        if request.expires <= SystemTime::now() {
            return Some(reject("Request expired before execution."));
        }
        if self.seen.contains(&request.id) {
            if let Some((previous, reply)) = &self.last
                && previous.id == request.id
                && previous.fingerprint == request.fingerprint
            {
                return Some(Arc::clone(reply));
            }
            return Some(reject("Request ID already used. Not executed again."));
        }
        if self.seen.len() >= 4096 {
            return Some(reject("Turn request limit reached."));
        }
        self.seen.insert(request.id);
        None
    }
}

pub struct Responder {
    stream: UnixStream,
    request: Request,
    admissions: Arc<Mutex<Admissions>>,
}

fn socket_path(ticket: Uuid) -> io::Result<PathBuf> {
    // A short, shared path also works for services with different TMPDIRs.
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    // Old Devbox listeners would silently ignore request IDs and expiry.
    // Do not submit work to them during a rolling update.
    let dir = PathBuf::from(format!("/tmp/mekugi-turn-{uid}"));
    if let Err(error) = std::fs::DirBuilder::new().mode(0o700).create(&dir)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "insecure turn socket directory",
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
            admissions: Arc::default(),
        })
    }

    pub fn ticket(&self) -> Uuid {
        self.ticket
    }

    #[tracing::instrument(skip_all)]
    pub async fn accept(&self) -> io::Result<(Call, Responder)> {
        loop {
            let (mut stream, _) = self.listener.accept().await?;
            // Incomplete or disconnected callers cannot end a provider stream.
            let Ok(Ok(call)) = timeout(Duration::from_secs(2), read::<Call>(&mut stream)).await
            else {
                continue;
            };
            let request = match &call {
                Call::Exec { request, .. }
                | Call::Wait { request, .. }
                | Call::ScheduleWakeup { request, .. } => *request,
            };
            let replay = self
                .admissions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .admit(request);
            if let Some(reply) = replay {
                let _ = timeout(Duration::from_secs(2), write(&mut stream, reply.as_ref())).await;
                continue;
            }
            return Ok((
                call,
                Responder {
                    stream,
                    request,
                    admissions: Arc::clone(&self.admissions),
                },
            ));
        }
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
        let reply = Arc::new(reply);
        self.admissions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last = Some((self.request, Arc::clone(&reply)));
        timeout(
            Duration::from_secs(2),
            write(&mut self.stream, reply.as_ref()),
        )
        .await?
    }
}

impl Call {
    #[tracing::instrument(skip_all)]
    pub async fn invoke(self, ticket: Uuid) -> io::Result<Reply> {
        let mut stream = UnixStream::connect(socket_path(ticket)?).await?;
        write(&mut stream, self).await?;
        // Closing the turn drops the responder, including on interruption.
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
            "Turn message too large",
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

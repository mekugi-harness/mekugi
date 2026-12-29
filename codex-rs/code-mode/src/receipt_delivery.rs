//! A turn owns a private Unix socket. The Devbox process sends the actual
//! native items before returning its tool result, never the script or a log.
use codex_protocol::items::TurnItem;
use serde::Deserialize;
use serde::Serialize;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixListener;
use tokio::net::UnixStream;
use tokio::time::timeout;
use uuid::Uuid;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Serialize, Deserialize)]
pub struct TurnReceipt {
    pub started_at_ms: i64,
    pub completed_at_ms: i64,
    pub items: Vec<TurnItem>,
}

fn socket_path(ticket: Uuid) -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .ok_or_else(|| io::Error::other("no user state directory"))?;
    Ok(base
        .join("mekugi")
        .join(format!("{}.sock", ticket.simple())))
}

impl TurnReceipt {
    /// The ticket is opaque. Never accept a path supplied by an exec caller.
    #[tracing::instrument(skip_all)]
    pub async fn deliver(self, ticket: Uuid) -> io::Result<()> {
        if self.items.is_empty() {
            return Ok(());
        }
        let bytes = tokio::task::spawn_blocking(move || serde_json::to_vec(&self)).await??;
        if bytes.len() > MAX_BYTES {
            return Err(io::Error::other("Devbox receipt too large"));
        }
        timeout(DELIVERY_TIMEOUT, async {
            let mut stream = UnixStream::connect(socket_path(ticket)?).await?;
            stream.write_all(&bytes).await?;
            stream.shutdown().await?;
            if stream.read_u8().await? != 1 {
                return Err(io::Error::other("receipt not accepted"));
            }
            Ok(())
        })
        .await?
    }
}

pub struct ReceiptInbox {
    listener: UnixListener,
    path: PathBuf,
    ticket: Uuid,
}

impl ReceiptInbox {
    #[tracing::instrument(skip_all)]
    pub async fn bind() -> io::Result<Self> {
        let ticket = Uuid::new_v4();
        let path = socket_path(ticket)?;
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        let listener = UnixListener::bind(&path)?;
        let inbox = Self {
            listener,
            path,
            ticket,
        };
        tokio::fs::set_permissions(&inbox.path, std::fs::Permissions::from_mode(0o600)).await?;
        Ok(inbox)
    }

    pub fn ticket(&self) -> Uuid {
        self.ticket
    }

    /// Keep this future pinned across other stream events. Dropping it
    /// closes any in-flight connection without acknowledging the receipt.
    #[tracing::instrument(skip_all)]
    pub async fn receive(&self) -> io::Result<(TurnReceipt, UnixStream)> {
        let (mut stream, _) = self.listener.accept().await?;
        let mut bytes = Vec::new();
        timeout(
            DELIVERY_TIMEOUT,
            (&mut stream)
                .take((MAX_BYTES + 1) as u64)
                .read_to_end(&mut bytes),
        )
        .await??;
        if bytes.len() > MAX_BYTES {
            return Err(io::Error::other("Devbox receipt too large"));
        }
        let receipt =
            tokio::task::spawn_blocking(move || serde_json::from_slice::<TurnReceipt>(&bytes))
                .await??;
        Ok((receipt, stream))
    }
}

impl Drop for ReceiptInbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
#[path = "receipt_delivery_tests.rs"]
mod tests;

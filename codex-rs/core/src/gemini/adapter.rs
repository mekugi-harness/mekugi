//! Private newline-delimited provider transport. One process per remote
//! request. Closing stdin cancels the active Google exchange, including retries.
use codex_protocol::error::CodexErr;
use codex_protocol::error::Result;
use futures::StreamExt;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Child;
use tokio::process::ChildStdin;
use tokio::process::ChildStdout;
use tokio::process::Command;
use tokio::time::timeout;
use tokio_util::codec::FramedRead;
use tokio_util::codec::LinesCodec;

pub(super) struct Worker {
    child: Option<Child>,
    input: ChildStdin,
    output: FramedRead<ChildStdout, LinesCodec>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Response<T> {
    Error {
        error: String,
        #[serde(default)]
        retryable: bool,
    },
    Success {
        result: T,
    },
}

impl Worker {
    #[tracing::instrument(skip_all)]
    pub(super) async fn query<T: DeserializeOwned>(request: impl Serialize) -> Result<T> {
        timeout(Duration::from_secs(45), async {
            let mut worker = Self::start(request).await?;
            worker.read().await
        })
        .await
        .map_err(|_| CodexErr::Fatal("Gemini Web request timed out.".into()))?
    }

    #[tracing::instrument(skip_all)]
    pub(super) async fn start(request: impl Serialize) -> Result<Self> {
        let runner = match std::env::var_os("MEKUGI_GEMINI_WEB_RUNNER") {
            Some(path) => PathBuf::from(path),
            None => std::env::current_exe()?.with_file_name("gemini-web.ts"),
        };
        if !runner.is_absolute() {
            return Err(CodexErr::Fatal(
                "Gemini Web adapter path must be absolute.".into(),
            ));
        }
        let mut cmd = if runner.extension().is_some_and(|ext| ext == "ts") {
            let mut bun = Command::new("bun");
            bun.arg(runner);
            bun
        } else {
            Command::new(runner)
        };
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| CodexErr::Fatal(format!("Cannot start Gemini Web adapter: {e}")))?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("no adapter stdin"))?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("no adapter stdout"))?;
        let mut worker = Self {
            child: Some(child),
            input,
            output: FramedRead::new(output, LinesCodec::new_with_max_length(16 * 1024 * 1024)),
        };
        worker.write(request).await?;
        Ok(worker)
    }

    pub(super) async fn write(&mut self, message: impl Serialize) -> Result<()> {
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(b'\n');
        self.input.write_all(&bytes).await?;
        Ok(())
    }

    pub(super) async fn notify(&mut self, message: impl Serialize) -> Result<()> {
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(b'\n');
        match self.input.write_all(&bytes).await {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::BrokenPipe => {
                // The worker may have already buffered its final frames or error
                // and exited before this control hint arrived; let `read()`
                // drain stdout instead of failing early with a raw EPIPE.
                tracing::warn!(%err, "Gemini Web worker stdin closed before control message");
                Ok(())
            }
            Err(err) => Err(err.into()),
        }
    }

    pub(super) async fn read<T: DeserializeOwned>(&mut self) -> Result<T> {
        let line = self
            .output
            .next()
            .await
            .ok_or_else(|| CodexErr::Fatal("Gemini Web worker exited.".into()))?
            .map_err(|e| io::Error::other(e.to_string()))?;
        match serde_json::from_str(&line)? {
            Response::Success { result } => Ok(result),
            Response::Error {
                error,
                retryable: true,
            } => Err(CodexErr::Stream(error)),
            Response::Error {
                error,
                retryable: false,
            } => Err(CodexErr::InvalidRequest(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codex_protocol::error::CodexErrorDetails;
    use pretty_assertions::assert_eq;

    #[test]
    fn worker_error_retryable_flag_maps_to_stream_or_invalid_request() {
        let retryable: Response<serde_json::Value> =
            serde_json::from_str(r#"{"error":"Gemini Web rejected Neon.","retryable":true}"#)
                .expect("parse retryable error");
        let err = match retryable {
            Response::Error {
                error,
                retryable: true,
            } => CodexErr::Stream(error),
            _ => panic!("expected retryable error"),
        };
        assert!(matches!(err.details(), CodexErrorDetails::Stream(_)));
        assert!(err.retry_delay(/*retry_count*/ 1).is_some());

        let terminal: Response<serde_json::Value> =
            serde_json::from_str(r#"{"error":"Bad request"}"#).expect("parse terminal error");
        let err = match terminal {
            Response::Error {
                error,
                retryable: false,
            } => CodexErr::InvalidRequest(error),
            _ => panic!("expected terminal error"),
        };
        assert_eq!(err.retry_delay(/*retry_count*/ 1), None);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Dropping the pipes signals EOF even when the sampling future was
        // cancelled while waiting on a tool. Give remote cancellation a
        // bounded grace period before kill_on_drop reaps a stuck adapter.
        if let Some(mut child) = self.child.take()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(async move {
                let _ = timeout(Duration::from_secs(10), child.wait()).await;
            });
        }
    }
}

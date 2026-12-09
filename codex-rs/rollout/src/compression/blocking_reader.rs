//! Runs a rollout scan on one blocking worker with cancellation support.

use std::io;
use std::io::BufRead;
use std::path::Path;

use super::BlockingLineReader;
use super::RolloutLineReaderInner;
use super::open_rollout_line_reader;

/// Opens a fresh reader and processes its lines on the shared blocking worker.
pub(crate) async fn read_rollout_lines<T, F>(path: &Path, read: F) -> io::Result<T>
where
    T: Send + 'static,
    F: FnOnce(&mut dyn Iterator<Item = io::Result<String>>) -> io::Result<T> + Send + 'static,
{
    let reader = open_rollout_line_reader(path).await?;
    let lines: BlockingLineReader = match reader.inner {
        RolloutLineReaderInner::Plain(lines) => {
            // The fresh reader has no buffered data to preserve when converting the file.
            let file = lines.into_inner().into_inner().into_std().await;
            io::BufReader::new(Box::new(file) as Box<dyn io::Read + Send>).lines()
        }
        RolloutLineReaderInner::Blocking(Some(lines)) => lines,
        RolloutLineReaderInner::Blocking(None) => {
            return Err(io::Error::other("compressed rollout reader is busy"));
        }
    };
    scan_lines(lines, read).await
}

/// Runs a consumer over lines on a blocking worker, stopping early if the caller drops the future.
pub(super) async fn scan_lines<T, F>(lines: BlockingLineReader, scan: F) -> io::Result<T>
where
    T: Send + 'static,
    F: FnOnce(&mut dyn Iterator<Item = io::Result<String>>) -> io::Result<T> + Send + 'static,
{
    let (stop, keep_running) = tokio::sync::oneshot::channel::<()>();
    let span = tracing::Span::current();
    let task = tokio::task::spawn_blocking(move || {
        span.in_scope(|| scan(&mut CancellableLines { lines, stop }))
    });
    let result = task.await.map_err(io::Error::other);
    drop(keep_running);
    result?
}

struct CancellableLines {
    lines: BlockingLineReader,
    stop: tokio::sync::oneshot::Sender<()>,
}

impl Iterator for CancellableLines {
    type Item = io::Result<String>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.stop.is_closed() {
            return None;
        }
        let line = self.lines.next();
        if self.stop.is_closed() {
            return None;
        }
        line
    }
}

#[cfg(test)]
#[path = "blocking_reader_tests.rs"]
mod tests;

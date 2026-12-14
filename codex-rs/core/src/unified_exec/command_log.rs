//! Index the lossless producer stream before the bounded event buffers drop bytes.

use std::io;
use std::io::SeekFrom;
use std::path::PathBuf;

use serde::Serialize;
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncSeekExt;
use tokio::io::AsyncWriteExt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(tag = "status", content = "handoff_reason", rename_all = "snake_case")]
pub(crate) enum CommandStatus {
    #[default]
    Completed,
    Backgrounded(HandoffReason),
    Interactive,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HandoffReason {
    Requested,
    ForegroundWaitElapsed,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(crate) struct CommandDetails {
    #[serde(flatten)]
    pub status: CommandStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_lines: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub termination_reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_error: Option<String>,
}

#[derive(Default)]
enum EscapeState {
    #[default]
    Text,
    Start,
    Csi,
    String,
    StringEscape,
}

/// Keep small results in memory. A redraw can reach back into the file even
/// for a single line larger than the buffer.
#[derive(Default)]
pub(super) struct CommandLog {
    path: Option<PathBuf>,
    file: Option<File>,
    error: Option<String>,
    pending: Vec<u8>,
    written: u64,
    line_start: u64,
    newlines: u64,
    cr: bool,
    escape: EscapeState,
}

impl CommandLog {
    pub(super) fn new(dir: Option<PathBuf>) -> Self {
        Self {
            path: dir.map(|dir| dir.join(format!("command-{}.log", uuid::Uuid::new_v4()))),
            ..Self::default()
        }
    }

    fn len(&self) -> u64 {
        self.written + self.pending.len() as u64
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(super) async fn append(&mut self, bytes: &[u8]) {
        if self.path.is_none() || self.error.is_some() {
            return;
        }
        for &byte in bytes {
            self.escape = match (&self.escape, byte) {
                (EscapeState::Text, 0x1b) => EscapeState::Start,
                (EscapeState::Start, b'[') => EscapeState::Csi,
                (EscapeState::Start, b']' | b'P' | b'_' | b'^') => EscapeState::String,
                (EscapeState::Start, _) | (EscapeState::Csi, 0x40..=0x7e) => EscapeState::Text,
                (EscapeState::Csi, _) => EscapeState::Csi,
                (EscapeState::String, 7) | (EscapeState::StringEscape, b'\\') => EscapeState::Text,
                (EscapeState::String, 0x1b) => EscapeState::StringEscape,
                (EscapeState::String | EscapeState::StringEscape, _) => EscapeState::String,
                (EscapeState::Text, _) => {
                    if self.cr && byte != b'\n' {
                        self.pending
                            .truncate(self.line_start.saturating_sub(self.written) as usize);
                        self.written = self.written.min(self.line_start);
                    }
                    self.cr = byte == b'\r';
                    if !self.cr {
                        self.pending.push(byte);
                    }
                    if byte == b'\n' {
                        self.newlines += 1;
                        self.line_start = self.len();
                    }
                    EscapeState::Text
                }
            };
        }
        if self.pending.len() >= 64 * 1024
            && let Err(err) = self.flush().await
        {
            self.error = Some(err.to_string());
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    async fn flush(&mut self) -> io::Result<()> {
        if self.file.is_none() {
            let Some(path) = &self.path else {
                return Ok(());
            };
            self.file = Some(
                File::options()
                    .create_new(true)
                    .read(true)
                    .write(true)
                    .open(path)
                    .await?,
            );
        }
        if let Some(file) = &mut self.file {
            file.seek(SeekFrom::Start(self.written)).await?;
            file.write_all(&self.pending).await?;
            file.flush().await?;
            self.written += self.pending.len() as u64;
            self.pending.clear();
        }
        Ok(())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    async fn tail(&mut self, budget: usize) -> io::Result<String> {
        self.flush().await?;
        let Some(file) = &mut self.file else {
            return Ok(String::new());
        };
        file.set_len(self.written).await?;
        let start = self.written.saturating_sub(budget as u64);
        file.seek(SeekFrom::Start(start)).await?;
        let mut bytes = Vec::new();
        file.take(budget as u64).read_to_end(&mut bytes).await?;
        let text = String::from_utf8_lossy(&bytes);
        Ok(text[text.ceil_char_boundary(text.len().saturating_sub(budget))..].to_owned())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(super) async fn finish(&mut self, reason: Option<&'static str>) {
        if self.error.is_none()
            && (self.file.is_some()
                || reason.is_some()
                || self.len()
                    > codex_utils_output_truncation::TruncationPolicy::Tokens(
                        super::DEFAULT_MAX_OUTPUT_TOKENS,
                    )
                    .byte_budget() as u64)
            && let Err(err) = self.tail(0).await
        {
            self.error = Some(err.to_string());
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(super) async fn summary(
        &mut self,
        budget: usize,
        reason: Option<&'static str>,
        truncated: bool,
    ) -> (CommandDetails, Option<String>) {
        let mut details = CommandDetails {
            termination_reason: reason,
            ..Default::default()
        };
        if self.path.is_none() || self.error.is_some() {
            details.log_error.clone_from(&self.error);
            return (details, None);
        }
        // Terminal writes return only the new batch even after an earlier
        // batch spilled. A wait always supplies the whole transcript.
        if !truncated && reason.is_none() {
            return (details, None);
        }
        details.total_lines = Some(self.newlines + u64::from(self.len() > self.line_start));
        match self.tail(budget).await {
            Ok(tail) => {
                details.log_path.clone_from(&self.path);
                (details, Some(tail))
            }
            Err(err) => {
                details.log_error = Some(err.to_string());
                (details, None)
            }
        }
    }
}

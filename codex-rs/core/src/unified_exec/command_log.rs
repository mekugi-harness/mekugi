//! Index the lossless producer stream before the bounded event buffers drop bytes.

use std::io;
use std::io::SeekFrom;
use std::ops::Range;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::Serialize;
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncSeekExt;
use tokio::io::AsyncWriteExt;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CommandStatus {
    Completed,
    Backgrounded,
    Interactive,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HandoffReason {
    Requested,
    ForegroundWaitElapsed,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TerminationReason {
    Timeout,
    Cancelled,
    Failed,
}

impl std::fmt::Display for TerminationReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub(crate) struct CommandDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_lines: Option<u64>,
    /// Full log for rg/mcat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub termination_reason: Option<TerminationReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_error: Option<String>,
}

pub(super) enum OutputScope {
    Batch,
    Transcript,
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
    // Normalized bytes drained for the current interaction. A short tail
    // after stripping ANSI must not pick up a previous terminal prompt.
    batch: Range<u64>,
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

    pub(super) fn available_path(&self) -> Option<&PathBuf> {
        self.path
            .as_ref()
            .filter(|_| self.file.is_some() && self.error.is_none())
    }

    pub(super) fn mark_drained(&mut self) {
        self.batch.end = self.len();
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
                        self.batch.start = self.batch.start.min(self.line_start);
                        self.batch.end = self.batch.end.min(self.line_start);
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
    async fn tail(&mut self, range: Range<u64>, budget: usize) -> io::Result<String> {
        self.flush().await?;
        let Some(file) = &mut self.file else {
            return Ok(String::new());
        };
        file.set_len(self.written).await?;
        if budget == 0 {
            return Ok(String::new());
        }
        // Include the start of any UTF-8 character crossing the byte cutoff
        // before lossy decoding, then select the fitting suffix.
        let start = range.start.max(range.end.saturating_sub(budget as u64 + 3));
        file.seek(SeekFrom::Start(start)).await?;
        let mut bytes = Vec::new();
        file.take(range.end - start).read_to_end(&mut bytes).await?;
        Ok(super::output::tail(&String::from_utf8_lossy(&bytes), budget).to_owned())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(super) async fn finish(&mut self, reason: Option<TerminationReason>) {
        if self.error.is_none()
            && (self.file.is_some()
                || reason.is_some()
                || self.len()
                    > codex_utils_output_truncation::TruncationPolicy::Tokens(
                        super::DEFAULT_MAX_OUTPUT_TOKENS,
                    )
                    .byte_budget() as u64)
            && let Err(err) = self.tail(0..self.len(), 0).await
        {
            self.error = Some(err.to_string());
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(super) async fn summary(
        &mut self,
        scope: OutputScope,
        tail_budget: Option<usize>,
        reason: Option<TerminationReason>,
    ) -> (CommandDetails, Option<String>) {
        let mut details = CommandDetails {
            termination_reason: reason,
            ..Default::default()
        };
        if self.path.is_none() || self.error.is_some() {
            details.log_error.clone_from(&self.error);
            return (details, None);
        }
        let range = match scope {
            OutputScope::Batch => {
                let range = self.batch.clone();
                self.batch.start = self.batch.end;
                range
            }
            OutputScope::Transcript => 0..self.len(),
        };
        if tail_budget.is_none() && reason.is_none() {
            return (details, None);
        }
        details.total_lines = Some(self.newlines + u64::from(self.len() > self.line_start));
        match self.tail(range, tail_budget.unwrap_or_default()).await {
            Ok(tail) => {
                details.log_path.clone_from(&self.path);
                (details, tail_budget.map(|_| tail))
            }
            Err(err) => {
                details.log_error = Some(err.to_string());
                (details, None)
            }
        }
    }
}

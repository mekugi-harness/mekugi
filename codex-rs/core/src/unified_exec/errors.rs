use super::output::CapturedStream;
use crate::tools::sandboxing::ToolError;
use codex_utils_path_uri::PathUri;
use thiserror::Error;

#[derive(Debug, Error)]
pub(crate) enum UnifiedExecError {
    #[error("Failed to create unified exec process: {message}")]
    CreateProcess { message: String },
    #[error("{0}")]
    Rejected(String),
    #[error("Unified exec process failed: {message}")]
    ProcessFailed { message: String },
    // The model is trained on `session_id`, but internally we track a `process_id`.
    #[error("Unknown process id {process_id}")]
    UnknownProcessId { process_id: i32 },
    #[error("stdin approval failed: {0:?}")]
    StdinApproval(ToolError),
    #[error("command cancelled")]
    Cancelled,
    #[error("failed to write to stdin")]
    WriteToStdin,
    #[error(
        "stdin is closed for this session; rerun exec_command with tty=true to keep stdin open"
    )]
    StdinClosed,
    #[error("missing command line for unified exec request")]
    MissingCommandLine,
    #[error("Command denied by sandbox (exit code {exit_code})")]
    SandboxDenied {
        exit_code: i32,
        output: CapturedStream,
    },
    #[error("{path} is not valid on {}", std::env::consts::OS)]
    ForeignPath { path: PathUri },
}

impl UnifiedExecError {
    pub(crate) fn create_process(message: String) -> Self {
        Self::CreateProcess { message }
    }

    pub(crate) fn process_failed(message: String) -> Self {
        Self::ProcessFailed { message }
    }

    pub(crate) fn launch_approval(err: ToolError) -> Self {
        match err {
            ToolError::Rejected(reason) => Self::Rejected(reason),
            ToolError::Codex(err) => Self::create_process(format!("{err:?}")),
        }
    }
}

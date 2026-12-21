use codex_protocol::SessionId;
use serde::Deserialize;
use serde::Serialize;

use crate::ExecutorFileSystemFuture;
use crate::FileSystemSandboxContext;

/// An authored operation. Preserve operand spelling until the selected executor
/// applies its native filesystem semantics relative to the turn cwd.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentFsEncoding {
    #[default]
    Utf8,
    Base64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AgentFsOp {
    ReadFile {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        encoding: Option<AgentFsEncoding>,
    },
    WriteFile {
        path: String,
        data: String,
        flag: AgentFsWriteFlag,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        encoding: Option<AgentFsEncoding>,
    },
    Rename {
        old_path: String,
        new_path: String,
    },
    CopyFile {
        src: String,
        dest: String,
    },
    Rm {
        path: String,
        recursive: bool,
        force: bool,
    },
    Mkdir {
        path: String,
        recursive: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<u32>,
    },
    Chmod {
        path: String,
        mode: u32,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentFsWriteFlag {
    W,
    Wx,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentFsRequest {
    pub op: AgentFsOp,
    /// Change-history store on the core host that receives this operation's
    /// receipt; `None` skips capture. Executors only test for presence.
    #[serde(default)]
    pub capture_store: Option<std::path::PathBuf>,
    pub sandbox: FileSystemSandboxContext,
    pub session_id: SessionId,
}

/// Continuation for an operation that still owns its executor helper.
pub type AgentFsPending = ExecutorFileSystemFuture<'static, AgentFsResult>;

/// Error properties produced by the executor. Policy failures have no
/// underlying Node syscall, errno, or operands.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentFsError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errno: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub syscall: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dest: Option<String>,
}
pub enum AgentFsResult {
    /// A FIFO may wait indefinitely for a peer. Dropping the continuation
    /// cancels the helper without waiting for a terminal evidence frame.
    Interruptible {
        pending: AgentFsPending,
    },
    Captured {
        result: Box<AgentFsResult>,
        evidence: codex_change_history::CapturedEvidence,
    },
    Done {
        value: Option<String>,
    },
    /// A read whose bytes are not valid UTF-8. `lossy` replaces each invalid
    /// sequence with U+FFFD, as Node's `readFile(path, "utf8")` does.
    MalformedText {
        lossy: String,
    },
    Error(AgentFsError),
    /// Poll only after affirmative review. Dropping the unpolled future
    /// abandons the prepared removal without mutating the tree.
    Review {
        path: String,
        pending: AgentFsPending,
    },
}

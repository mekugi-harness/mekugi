//! Executor-local dispatch for authored filesystem calls. Only the helper
//! holds a reviewed tree across the decision and owns all target I/O.

use std::io;

use base64::Engine as _;
use codex_file_system::AgentFsEncoding;
use codex_file_system::AgentFsOp;
use codex_file_system::AgentFsRequest;
use codex_file_system::AgentFsResult;
use codex_protocol::shell_environment::session_tmp_path;
use codex_utils_path_uri::PathUri;
use serde::Deserialize;
use serde::Serialize;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;

use crate::agent_fs_error::Failure;
use crate::agent_fs_evidence::{Capture, CaptureContext, HelperEvidence};
use crate::agent_fs_receipt::Receipt;
use crate::agent_fs_rm::ProtectedHome;
use crate::agent_fs_rm::Removal;
use crate::agent_fs_rm::RemovalRoots;
use crate::fs_helper::FsHelperRequest;
use crate::fs_sandbox::drain_helper_stderr;
use crate::fs_sandbox::reap_helper_after_response;
use crate::fs_sandbox::spawn_command;
use crate::protocol::FsAgentCommand;
use crate::protocol::FsAgentResponse;
use crate::sandboxed_file_system::SandboxedFileSystem;
use crate::sandboxed_file_system::map_sandbox_error;

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct HelperCall {
    cwd: PathUri,
    op: AgentFsOp,
    // Resolve executor facts before the helper's environment is filtered.
    roots: Option<RemovalRoots>,
    capture: Option<CaptureContext>,
    stream_write: bool,
}

pub(crate) async fn executor_home() -> Result<ProtectedHome, String> {
    tokio::task::spawn_blocking(|| {
        let home = dirs::home_dir().ok_or_else(|| io::Error::other("executor home unavailable"))?;
        ProtectedHome::capture(&home)
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| err.to_string())
}

async fn helper_call(request: AgentFsRequest, stream_write: bool) -> HelperCall {
    let AgentFsRequest {
        op,
        sandbox,
        session_id,
        capture_store,
    } = request;
    let roots = if matches!(
        op,
        AgentFsOp::Rm {
            recursive: true,
            ..
        }
    ) {
        Some(RemovalRoots {
            home: executor_home().await,
            session_tmp: session_tmp_path(session_id),
        })
    } else {
        None
    };
    HelperCall {
        capture: (capture_store.is_some() && !matches!(op, AgentFsOp::ReadFile { .. })).then(
            || CaptureContext {
                token: uuid::Uuid::new_v4(),
                sandbox: sandbox.clone(),
                session_tmp: session_tmp_path(session_id),
            },
        ),
        cwd: sandbox.cwd,
        op,
        roots,
        stream_write,
    }
}

/// Move large writes into bounded frames without changing the original
/// destination or open flags.
pub(crate) fn take_write_body(op: &mut AgentFsOp) -> io::Result<Option<Vec<u8>>> {
    if let AgentFsOp::WriteFile { data, encoding, .. } = op
        && data.len() > codex_file_system::FILE_WRITE_CHUNK_SIZE
    {
        let raw = std::mem::take(data);
        let bytes = match encoding {
            Some(AgentFsEncoding::Base64) => crate::agent_fs_ops::decode_base64(&raw)?,
            Some(AgentFsEncoding::Utf8) | None => raw.into_bytes(),
        };
        Ok(Some(bytes))
    } else {
        Ok(None)
    }
}

#[tracing::instrument(name = "fs.agent", skip_all)]
pub(crate) async fn execute(
    local: Option<&SandboxedFileSystem>,
    mut request: AgentFsRequest,
) -> io::Result<AgentFsResult> {
    let local = local.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "authored file operations require executor helper runtime paths",
        )
    })?;
    let receipt = Receipt::for_request(&request).await;
    let read_base64 = matches!(
        request.op,
        AgentFsOp::ReadFile {
            encoding: Some(AgentFsEncoding::Base64),
            ..
        }
    );
    let contents = take_write_body(&mut request.op)?;
    let session = AgentPipe::start(local, request, contents.is_some()).await?;
    consume(session, contents, receipt, read_base64).await
}

fn final_result(response: FsAgentResponse) -> io::Result<AgentFsResult> {
    match response {
        FsAgentResponse::Done { value } => Ok(AgentFsResult::Done { value }),
        FsAgentResponse::Error(error) => Ok(AgentFsResult::Error(error)),
        FsAgentResponse::Evidence { .. }
        | FsAgentResponse::Ready
        | FsAgentResponse::Interruptible
        | FsAgentResponse::Review { .. }
        | FsAgentResponse::Chunk { .. } => Err(io::Error::other("invalid terminal fs result")),
    }
}

// This is a private executor-to-helper message, never an authored or
// RPC-supplied path/identity. Refresh protection after the review wait.
#[derive(Serialize, Deserialize)]
struct RemovalGrant {
    home: Result<ProtectedHome, String>,
}

pub(crate) async fn serve_helper(
    mut call: HelperCall,
    mut stdin: BufReader<tokio::io::Stdin>,
) -> io::Result<()> {
    let cwd = call.cwd.to_abs_path()?;
    #[cfg(unix)]
    if call.capture.is_some() {
        use std::os::unix::fs::FileTypeExt;
        let pipe = |path: &str| {
            std::fs::metadata(crate::agent_fs_ops::resolve(cwd.as_path(), path))
                .is_ok_and(|meta| meta.file_type().is_fifo())
        };
        let may_block = match &call.op {
            AgentFsOp::WriteFile { path, .. } => pipe(path),
            AgentFsOp::CopyFile { src, dest } => pipe(src) || pipe(dest),
            _ => false,
        };
        if may_block {
            write_response(FsAgentResponse::Interruptible).await?;
        }
    }
    let mut capture = call
        .capture
        .take()
        .and_then(|context| Capture::new(context, cwd.as_path(), &call.op));
    if matches!(call.op, AgentFsOp::ReadFile { .. }) || call.stream_write {
        if let Some(capture) = &mut capture {
            capture.before();
        }
        let streaming_write = call.stream_write;
        let result = stream_helper(call, &mut stdin).await;
        if let Some(capture) = &mut capture {
            capture.after();
        }
        return match result {
            Ok(()) if streaming_write => {
                write_response(FsAgentResponse::Done { value: None }).await
            }
            Ok(()) => Ok(()),
            Err(err) if err.is_syscall() => {
                write_response(FsAgentResponse::Error(err.into_error())).await
            }
            Err(err) => Err(err.source),
        };
    }
    let result = if let AgentFsOp::Rm {
        path,
        recursive,
        force,
    } = call.op
    {
        let (prepared, returned_capture) = tokio::task::spawn_blocking(move || {
            let result = crate::agent_fs_rm::prepare(
                cwd.as_path(),
                call.roots.as_ref(),
                &path,
                recursive,
                force,
                || {
                    if let Some(capture) = &mut capture {
                        capture.before();
                    }
                },
            );
            (result, capture)
        })
        .await
        .map_err(io::Error::other)?;
        capture = returned_capture;
        match prepared {
            Ok(Removal::Done) => Ok(None),
            Ok(Removal::Review { path, tree }) => {
                let path = path.into_os_string().into_string().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "review path is not UTF-8")
                })?;
                write_response(FsAgentResponse::Review { path }).await?;
                let mut line = Vec::new();
                if stdin.read_until(b'\n', &mut line).await? == 0 {
                    return Ok(());
                }
                let grant: RemovalGrant = serde_json::from_slice(&line)?;
                let (result, returned_capture) = tokio::task::spawn_blocking(move || {
                    let result = grant
                        .home
                        .map_err(|reason| {
                            io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                format!("cannot establish executor home: {reason}"),
                            )
                        })
                        .map_err(Failure::from)
                        .and_then(|home| {
                            tree.remove(&home, || {
                                if let Some(capture) = &mut capture {
                                    capture.before();
                                }
                            })
                        })
                        .map(|()| None);
                    (result, capture)
                })
                .await
                .map_err(io::Error::other)?;
                capture = returned_capture;
                result
            }
            Err(err) => Err(err),
        }
    } else {
        if let Some(capture) = &mut capture {
            capture.before();
        }
        tokio::task::spawn_blocking(move || crate::agent_fs_ops::execute(cwd.as_path(), &call.op))
            .await
            .map_err(io::Error::other)?
    };
    if let Some(capture) = &mut capture {
        capture.after();
    }
    write_response(match result {
        Ok(value) => FsAgentResponse::Done { value },
        Err(error) => FsAgentResponse::Error(error.into_error()),
    })
    .await
}

async fn stream_helper(
    call: HelperCall,
    stdin: &mut BufReader<tokio::io::Stdin>,
) -> Result<(), Failure> {
    use tokio::io::AsyncReadExt;

    let cwd = call.cwd.to_abs_path()?;
    match call.op {
        AgentFsOp::ReadFile { path, .. } if !call.stream_write => {
            let mut file =
                tokio::fs::File::open(crate::agent_fs_ops::resolve(cwd.as_path(), &path))
                    .await
                    .map_err(|e| Failure::at(e, "open", Some(&path), None))?;
            loop {
                let mut bytes = vec![0; codex_file_system::FILE_READ_CHUNK_SIZE];
                let len = match file.read(&mut bytes).await {
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    result => result.map_err(|e| Failure::at(e, "read", Some(&path), None))?,
                };
                if len == 0 {
                    #[cfg(unix)]
                    close_target(file).await?;
                    write_response(FsAgentResponse::Chunk {
                        chunk: Vec::new().into(),
                        eof: true,
                    })
                    .await?;
                    return Ok(());
                }
                bytes.truncate(len);
                write_response(FsAgentResponse::Chunk {
                    chunk: bytes.into(),
                    eof: false,
                })
                .await?;
            }
        }
        AgentFsOp::WriteFile {
            path,
            data,
            flag,
            mode,
            ..
        } if call.stream_write && data.is_empty() => {
            let file = tokio::task::spawn_blocking(move || {
                crate::agent_fs_ops::open_write(cwd.as_path(), &path, flag, mode)
            })
            .await
            .map_err(io::Error::other)??;
            let mut file = tokio::fs::File::from_std(file);
            write_response(FsAgentResponse::Ready).await?;
            let mut bytes = Vec::new();
            loop {
                let len = stdin.read_u32().await? as usize;
                if len == 0 {
                    break;
                }
                if len > codex_file_system::FILE_WRITE_CHUNK_SIZE {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "oversized fs write chunk",
                    )
                    .into());
                }
                bytes.resize(len, 0);
                stdin.read_exact(&mut bytes).await?;
                file.write_all(&bytes)
                    .await
                    .map_err(|e| Failure::at(e, "write", None, None))?;
                file.flush()
                    .await
                    .map_err(|e| Failure::at(e, "write", None, None))?;
                write_response(FsAgentResponse::Ready).await?;
            }
            #[cfg(unix)]
            close_target(file).await?;
            Ok(())
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid stream operation").into()),
    }
}

#[cfg(unix)]
async fn close_target(file: tokio::fs::File) -> Result<(), Failure> {
    let file = file.into_std().await;
    tokio::task::spawn_blocking(move || crate::agent_fs_ops::close_file(file))
        .await
        .map_err(io::Error::other)?
        .map_err(|e| Failure::at(e, "close", None, None))
}

async fn write_response(response: FsAgentResponse) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(&response)?;
    bytes.push(b'\n');
    let mut stdout = tokio::io::stdout();
    stdout.write_all(&bytes).await?;
    stdout.flush().await
}

pub(crate) trait AgentExchange: Send + 'static {
    /// Advances one already registered helper. Dropping the session cancels
    /// blocked I/O and abandons any unapproved tree.
    fn step(
        &mut self,
        command: FsAgentCommand,
    ) -> impl Future<Output = io::Result<FsAgentResponse>> + Send;
}

pub(crate) fn consume(
    session: impl AgentExchange,
    contents: Option<Vec<u8>>,
    receipt: Option<Receipt>,
    read_base64: bool,
) -> codex_file_system::ExecutorFileSystemFuture<'static, AgentFsResult> {
    Box::pin(consume_response(session, contents, receipt, read_base64))
}

#[tracing::instrument(skip_all)]
async fn consume_response(
    mut session: impl AgentExchange,
    contents: Option<Vec<u8>>,
    mut receipt: Option<Receipt>,
    read_base64: bool,
) -> io::Result<AgentFsResult> {
    async fn advance(
        session: &mut impl AgentExchange,
        command: FsAgentCommand,
        receipt: &mut Option<Receipt>,
    ) -> io::Result<FsAgentResponse> {
        let mut response = session.step(command).await?;
        while let FsAgentResponse::Evidence { frame } = response {
            receipt
                .as_mut()
                .ok_or_else(|| io::Error::other("unexpected evidence"))?
                .ingest(frame);
            response = session.step(FsAgentCommand::Next).await?;
        }
        Ok(response)
    }
    fn finish(response: FsAgentResponse, receipt: Option<Receipt>) -> io::Result<AgentFsResult> {
        let result = final_result(response)?;
        Ok(match receipt {
            Some(receipt) => receipt.finish(result),
            None => result,
        })
    }
    let mut response = advance(&mut session, FsAgentCommand::Next, &mut receipt).await?;
    match response {
        FsAgentResponse::Interruptible => Ok(AgentFsResult::Interruptible {
            pending: consume(session, contents, receipt, read_base64),
        }),
        FsAgentResponse::Ready => {
            let data = contents.ok_or_else(|| io::Error::other("unexpected fs write stream"))?;
            for bytes in data.chunks(codex_file_system::FILE_WRITE_CHUNK_SIZE) {
                response = advance(
                    &mut session,
                    FsAgentCommand::WriteChunk {
                        chunk: bytes.to_vec().into(),
                    },
                    &mut receipt,
                )
                .await?;
                if !matches!(response, FsAgentResponse::Ready) {
                    return finish(response, receipt);
                }
            }
            finish(
                advance(&mut session, FsAgentCommand::FinishWrite, &mut receipt).await?,
                receipt,
            )
        }
        FsAgentResponse::Chunk { .. } => {
            let mut bytes = Vec::new();
            loop {
                let FsAgentResponse::Chunk { chunk, eof } = response else {
                    return finish(response, receipt);
                };
                if chunk.as_ref().len() > codex_file_system::FILE_READ_CHUNK_SIZE
                    || (!eof && chunk.as_ref().is_empty())
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid fs read chunk",
                    ));
                }
                bytes.extend_from_slice(chunk.as_ref());
                if eof {
                    if read_base64 {
                        return Ok(AgentFsResult::Done {
                            value: Some(base64::engine::general_purpose::STANDARD.encode(&bytes)),
                        });
                    }
                    return Ok(match String::from_utf8(bytes) {
                        Ok(value) => AgentFsResult::Done { value: Some(value) },
                        Err(err) => AgentFsResult::MalformedText {
                            lossy: String::from_utf8_lossy(err.as_bytes()).into_owned(),
                        },
                    });
                }
                response = session.step(FsAgentCommand::Next).await?;
            }
        }
        FsAgentResponse::Review { path } => Ok(AgentFsResult::Review {
            path,
            pending: Box::pin(async move {
                finish(
                    advance(&mut session, FsAgentCommand::Grant, &mut receipt).await?,
                    receipt,
                )
            }),
        }),
        response => finish(response, receipt),
    }
}

pub(crate) fn terminal(response: &FsAgentResponse) -> bool {
    matches!(
        response,
        FsAgentResponse::Done { .. }
            | FsAgentResponse::Error(_)
            | FsAgentResponse::Chunk { eof: true, .. }
    )
}

/// The child owns every potentially blocking target descriptor. Dropping it
/// uses codex-utils-pty's KillAndReap policy even while a FIFO has no peer.
pub(crate) struct AgentPipe {
    child: Option<codex_utils_pty::Child>,
    stdout: BufReader<tokio::process::ChildStdout>,
    stderr: tokio::task::JoinHandle<io::Result<Vec<u8>>>,
    awaiting: Awaiting,
    evidence_token: Option<uuid::Uuid>,
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum Awaiting {
    Response,
    Review,
    Bytes,
}

impl AgentPipe {
    pub(crate) async fn start(
        local: &SandboxedFileSystem,
        request: AgentFsRequest,
        stream_write: bool,
    ) -> io::Result<Self> {
        request
            .sandbox
            .validate_file_system_paths_for_current_host()?;
        let command = local.agent_command(&request.sandbox).await?;
        let call = helper_call(request, stream_write).await;
        let mut child = spawn_command(command, codex_utils_pty::ChildStdin::Piped)
            .map_err(map_sandbox_error)?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing fs helper stdout"))?,
        );
        let stderr = drain_helper_stderr(&mut child);
        let evidence_token = call.capture.as_ref().map(|ctx| ctx.token);
        let mut bytes = serde_json::to_vec(&FsHelperRequest::Agent(call))?;
        bytes.push(b'\n');
        child
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::other("missing fs helper stdin"))?
            .write_all(&bytes)
            .await?;
        Ok(Self {
            child: Some(child),
            stdout,
            stderr,
            awaiting: Awaiting::Response,
            evidence_token,
        })
    }
}

impl AgentExchange for AgentPipe {
    async fn step(&mut self, command: FsAgentCommand) -> io::Result<FsAgentResponse> {
        let child = self
            .child
            .as_mut()
            .ok_or_else(|| io::Error::other("closed fs helper"))?;
        match (self.awaiting, command) {
            (Awaiting::Response, FsAgentCommand::Next) => {}
            (Awaiting::Review, FsAgentCommand::Grant) => {
                let mut grant = serde_json::to_vec(&RemovalGrant {
                    home: executor_home().await,
                })?;
                grant.push(b'\n');
                child
                    .stdin
                    .as_mut()
                    .ok_or_else(|| io::Error::other("missing fs helper stdin"))?
                    .write_all(&grant)
                    .await?;
            }
            (Awaiting::Bytes, FsAgentCommand::WriteChunk { chunk })
                if (1..=codex_file_system::FILE_WRITE_CHUNK_SIZE)
                    .contains(&chunk.as_ref().len()) =>
            {
                let stdin = child
                    .stdin
                    .as_mut()
                    .ok_or_else(|| io::Error::other("missing fs helper stdin"))?;
                stdin.write_u32(chunk.as_ref().len() as u32).await?;
                stdin.write_all(chunk.as_ref()).await?;
            }
            (Awaiting::Bytes, FsAgentCommand::FinishWrite) => {
                let mut stdin = child
                    .stdin
                    .take()
                    .ok_or_else(|| io::Error::other("missing fs helper stdin"))?;
                stdin.write_u32(0).await?;
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "unexpected fs continuation",
                ));
            }
        }
        let mut bytes = Vec::new();
        self.stdout.read_until(b'\n', &mut bytes).await?;
        let response = match serde_json::from_slice::<FsAgentResponse>(&bytes) {
            Ok(FsAgentResponse::Evidence { .. }) => {
                return Err(io::Error::other("unsigned evidence frame"));
            }
            Err(_)
                if let Ok(message) = serde_json::from_slice::<HelperEvidence>(&bytes)
                    && Some(message.token) == self.evidence_token =>
            {
                Ok(FsAgentResponse::Evidence {
                    frame: message.frame,
                })
            }
            result => result,
        };
        if response.as_ref().map_or(true, terminal)
            && let Some(child) = self.child.take()
        {
            reap_helper_after_response(child, &mut self.stderr)
                .await
                .map_err(map_sandbox_error)?;
        }
        let response = response?;
        self.awaiting = match response {
            FsAgentResponse::Ready => Awaiting::Bytes,
            FsAgentResponse::Review { .. } => Awaiting::Review,
            _ => Awaiting::Response,
        };
        Ok(response)
    }
}

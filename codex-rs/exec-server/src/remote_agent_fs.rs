//! Authored operations keep operands on the selected executor. A connection-
//! scoped helper is registered before admission returns so fs/close cancels a
//! pending open or blocked I/O as well as an outstanding review.

use std::io;

use codex_file_system::AgentFsRequest;
use codex_file_system::AgentFsResult;
use uuid::Uuid;

use super::RemoteHandle;
use super::map_remote_error;
use crate::ExecServerClient;
use crate::agent_fs_dispatch::{AgentExchange, consume, take_write_body, terminal};
use crate::protocol::FsAgentCommand;
use crate::protocol::FsAgentParams;
use crate::protocol::FsAgentResponse;

pub(super) async fn execute(
    client: ExecServerClient,
    mut request: AgentFsRequest,
    journal: Option<(String, String)>,
) -> io::Result<AgentFsResult> {
    let handle_id = Uuid::new_v4().simple().to_string();
    let receipt = crate::agent_fs_receipt::Receipt::for_request(&request).await;
    let read_base64 = matches!(
        request.op,
        codex_file_system::AgentFsOp::ReadFile {
            encoding: Some(codex_file_system::AgentFsEncoding::Base64),
            ..
        }
    );
    let contents = take_write_body(&mut request.op)?;
    let stream_write = contents.is_some();
    // Start acknowledges helper admission, not completion of the FS call.
    // Even a stopped FIFO peer cannot prevent this acknowledgement. If the
    // caller cancelled, Tokio drops the unclaimed registration after Start.
    let registration = tokio::spawn(async move {
        let response = client
            .fs_agent(FsAgentParams {
                handle_id: handle_id.clone(),
                command: FsAgentCommand::Start {
                    journal,
                    request: Box::new(request),
                    stream_write,
                },
            })
            .await
            .map_err(map_remote_error)?;
        if !matches!(response, FsAgentResponse::Ready) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "fs helper was not registered",
            ));
        }
        Ok(RemoteHandle {
            client,
            handle_id,
            active: true,
            unclaimed_slot: None,
            runtime: tokio::runtime::Handle::current(),
        })
    })
    .await
    .map_err(io::Error::other)??;
    consume(registration, contents, receipt, read_base64).await
}

#[tracing::instrument(skip_all)]
pub(super) async fn open_journal(
    client: ExecServerClient,
) -> io::Result<Box<dyn codex_file_system::RemoteFsJournal>> {
    let handle = RemoteHandle {
        client,
        handle_id: Uuid::new_v4().simple().to_string(),
        active: true,
        unclaimed_slot: None,
        runtime: tokio::runtime::Handle::current(),
    };
    let response = handle
        .client
        .fs_agent(FsAgentParams {
            handle_id: handle.handle_id.clone(),
            command: FsAgentCommand::OpenJournal,
        })
        .await
        .map_err(map_remote_error)?;
    if !matches!(response, FsAgentResponse::Ready) {
        return Err(io::Error::other("executor refused filesystem journal"));
    }
    Ok(Box::new(handle))
}

impl codex_file_system::RemoteFsJournal for RemoteHandle {
    fn execute(
        &self,
        key: String,
        request: AgentFsRequest,
    ) -> codex_file_system::ExecutorFileSystemFuture<'_, AgentFsResult> {
        Box::pin(execute(
            self.client.clone(),
            request,
            Some((self.handle_id.clone(), key)),
        ))
    }

    fn rollback(&self, key: String) -> codex_file_system::ExecutorFileSystemFuture<'_, ()> {
        Box::pin(async move {
            let response = self
                .client
                .fs_agent(FsAgentParams {
                    handle_id: self.handle_id.clone(),
                    command: FsAgentCommand::Rollback { key },
                })
                .await
                .map_err(map_remote_error)?;
            match response {
                FsAgentResponse::Done { .. } => Ok(()),
                _ => Err(io::Error::other(
                    "executor did not confirm filesystem rollback",
                )),
            }
        })
    }
}

impl AgentExchange for RemoteHandle {
    async fn step(&mut self, command: FsAgentCommand) -> io::Result<FsAgentResponse> {
        let response = self
            .client
            .fs_agent(FsAgentParams {
                handle_id: self.handle_id.clone(),
                command,
            })
            .await
            .map_err(map_remote_error)?;
        self.active = !terminal(&response);
        Ok(response)
    }
}

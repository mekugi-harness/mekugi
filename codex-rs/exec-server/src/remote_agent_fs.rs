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
) -> io::Result<AgentFsResult> {
    let handle_id = Uuid::new_v4().simple().to_string();
    let receipt = crate::agent_fs_receipt::Receipt::for_request(&request).await;
    let contents = take_write_body(&mut request.op);
    let stream_write = contents.is_some();
    // Start acknowledges helper admission, not completion of the FS call.
    // Even a stopped FIFO peer cannot prevent this acknowledgement. If the
    // caller cancelled, Tokio drops the unclaimed registration after Start.
    let registration = tokio::spawn(async move {
        let response = client
            .fs_agent(FsAgentParams {
                handle_id: handle_id.clone(),
                command: FsAgentCommand::Start {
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
            runtime: tokio::runtime::Handle::current(),
        })
    })
    .await
    .map_err(io::Error::other)??;
    consume(registration, contents, receipt).await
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

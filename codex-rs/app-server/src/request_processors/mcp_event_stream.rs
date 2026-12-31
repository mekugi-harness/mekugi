use codex_app_server_protocol::JSONRPCErrorError;
use codex_app_server_protocol::McpServerEventStreamStartParams;
use codex_protocol::ThreadId;
use tokio::sync::oneshot;

use super::mcp_processor::McpRequestProcessor;
use crate::error_code::invalid_request;
use crate::outgoing_message::ConnectionId;

pub(crate) type McpEventStreamReady = oneshot::Receiver<Result<(), JSONRPCErrorError>>;

#[derive(Debug, Default)]
pub(crate) struct McpEventStreams;

impl McpEventStreams {
    pub(crate) async fn start(
        &self,
        _connection_id: ConnectionId,
        _params: McpServerEventStreamStartParams,
        _processor: McpRequestProcessor,
    ) -> Result<McpEventStreamReady, JSONRPCErrorError> {
        Err(invalid_request("MCP event subscriptions are not supported"))
    }

    pub(crate) async fn wait_for_activation(
        &self,
        _subscription_id: &str,
        ready: McpEventStreamReady,
    ) -> Result<(), JSONRPCErrorError> {
        ready
            .await
            .unwrap_or_else(|_| Err(invalid_request("MCP event subscriptions are not supported")))
    }

    pub(crate) async fn stop(&self, _subscription_id: &str) {}

    pub(crate) async fn stop_thread(&self, _thread_id: ThreadId) {}

    pub(crate) async fn clear(&self) {}
}

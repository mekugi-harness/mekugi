use super::*;

#[derive(Clone)]
pub(crate) struct WindowsSandboxRequestProcessor {}

impl WindowsSandboxRequestProcessor {
    pub(crate) fn new(
        _outgoing: Arc<OutgoingMessageSender>,
        _config: Arc<Config>,
        _config_manager: ConfigManager,
    ) -> Self {
        Self {}
    }

    pub(crate) async fn windows_sandbox_readiness(
        &self,
        request_id: &ConnectionRequestId,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        let _ = request_id;
        Ok(Some(
            WindowsSandboxReadinessResponse {
                status: WindowsSandboxReadiness::NotConfigured,
            }
            .into(),
        ))
    }

    pub(crate) async fn windows_sandbox_setup_start(
        &self,
        _request_id: &ConnectionRequestId,
        _params: WindowsSandboxSetupStartParams,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        Err(invalid_request(
            "Windows sandboxing is not supported".to_string(),
        ))
    }
}

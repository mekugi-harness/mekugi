use super::*;

#[derive(Clone)]
pub(crate) struct WindowsSandboxRequestProcessor {}

impl WindowsSandboxRequestProcessor {
    pub(crate) fn new() -> Self {
        Self {}
    }

    pub(crate) async fn windows_sandbox_readiness(
        &self,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        Ok(Some(
            WindowsSandboxReadinessResponse {
                status: WindowsSandboxReadiness::NotConfigured,
            }
            .into(),
        ))
    }

    pub(crate) async fn windows_sandbox_setup_start(
        &self,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        Err(invalid_request(
            "Windows sandboxing is not supported".to_string(),
        ))
    }
}

use super::super::bedrock_auth::BedrockProviderConfig;
use super::super::bedrock_auth::prepare_bedrock_provider;
use super::super::config_processor::map_error as map_config_error;
use super::AccountRequestProcessor;
use super::CloudLoginProvider;
use crate::error_code::invalid_request;
use codex_app_server_protocol::AwsCredentialType;
use codex_app_server_protocol::BedrockDiscoverParams;
use codex_app_server_protocol::BedrockDiscoverResponse;
use codex_app_server_protocol::BedrockEnvironmentCredential;
use codex_app_server_protocol::BedrockProviderId;
use codex_app_server_protocol::BedrockSetupParams;
use codex_app_server_protocol::BedrockSetupResponse;
use codex_app_server_protocol::ClientResponsePayload;
use codex_app_server_protocol::JSONRPCErrorError;
use codex_login::CodexAuth;
use codex_model_provider::is_supported_amazon_bedrock_region;

const AWS_BEARER_TOKEN_BEDROCK: &str = "AWS_BEARER_TOKEN_BEDROCK";

impl AccountRequestProcessor {
    pub(crate) async fn bedrock_discover(
        &self,
        _params: BedrockDiscoverParams,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        self.ensure_provider_login_allowed(CloudLoginProvider::AmazonBedrock)?;

        let region = non_empty_env_var("AWS_REGION");
        let environment_credentials = non_empty_env_var(AWS_BEARER_TOKEN_BEDROCK)
            .map(|_| BedrockEnvironmentCredential {
                credential_type: AwsCredentialType::BedrockApiKey,
                region,
            })
            .into_iter()
            .collect();

        Ok(Some(
            BedrockDiscoverResponse {
                environment_credentials,
            }
            .into(),
        ))
    }

    pub(crate) async fn bedrock_setup(
        &self,
        params: BedrockSetupParams,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        self.ensure_provider_login_allowed(CloudLoginProvider::AmazonBedrock)?;
        let BedrockSetupParams::Environment {
            region,
            provider_id,
        } = params;
        let region = region.trim();
        let write = prepare_bedrock_provider(
            &self.config_manager,
            BedrockProviderConfig {
                provider_id: provider_id.unwrap_or(BedrockProviderId::AmazonBedrock),
                region: Some(region),
            },
        )
        .await?;
        if matches!(
            self.auth_manager.auth_cached(),
            Some(CodexAuth::BedrockApiKey(_) | CodexAuth::BedrockAccessKeys(_))
        ) {
            return Err(invalid_request(
                "Codex-managed Bedrock credentials are already configured and take priority over AWS environment credentials. Run `codex logout` and try again.",
            ));
        }

        if !is_supported_amazon_bedrock_region(region) {
            return Err(invalid_request(format!(
                "Amazon Bedrock does not support region `{region}`"
            )));
        }

        if non_empty_env_var(AWS_BEARER_TOKEN_BEDROCK).is_none() {
            return Err(invalid_request(
                "Set AWS_BEARER_TOKEN_BEDROCK before selecting environment authentication.",
            ));
        }

        // TODO: Validate the selected credentials against Bedrock ListModels once supported.
        self.cancel_active_login().await;
        self.config_manager
            .commit_provider_config(write)
            .await
            .map_err(map_config_error)?;
        self.model_catalog.invalidate().await;

        Ok(Some(BedrockSetupResponse {}.into()))
    }
}

fn non_empty_env_var(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

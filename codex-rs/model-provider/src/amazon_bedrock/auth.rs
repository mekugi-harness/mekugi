use std::sync::Arc;

use codex_api::SharedAuthProvider;
use codex_login::AuthManager;
use codex_login::CodexAuth;
use codex_model_provider_info::ModelProviderAwsAuthInfo;
use codex_model_provider_info::ModelProviderInfo;
use codex_protocol::config_types::CallerEnvironment;
use codex_protocol::error::CodexErr;
use codex_protocol::error::Result;

use crate::BearerAuthProvider;

use super::mantle::region_from_config;

pub(super) const AWS_BEARER_TOKEN_BEDROCK_ENV_VAR: &str = "AWS_BEARER_TOKEN_BEDROCK";
const AWS_ACCESS_KEY_ID_ENV_VAR: &str = "AWS_ACCESS_KEY_ID";
const AWS_SECRET_ACCESS_KEY_ENV_VAR: &str = "AWS_SECRET_ACCESS_KEY";
const AWS_REGION_ENV_VAR: &str = "AWS_REGION";
const AWS_DEFAULT_REGION_ENV_VAR: &str = "AWS_DEFAULT_REGION";

pub(super) fn lookup_env_var(
    caller_environment: Option<&CallerEnvironment>,
    name: &'static str,
) -> std::result::Result<String, std::env::VarError> {
    CallerEnvironment::lookup(caller_environment, name).ok_or(std::env::VarError::NotPresent)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BedrockAuthSource {
    CommandBearerToken,
    CredentialExport,
    ConfiguredAwsProfile,
    ManagedBearerToken,
    ManagedAccessKeys,
    EnvBearerToken,
    EnvAwsCredentials,
    AwsSdk,
}

pub(super) enum BedrockAuthMethod {
    ManagedBearerToken { token: String, region: String },
    EnvBearerToken { token: String, region: String },
}

pub(super) fn auth_source(
    provider_info: &ModelProviderInfo,
    auth_manager: Option<&AuthManager>,
    env_var: impl Fn(&'static str) -> std::result::Result<String, std::env::VarError> + Copy,
) -> BedrockAuthSource {
    if provider_info.has_command_auth() {
        BedrockAuthSource::CommandBearerToken
    } else if provider_info
        .aws
        .as_ref()
        .is_some_and(|aws| aws.credential_export.is_some())
    {
        BedrockAuthSource::CredentialExport
    } else if provider_info
        .aws
        .as_ref()
        .is_some_and(|aws| aws.profile.is_some())
    {
        BedrockAuthSource::ConfiguredAwsProfile
    } else if matches!(
        auth_manager.and_then(AuthManager::auth_cached),
        Some(CodexAuth::BedrockApiKey(_))
    ) {
        BedrockAuthSource::ManagedBearerToken
    } else if matches!(
        auth_manager.and_then(AuthManager::auth_cached),
        Some(CodexAuth::BedrockAccessKeys(_))
    ) {
        BedrockAuthSource::ManagedAccessKeys
    } else if non_empty_env_var_from(AWS_BEARER_TOKEN_BEDROCK_ENV_VAR, env_var).is_some() {
        BedrockAuthSource::EnvBearerToken
    } else if non_empty_env_var_from(AWS_ACCESS_KEY_ID_ENV_VAR, env_var).is_some()
        && non_empty_env_var_from(AWS_SECRET_ACCESS_KEY_ENV_VAR, env_var).is_some()
    {
        BedrockAuthSource::EnvAwsCredentials
    } else {
        BedrockAuthSource::AwsSdk
    }
}

pub(super) async fn resolve_auth_method(
    source: BedrockAuthSource,
    managed_auth: Option<&CodexAuth>,
    aws: &ModelProviderAwsAuthInfo,
    caller_environment: Option<&CallerEnvironment>,
) -> Result<BedrockAuthMethod> {
    match source {
        BedrockAuthSource::CommandBearerToken => Err(CodexErr::Fatal(
            "Amazon Bedrock command authentication must be resolved by the model provider"
                .to_string(),
        )),
        BedrockAuthSource::ManagedBearerToken => {
            let Some(CodexAuth::BedrockApiKey(auth)) = managed_auth else {
                return Err(CodexErr::Fatal(
                    "selected Codex-managed Amazon Bedrock API key is no longer available"
                        .to_string(),
                ));
            };
            Ok(BedrockAuthMethod::ManagedBearerToken {
                token: auth.api_key.clone(),
                region: auth.region.clone(),
            })
        }
        BedrockAuthSource::EnvBearerToken => {
            let env_var = |name| lookup_env_var(caller_environment, name);
            let token = non_empty_env_var_from(AWS_BEARER_TOKEN_BEDROCK_ENV_VAR, env_var)
                .ok_or_else(|| {
                    CodexErr::Fatal(
                        "selected `AWS_BEARER_TOKEN_BEDROCK` credential is no longer available"
                            .to_string(),
                    )
                })?;
            let region = bearer_token_region(aws, env_var)?;
            Ok(BedrockAuthMethod::EnvBearerToken { token, region })
        }
        BedrockAuthSource::CredentialExport
        | BedrockAuthSource::ConfiguredAwsProfile
        | BedrockAuthSource::ManagedAccessKeys
        | BedrockAuthSource::EnvAwsCredentials
        | BedrockAuthSource::AwsSdk => Err(CodexErr::InvalidRequest(
            "AWS SigV4 / profile authentication for Amazon Bedrock is not supported; use a Bedrock bearer token or provider command auth"
                .to_string(),
        )),
    }
}

pub(super) async fn resolve_provider_auth(
    source: BedrockAuthSource,
    managed_auth: Option<&CodexAuth>,
    aws: &ModelProviderAwsAuthInfo,
    caller_environment: Option<&CallerEnvironment>,
) -> Result<SharedAuthProvider> {
    match resolve_auth_method(source, managed_auth, aws, caller_environment).await? {
        BedrockAuthMethod::ManagedBearerToken { token, .. }
        | BedrockAuthMethod::EnvBearerToken { token, .. } => Ok(Arc::new(BearerAuthProvider {
            token: Some(token),
            account_id: None,
            is_fedramp_account: false,
        })),
    }
}

pub(super) async fn resolve_region(
    source: BedrockAuthSource,
    managed_auth: Option<&CodexAuth>,
    aws: &ModelProviderAwsAuthInfo,
    caller_environment: Option<&CallerEnvironment>,
) -> Result<String> {
    if source == BedrockAuthSource::CommandBearerToken {
        if caller_environment.is_some() {
            return caller_region(aws, caller_environment);
        }
        return bearer_token_region(aws, |name| lookup_env_var(caller_environment, name));
    }

    match resolve_auth_method(source, managed_auth, aws, caller_environment).await? {
        BedrockAuthMethod::ManagedBearerToken { region, .. }
        | BedrockAuthMethod::EnvBearerToken { region, .. } => Ok(region),
    }
}

fn non_empty_env_var_from(
    name: &'static str,
    env_var: impl Fn(&'static str) -> std::result::Result<String, std::env::VarError>,
) -> Option<String> {
    env_var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn configured_or_env_region(
    aws: &ModelProviderAwsAuthInfo,
    env_var: impl Fn(&'static str) -> std::result::Result<String, std::env::VarError> + Copy,
) -> Option<String> {
    region_from_config(aws)
        .or_else(|| non_empty_env_var_from(AWS_REGION_ENV_VAR, env_var))
        .or_else(|| non_empty_env_var_from(AWS_DEFAULT_REGION_ENV_VAR, env_var))
}

pub(super) fn bearer_token_region(
    aws: &ModelProviderAwsAuthInfo,
    env_var: impl Fn(&'static str) -> std::result::Result<String, std::env::VarError> + Copy,
) -> Result<String> {
    configured_or_env_region(aws, env_var).ok_or_else(|| {
        CodexErr::Fatal(
            "Amazon Bedrock bearer token auth requires \
`model_providers.amazon-bedrock.aws.region`, `AWS_REGION`, or `AWS_DEFAULT_REGION`"
                .to_string(),
        )
    })
}

fn caller_region(
    aws: &ModelProviderAwsAuthInfo,
    caller_environment: Option<&CallerEnvironment>,
) -> Result<String> {
    configured_or_env_region(aws, |name| lookup_env_var(caller_environment, name)).ok_or_else(
        || {
            CodexErr::InvalidRequest(
            "Amazon Bedrock requires `model_providers.amazon-bedrock.aws.region`, `AWS_REGION`, \
or `AWS_DEFAULT_REGION` in the caller environment"
                .to_string(),
        )
        },
    )
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use codex_api::AuthProvider;
    use codex_login::auth::BedrockAccessKeysAuth;
    use codex_login::auth::BedrockApiKeyAuth;
    use codex_model_provider_info::AwsCredentialExportConfig;
    use pretty_assertions::assert_eq;

    use super::*;

    fn missing_env_var(_: &'static str) -> std::result::Result<String, std::env::VarError> {
        Err(std::env::VarError::NotPresent)
    }

    #[test]
    fn bedrock_auth_source_distinguishes_static_environment_credentials() {
        let provider = ModelProviderInfo::create_amazon_bedrock_provider(/*aws*/ None);
        let configured_profile_provider =
            ModelProviderInfo::create_amazon_bedrock_provider(Some(ModelProviderAwsAuthInfo {
                profile: Some("configured-profile".to_string()),
                region: Some("us-west-2".to_string()),
                credential_export: None,
                auth_refresh: None,
            }));
        let credential_export_provider =
            ModelProviderInfo::create_amazon_bedrock_provider(Some(ModelProviderAwsAuthInfo {
                profile: None,
                region: Some("us-west-2".to_string()),
                credential_export: Some(AwsCredentialExportConfig {
                    command: "export-credentials".to_string(),
                    args: Vec::new(),
                    timeout_ms: NonZeroU64::new(30_000).expect("timeout should be non-zero"),
                }),
                auth_refresh: None,
            }));
        let managed_auth =
            AuthManager::from_auth_for_testing(CodexAuth::BedrockApiKey(BedrockApiKeyAuth {
                api_key: "managed-bedrock-api-key".to_string(),
                region: "us-east-1".to_string(),
            }));
        let managed_access_keys = AuthManager::from_auth_for_testing(CodexAuth::BedrockAccessKeys(
            BedrockAccessKeysAuth {
                access_key_id: "managed-access-key-id".to_string(),
                secret_access_key: "managed-secret-access-key".to_string(),
                session_token: None,
            },
        ));
        let cases: &[(
            &ModelProviderInfo,
            Option<&AuthManager>,
            &[&str],
            BedrockAuthSource,
        )] = &[
            (
                &credential_export_provider,
                Some(managed_auth.as_ref()),
                &[
                    AWS_BEARER_TOKEN_BEDROCK_ENV_VAR,
                    AWS_ACCESS_KEY_ID_ENV_VAR,
                    AWS_SECRET_ACCESS_KEY_ENV_VAR,
                ],
                BedrockAuthSource::CredentialExport,
            ),
            (
                &credential_export_provider,
                Some(managed_access_keys.as_ref()),
                &[AWS_BEARER_TOKEN_BEDROCK_ENV_VAR],
                BedrockAuthSource::CredentialExport,
            ),
            (
                &configured_profile_provider,
                Some(managed_auth.as_ref()),
                &[
                    AWS_BEARER_TOKEN_BEDROCK_ENV_VAR,
                    AWS_ACCESS_KEY_ID_ENV_VAR,
                    AWS_SECRET_ACCESS_KEY_ENV_VAR,
                ],
                BedrockAuthSource::ConfiguredAwsProfile,
            ),
            (
                &provider,
                Some(managed_auth.as_ref()),
                &[AWS_BEARER_TOKEN_BEDROCK_ENV_VAR],
                BedrockAuthSource::ManagedBearerToken,
            ),
            (
                &configured_profile_provider,
                Some(managed_access_keys.as_ref()),
                &[AWS_BEARER_TOKEN_BEDROCK_ENV_VAR],
                BedrockAuthSource::ConfiguredAwsProfile,
            ),
            (
                &provider,
                Some(managed_access_keys.as_ref()),
                &[AWS_BEARER_TOKEN_BEDROCK_ENV_VAR],
                BedrockAuthSource::ManagedAccessKeys,
            ),
            (
                &provider,
                None,
                &[
                    AWS_BEARER_TOKEN_BEDROCK_ENV_VAR,
                    AWS_ACCESS_KEY_ID_ENV_VAR,
                    AWS_SECRET_ACCESS_KEY_ENV_VAR,
                ],
                BedrockAuthSource::EnvBearerToken,
            ),
            (
                &provider,
                None,
                &[AWS_ACCESS_KEY_ID_ENV_VAR, AWS_SECRET_ACCESS_KEY_ENV_VAR],
                BedrockAuthSource::EnvAwsCredentials,
            ),
            (
                &provider,
                None,
                &[AWS_ACCESS_KEY_ID_ENV_VAR],
                BedrockAuthSource::AwsSdk,
            ),
            (
                &provider,
                None,
                &["AWS_PROFILE", AWS_REGION_ENV_VAR],
                BedrockAuthSource::AwsSdk,
            ),
        ];

        for (provider, auth_manager, variables, expected) in cases {
            let actual = auth_source(provider, *auth_manager, |name| {
                variables
                    .contains(&name)
                    .then(|| "configured".to_string())
                    .ok_or(std::env::VarError::NotPresent)
            });
            assert_eq!(actual, *expected, "{variables:?}");
        }
    }

    #[test]
    fn bedrock_bearer_auth_prefers_configured_region_and_uses_header() {
        let token = "bedrock-api-key-test".to_string();
        let region = bearer_token_region(
            &ModelProviderAwsAuthInfo {
                profile: None,
                region: Some(" us-west-2 ".to_string()),
                credential_export: None,
                auth_refresh: None,
            },
            |name| match name {
                AWS_REGION_ENV_VAR => Ok("eu-west-1".to_string()),
                _ => Err(std::env::VarError::NotPresent),
            },
        )
        .expect("configured region should resolve");
        let provider = BearerAuthProvider {
            token: Some(token),
            account_id: None,
            is_fedramp_account: false,
        };
        let mut headers = http::HeaderMap::new();

        provider.add_auth_headers(&mut headers).unwrap();

        assert_eq!(region, "us-west-2");
        assert!(
            headers
                .get(http::header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.starts_with("Bearer bedrock-api-key-"))
        );
    }

    #[test]
    fn bedrock_bearer_auth_uses_aws_region_env() {
        let region = bearer_token_region(
            &ModelProviderAwsAuthInfo {
                profile: None,
                region: None,
                credential_export: None,
                auth_refresh: None,
            },
            |name| match name {
                AWS_REGION_ENV_VAR => Ok(" eu-central-1 ".to_string()),
                _ => Err(std::env::VarError::NotPresent),
            },
        )
        .expect("AWS_REGION should resolve");

        assert_eq!(region, "eu-central-1");
    }

    #[test]
    fn bedrock_bearer_auth_uses_aws_default_region_env() {
        let region = bearer_token_region(
            &ModelProviderAwsAuthInfo {
                profile: None,
                region: None,
                credential_export: None,
                auth_refresh: None,
            },
            |name| match name {
                AWS_DEFAULT_REGION_ENV_VAR => Ok("ap-northeast-1".to_string()),
                _ => Err(std::env::VarError::NotPresent),
            },
        )
        .expect("AWS_DEFAULT_REGION should resolve");

        assert_eq!(region, "ap-northeast-1");
    }

    #[test]
    fn bedrock_bearer_auth_rejects_missing_configured_region() {
        let err = bearer_token_region(
            &ModelProviderAwsAuthInfo {
                profile: None,
                region: None,
                credential_export: None,
                auth_refresh: None,
            },
            missing_env_var,
        )
        .expect_err("missing region should fail");

        assert_eq!(
            err.to_string(),
            "Fatal error: Amazon Bedrock bearer token auth requires \
`model_providers.amazon-bedrock.aws.region`, `AWS_REGION`, or `AWS_DEFAULT_REGION`"
        );
    }
}

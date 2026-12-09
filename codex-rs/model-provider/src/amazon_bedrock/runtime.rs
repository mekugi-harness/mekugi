use codex_login::CodexAuth;
use codex_model_provider_info::ModelProviderAwsAuthInfo;
use codex_protocol::config_types::CallerEnvironment;
use codex_protocol::error::CodexErr;
use codex_protocol::error::Result;

use super::auth::BedrockAuthSource;
use super::auth::resolve_region;

pub(super) fn is_valid_aws_region(region: &str) -> bool {
    !region.is_empty()
        && region.len() <= 63
        && !region.starts_with('-')
        && !region.ends_with('-')
        && region
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub(super) fn base_url(region: &str) -> String {
    format!("https://bedrock-runtime.{region}.amazonaws.com/openai/v1")
}

pub(super) async fn bedrock_runtime_base_url(
    source: BedrockAuthSource,
    managed_auth: Option<&CodexAuth>,
    aws: &ModelProviderAwsAuthInfo,
    caller_environment: Option<&CallerEnvironment>,
) -> Result<String> {
    let region = resolve_region(source, managed_auth, aws, caller_environment).await?;
    if !is_valid_aws_region(&region) {
        return Err(CodexErr::InvalidRequest(format!(
            "Amazon Bedrock region `{region}` is invalid"
        )));
    }
    Ok(base_url(&region))
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;

use codex_app_server_protocol::AuthMode as ApiAuthMode;
use codex_core::config::Config;
use codex_model_provider_info::OPENAI_PROVIDER_ID;
use codex_protocol::auth::AuthMode;

/// Converts the domain auth mode owned by `codex-protocol` into the app-server wire type owned by
/// `codex-app-server-protocol`.
///
/// The types stay separate so app-server protocol ownership does not leak into domain crates.
/// Because this crate owns neither type, Rust's orphan rules require an explicit conversion
/// function instead of a `From` implementation.
pub(crate) fn auth_mode_to_api(auth_mode: AuthMode) -> ApiAuthMode {
    match auth_mode {
        AuthMode::ApiKey => ApiAuthMode::ApiKey,
        AuthMode::Chatgpt => ApiAuthMode::Chatgpt,
        AuthMode::ChatgptAuthTokens => ApiAuthMode::ChatgptAuthTokens,
        AuthMode::Headers => ApiAuthMode::Headers,
        AuthMode::AgentIdentity => ApiAuthMode::AgentIdentity,
        AuthMode::PersonalAccessToken => ApiAuthMode::PersonalAccessToken,
        AuthMode::BedrockApiKey => ApiAuthMode::BedrockApiKey,
        AuthMode::BedrockAccessKeys => ApiAuthMode::BedrockAccessKeys,
    }
}

/// Whether this session's inference consumes Codex account quota.
pub(crate) fn uses_codex_account_rate_limits(config: &Config) -> bool {
    let provider = &config.model_provider;
    config.model_provider_id == OPENAI_PROVIDER_ID
        && codex_model_provider::provider_uses_first_party_auth_path(provider)
        && provider.model_catalog_url.is_none()
        && provider.base_url.as_deref().is_none_or(|base| {
            codex_http_client::is_openai_api_url(base)
                && url::Url::parse(base).is_ok_and(|url| {
                    url.host_str()
                        .is_some_and(codex_http_client::is_allowed_chatgpt_host)
                        && url.path().trim_end_matches('/') == "/backend-api/codex"
                })
        })
}

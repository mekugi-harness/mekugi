use std::collections::HashSet;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::GatewayAuthManager;
use codex_api::ModelsClient;
use codex_api::ReqwestTransport;
use codex_api::TransportError;
use codex_api::map_api_error;
use codex_features::RuntimeAuthMode;
use codex_http_client::ClientRouteClass;
use codex_http_client::HttpClientFactory;
use codex_http_client::is_openai_api_url;
use codex_login::AuthManager;
use codex_login::CodexAuth;
use codex_login::default_client::ClientRedirectPolicy;
use codex_login::default_client::create_client_for_route_async;
use codex_model_provider_info::CHATGPT_CODEX_BASE_URL;
use codex_model_provider_info::GatewayOAuthConfig;
use codex_model_provider_info::ModelProviderInfo;
use codex_models_manager::ModelCatalogOriginator;
use codex_models_manager::manager::ModelsEndpointClient;
use codex_models_manager::manager::ModelsEndpointFuture;
use codex_models_manager::manager::ModelsEndpointResponse;
use codex_models_manager::model_info::model_info_from_slug;
use codex_protocol::auth::AuthMode;
use codex_protocol::error::CodexErr;
use codex_protocol::error::Result as CoreResult;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::openai_models::ModelVisibility;
use codex_protocol::openai_models::ModelsResponse;
use codex_runtime_agent_instance::RuntimeAuthManager;
use http::HeaderMap;
use serde::Deserialize;
use tokio::time::timeout;

use crate::auth::uses_fedramp_api_key;
use crate::combined_auth::compose_auth;
use crate::provider::resolve_api_provider;
use crate::request_setup::resolve_request_auth;

const MODELS_REFRESH_TIMEOUT: Duration = Duration::from_secs(5);
const FEDRAMP_CODEX_BASE_URL: &str = "https://gov.chatgpt.com/backend-api/codex";

// Catalog requests use the model provider's credentials. Before enabling a fetch
// with gateway OAuth alone, check that the catalog URL has the same origin as the gateway.
fn supports_gateway_catalog(info: &ModelProviderInfo) -> bool {
    if info.is_openai() || info.gateway_oauth.is_none() {
        return false;
    }
    let (Some(base), Some(catalog)) = (info.base_url.as_deref(), info.model_catalog_url.as_deref())
    else {
        return false;
    };
    match (
        codex_http_client::validate_endpoint_url(base, "base_url"),
        codex_http_client::validate_endpoint_url(catalog, "model_catalog_url"),
    ) {
        (Ok(base), Ok(catalog)) => base.origin() == catalog.origin(),
        _ => false,
    }
}

/// Whether the provider's inference base URL is also the base URL for its own catalog.
pub(crate) fn uses_implicit_provider_catalog(info: &ModelProviderInfo) -> bool {
    info.model_catalog_url.is_none()
        && info.gateway_oauth.is_none()
        && info.base_url.as_deref().is_some_and(|url| {
            !info.requires_openai_auth
                || !info.supports_codex_backend_routes()
                || !is_openai_api_url(url)
        })
}

/// Provider-owned OpenAI-compatible `/models` endpoint.
#[derive(Debug)]
pub(crate) struct OpenAiModelsEndpoint {
    provider_info: ModelProviderInfo,
    auth_manager: Option<Arc<AuthManager>>,
    gateway_auth_manager: Option<Result<Arc<GatewayAuthManager>, String>>,
    transport_builder: Arc<dyn ModelsTransportBuilder>,
    runtime_auth: Option<(Arc<RuntimeAuthManager>, RuntimeAuthMode)>,
}

impl OpenAiModelsEndpoint {
    pub(crate) fn new(
        provider_info: ModelProviderInfo,
        auth_manager: Option<Arc<AuthManager>>,
        mut gateway_auth_manager: Option<Result<Arc<GatewayAuthManager>, String>>,
    ) -> Self {
        // Fetch with an existing gateway session; a catalog refresh must not open a browser.
        if supports_gateway_catalog(&provider_info)
            && let Some(Ok(manager)) = &mut gateway_auth_manager
        {
            *manager = manager.without_interactive_login();
        }
        let redirect_policy = if provider_info.model_catalog_url.is_some()
            || uses_implicit_provider_catalog(&provider_info)
            || provider_info
                .gateway_oauth
                .as_ref()
                .is_some_and(GatewayOAuthConfig::uses_credential_export)
        {
            ClientRedirectPolicy::Reject
        } else {
            ClientRedirectPolicy::Default
        };
        let auth_manager = auth_manager.filter(|_| {
            provider_info.requires_openai_auth
                || provider_info.has_command_auth()
                || provider_info.gateway_oauth.is_some()
        });
        Self {
            runtime_auth: None,
            provider_info,
            auth_manager,
            gateway_auth_manager,
            transport_builder: Arc::new(RouteAwareModelsTransportBuilder { redirect_policy }),
        }
    }

    /// Use the same runtime owner as the harness's model sessions.
    pub(crate) fn with_runtime_auth(
        mut self,
        runtime_auth: Option<(Arc<RuntimeAuthManager>, RuntimeAuthMode)>,
    ) -> Self {
        self.runtime_auth = runtime_auth.filter(|_| self.provider_info.requires_openai_auth);
        self
    }

    async fn auth(&self) -> Option<CodexAuth> {
        let auth_manager = self.auth_manager.clone()?;
        // Catalog startup has its own deadline. Let rotating credentials finish
        // saving even when that caller stops waiting.
        match tokio::spawn(async move { auth_manager.auth().await }).await {
            Ok(auth) => auth,
            Err(error) => {
                tracing::warn!(?error, "model catalog authentication task failed");
                None
            }
        }
    }

    fn is_default_openai_route(&self) -> bool {
        let info = &self.provider_info;
        info.is_openai()
            && info.base_url.as_deref().is_none_or(|base_url| {
                url::Url::parse(base_url)
                    .is_ok_and(|url| url.as_str().trim_end_matches('/') == CHATGPT_CODEX_BASE_URL)
            })
    }

    async fn uses_codex_backend(&self) -> bool {
        self.auth()
            .await
            .as_ref()
            .is_some_and(CodexAuth::uses_codex_backend)
    }

    async fn list_models(
        &self,
        client_version: &str,
        http_client_factory: HttpClientFactory,
    ) -> CoreResult<ModelsEndpointResponse> {
        timeout(
            MODELS_REFRESH_TIMEOUT,
            self.fetch_models(client_version, http_client_factory),
        )
        .await
        .map_err(|_| CodexErr::RequestTimeout)?
    }

    async fn fetch_models(
        &self,
        client_version: &str,
        http_client_factory: HttpClientFactory,
    ) -> CoreResult<ModelsEndpointResponse> {
        let resolved = resolve_request_auth(
            self.provider_info.clone(),
            self.auth_manager.clone(),
            self.runtime_auth.clone(),
            self.provider_info
                .model_catalog_url
                .as_deref()
                .map(String::as_str)
                .or(self.provider_info.base_url.as_deref())
                .map(str::to_owned),
        )
        .await?;
        let auth = resolved.credential.clone();
        let identity = crate::models_identity::identity(&self.provider_info, auth.as_ref())?;
        let mut api_provider = resolve_api_provider(&self.provider_info, auth.as_ref())?;
        if (auth.as_ref().is_some_and(CodexAuth::is_api_key_auth) || self.has_provider_api_key())
            && self.supports_api_key_models()
            && self.provider_info.base_url.is_none()
            && self.provider_info.model_catalog_url.is_none()
        {
            // Codex metadata is served by the Codex backend, not the public /v1/models API.
            api_provider.base_url = if uses_fedramp_api_key(auth.as_ref(), &self.provider_info)? {
                FEDRAMP_CODEX_BASE_URL
            } else {
                CHATGPT_CODEX_BASE_URL
            }
            .to_string();
        }
        let http_client_factory = resolved
            .bind_http_client_factory(http_client_factory)
            .map_err(|error| map_api_error(error.into()))?;
        resolved.validate_headers(&api_provider.headers)?;
        let resolved = compose_auth(
            &self.provider_info,
            self.gateway_auth_manager.as_ref(),
            resolved,
        )
        .await?;
        let api_auth = resolved.auth;
        let request_url = match self.provider_info.model_catalog_url.as_deref() {
            Some(catalog_url) => ModelsClient::<ReqwestTransport>::catalog_request_url(
                &api_provider,
                catalog_url,
                client_version,
            )
            .map_err(map_api_error)?,
            None => ModelsClient::<ReqwestTransport>::request_url(&api_provider, client_version),
        };
        let implicit_catalog = uses_implicit_provider_catalog(&self.provider_info);
        let provider_catalog = implicit_catalog || self.provider_info.model_catalog_url.is_some();
        let (models, etag) = {
            let transport = self
                .transport_builder
                .build(http_client_factory, request_url.clone())
                .await?;
            let client = ModelsClient::new(transport, api_provider, api_auth);
            let response = if implicit_catalog
                || (self.provider_info.model_catalog_url.is_some()
                    && !self.provider_info.is_openai())
            {
                match client
                    .list_models_raw(
                        request_url,
                        HeaderMap::new(),
                        /*response_body_limit_bytes*/ None,
                    )
                    .await
                {
                    Ok((body, etag)) => decode_provider_catalog(&body).map(|models| (models, etag)),
                    Err(error) => Err(error),
                }
            } else {
                client
                    .list_models(
                        request_url,
                        HeaderMap::new(),
                        /*response_body_limit_bytes*/ None,
                    )
                    .await
            };
            response.map_err(|mut error| {
                if provider_catalog
                    && let codex_api::ApiError::Transport(TransportError::Http {
                        url,
                        headers,
                        body,
                        ..
                    }) = &mut error
                {
                    // Provider diagnostics may echo URL credentials or other secrets.
                    *url = None;
                    *headers = None;
                    *body = None;
                }
                map_api_error(error)
            })
        }?;
        if provider_catalog {
            let mut slugs = HashSet::new();
            if models
                .iter()
                .any(|model| model.slug.trim().is_empty() || !slugs.insert(&model.slug))
            {
                return Err(CodexErr::InvalidRequest(
                    "model catalog must contain unique, non-empty model slugs".to_string(),
                ));
            }
        }
        Ok(ModelsEndpointResponse {
            models,
            etag,
            identity,
        })
    }
}

impl ModelsEndpointClient for OpenAiModelsEndpoint {
    fn for_originator(
        &self,
        originator: ModelCatalogOriginator,
    ) -> Option<Arc<dyn ModelsEndpointClient>> {
        let mut provider_info = self.provider_info.clone();
        let headers = provider_info.http_headers.get_or_insert_default();
        headers.retain(|name, _| !name.eq_ignore_ascii_case("originator"));
        headers.insert("originator".to_string(), originator.as_str().into());
        if let Some(headers) = &mut provider_info.env_http_headers {
            headers.retain(|name, _| !name.eq_ignore_ascii_case("originator"));
        }
        Some(Arc::new(Self {
            provider_info,
            auth_manager: self.auth_manager.clone(),
            gateway_auth_manager: self.gateway_auth_manager.clone(),
            runtime_auth: self.runtime_auth.clone(),
            transport_builder: Arc::clone(&self.transport_builder),
        }))
    }

    fn supports_provider_catalog(&self) -> bool {
        uses_implicit_provider_catalog(&self.provider_info)
            || (self.provider_info.gateway_oauth.is_none()
                && self.provider_info.model_catalog_url.is_some())
    }

    fn bundled_model_auth(&self) -> Option<AuthMode> {
        if !self.is_default_openai_route() {
            return None;
        }
        if self.has_provider_api_key() {
            return Some(AuthMode::ApiKey);
        }
        if !crate::provider_uses_first_party_auth_path(&self.provider_info) {
            return None;
        }
        self.auth_manager.as_deref()?.get_api_auth_mode()
    }

    fn supports_api_key_models(&self) -> bool {
        self.provider_info.model_catalog_url.is_some()
            || uses_implicit_provider_catalog(&self.provider_info)
            || (self.provider_info.is_openai() && self.provider_info.base_url.is_none())
    }

    fn has_provider_api_key(&self) -> bool {
        self.provider_info.env_key.is_some()
            || self.provider_info.experimental_bearer_token.is_some()
    }

    fn supports_gateway_catalog(&self) -> bool {
        supports_gateway_catalog(&self.provider_info)
    }

    fn uses_api_key_auth(&self, login: Option<AuthMode>) -> bool {
        self.has_provider_api_key()
            || (login == Some(AuthMode::ApiKey) && self.provider_info.requires_openai_auth)
    }

    fn identity(&self) -> Option<String> {
        let auth = self
            .auth_manager
            .as_ref()
            .and_then(|manager| manager.auth_cached());
        crate::models_identity::identity(&self.provider_info, auth.as_ref()).ok()
    }

    fn auth_requires_resolution(&self) -> bool {
        self.has_command_auth()
            || self
                .auth_manager
                .as_ref()
                .is_some_and(|auth| auth.needs_proactive_refresh())
    }

    fn has_command_auth(&self) -> bool {
        self.provider_info.has_command_auth()
    }

    fn uses_codex_backend(&self) -> ModelsEndpointFuture<'_, bool> {
        Box::pin(OpenAiModelsEndpoint::uses_codex_backend(self))
    }

    fn list_models<'a>(
        &'a self,
        client_version: &'a str,
        http_client_factory: HttpClientFactory,
    ) -> ModelsEndpointFuture<'a, CoreResult<ModelsEndpointResponse>> {
        Box::pin(OpenAiModelsEndpoint::list_models(
            self,
            client_version,
            http_client_factory,
        ))
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ProviderCatalog {
    Codex(ModelsResponse),
    OpenAi { data: Vec<ProviderCatalogModel> },
}

#[derive(Deserialize)]
struct ProviderCatalogModel {
    id: String,
}

fn decode_provider_catalog(body: &[u8]) -> Result<Vec<ModelInfo>, codex_api::ApiError> {
    let catalog = serde_json::from_slice::<ProviderCatalog>(body).map_err(|_| {
        codex_api::ApiError::Stream("failed to decode provider model catalog".into())
    })?;
    Ok(match catalog {
        ProviderCatalog::Codex(catalog) => catalog.models,
        ProviderCatalog::OpenAi { data } => data
            .into_iter()
            .map(|entry| ModelInfo {
                visibility: ModelVisibility::ListWithoutDefault,
                ..model_info_from_slug(&entry.id)
            })
            .collect(),
    })
}

type ModelsTransportFuture<'a> =
    Pin<Box<dyn Future<Output = std::io::Result<ReqwestTransport>> + Send + 'a>>;

/// Builds the concrete transport selected for one models request.
///
/// Implementations must honor the supplied request-time client factory and exact request URL.
trait ModelsTransportBuilder: fmt::Debug + Send + Sync {
    fn build(
        &self,
        http_client_factory: HttpClientFactory,
        request_url: String,
    ) -> ModelsTransportFuture<'_>;
}

#[derive(Debug)]
struct RouteAwareModelsTransportBuilder {
    redirect_policy: ClientRedirectPolicy,
}

impl ModelsTransportBuilder for RouteAwareModelsTransportBuilder {
    fn build(
        &self,
        http_client_factory: HttpClientFactory,
        request_url: String,
    ) -> ModelsTransportFuture<'_> {
        let redirect_policy = self.redirect_policy;
        Box::pin(async move {
            let client = create_client_for_route_async(
                http_client_factory,
                request_url,
                ClientRouteClass::Api,
                redirect_policy,
            )
            .await?;
            let client = match redirect_policy {
                ClientRedirectPolicy::Default => client,
                ClientRedirectPolicy::Reject => client.without_request_logging(),
            };
            Ok(ReqwestTransport::from_http_client(client))
        })
    }
}

#[cfg(test)]
#[path = "models_endpoint_timeout_tests.rs"]
mod timeout_tests;

#[cfg(test)]
#[path = "models_originator_tests.rs"]
mod originator_tests;

#[cfg(test)]
#[path = "models_endpoint_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "models_endpoint_runtime_auth_tests.rs"]
mod runtime_auth_tests;

#[cfg(test)]
#[path = "models_endpoint_refresh_tests.rs"]
mod refresh_tests;

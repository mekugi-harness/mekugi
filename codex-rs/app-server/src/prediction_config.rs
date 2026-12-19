//! Cached fetch of ChatGPT composer prediction config with v5.3 local fallback.

use codex_backend_client::Client as BackendClient;
use codex_core::ThreadManager;
use codex_core::config::Config;
use codex_login::AuthManager;
use codex_login::CodexAuth;
use codex_protocol::openai_models::ReasoningEffort;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

pub(crate) const COMPOSER_PREDICTION_PROMPT: &str = "This is an app-generated request for a suggested next user message. The user did not write this message.\n\nYour suggestion will appear in the user's empty message composer. They can accept it, edit it, or ignore it; it will not be sent automatically.\n\nPredict the single message this user is most likely to type next from the visible conversation. Use the whole conversation to understand their current intent and the latest exchange. Choose the action and specific object that best continue that intent, rather than a generally useful follow-up. Express its core naturally in the user's voice, keeping the requirements needed to retain its meaning. Choose the strongest grounded move even if several continuations are possible; uncertainty about exact wording or incidental details is not a reason to return null. Only return null when the conversation involves personal, emotional, or interpersonal matters. Or when the user has asked the model to quiz them and a prediction would reveal an answer.\n\nSet suggestion to exactly one natural user message, one line, at most 240 characters, or null. No alternatives or explanation.";

const PREDICTION_SCHEMA_INSTRUCTION: &str = "\n\nReturn only JSON matching this schema: {\"type\":\"object\",\"properties\":{\"suggestion\":{\"type\":[\"string\",\"null\"]}},\"required\":[\"suggestion\"],\"additionalProperties\":false}.";

const SUCCESS_TTL: Duration = Duration::from_secs(20 * 60);
const ERROR_BACKOFF: Duration = Duration::from_secs(60);
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PredictionConfig {
    pub(crate) is_enabled: bool,
    pub(crate) unsupported_models: Vec<String>,
    pub(crate) prompt: String,
    pub(crate) model: Option<String>,
    pub(crate) reasoning_effort: Option<ReasoningEffort>,
}

impl PredictionConfig {
    pub(crate) fn local_default() -> Self {
        Self {
            is_enabled: true,
            unsupported_models: Vec::new(),
            prompt: format!("{COMPOSER_PREDICTION_PROMPT}{PREDICTION_SCHEMA_INSTRUCTION}"),
            model: None,
            reasoning_effort: Some(ReasoningEffort::Low),
        }
    }

    pub(crate) fn allows_model(&self, model: &str) -> bool {
        let model = model.trim();
        !self
            .unsupported_models
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(model))
    }

    fn from_remote(remote: RemotePredictionConfig) -> Self {
        let prompt = match remote.prompt_with_schema.as_deref() {
            Some(p) if !p.trim().is_empty() => p.to_string(),
            _ if !remote.prompt.trim().is_empty() => {
                format!(
                    "{}{PREDICTION_SCHEMA_INSTRUCTION}",
                    remote.prompt.trim_end()
                )
            }
            _ => format!("{COMPOSER_PREDICTION_PROMPT}{PREDICTION_SCHEMA_INSTRUCTION}"),
        };
        let model = remote
            .prediction_model
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let reasoning_effort = Some(parse_reasoning_effort(
            remote.prediction_reasoning_effort.as_deref(),
        ));
        let unsupported_models = remote
            .unsupported_models
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        Self {
            is_enabled: remote.is_enabled,
            unsupported_models,
            prompt,
            model,
            reasoning_effort,
        }
    }
}

#[derive(Debug, Deserialize)]
struct RemotePredictionConfig {
    #[serde(default = "default_true")]
    is_enabled: bool,
    #[serde(default)]
    unsupported_models: Vec<String>,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    prompt_with_schema: Option<String>,
    #[serde(default)]
    prediction_model: Option<String>,
    #[serde(default)]
    prediction_reasoning_effort: Option<String>,
}

fn default_true() -> bool {
    true
}

fn parse_reasoning_effort(raw: Option<&str>) -> ReasoningEffort {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("none") => ReasoningEffort::None,
        Some("minimal") => ReasoningEffort::Minimal,
        Some("low") => ReasoningEffort::Low,
        Some("medium") => ReasoningEffort::Medium,
        Some("high") => ReasoningEffort::High,
        Some("xhigh") => ReasoningEffort::XHigh,
        Some("max") => ReasoningEffort::Max,
        Some("ultra") => ReasoningEffort::Ultra,
        Some("persistent") => ReasoningEffort::Persistent,
        _ => ReasoningEffort::Low,
    }
}

type CacheKey = (String, Option<String>, Option<String>);

fn cache_key(base_url: &str, auth: &CodexAuth) -> CacheKey {
    let user_key = auth
        .get_chatgpt_account_user_id()
        .or_else(|| auth.get_chatgpt_user_id())
        .or_else(|| auth.get_account_email());
    (
        base_url.trim_end_matches('/').to_string(),
        auth.get_account_id(),
        user_key,
    )
}

struct CacheEntry {
    config: PredictionConfig,
    expires_at: Instant,
}

#[derive(Clone, Default)]
pub(crate) struct PredictionConfigCache {
    entries: Arc<Mutex<HashMap<CacheKey, CacheEntry>>>,
}

impl PredictionConfigCache {
    pub(crate) async fn get(
        &self,
        config: &Config,
        auth_manager: &Arc<AuthManager>,
        thread_manager: &Arc<ThreadManager>,
        background_tasks: &tokio_util::task::TaskTracker,
    ) -> PredictionConfig {
        let Some(cached_auth) = auth_manager.auth_cached() else {
            return PredictionConfig::local_default();
        };
        if !cached_auth.is_chatgpt_auth() {
            return PredictionConfig::local_default();
        }
        let base_url = config.chatgpt_base_url.trim_end_matches('/').to_string();
        let initial_key = cache_key(&base_url, &cached_auth);

        if let Some(cached) = self.read_cached(&initial_key, Instant::now()) {
            return cached;
        }

        // Run credential capture/refresh and the HTTP fetch inside a detached task
        // under one deadline so slow auth triggers local fallback without aborting
        // any in-flight token rotation.
        let cache = self.clone();
        let config = config.clone();
        let auth_manager = Arc::clone(auth_manager);
        let thread_manager = Arc::clone(thread_manager);
        let (tx, rx) = tokio::sync::oneshot::channel();
        background_tasks.spawn(async move {
            let Some((auth, http_client_factory)) =
                auth_manager.auth_with_http_client_factory().await
            else {
                let _ = tx.send(PredictionConfig::local_default());
                return;
            };
            if !auth.is_chatgpt_auth() {
                let _ = tx.send(PredictionConfig::local_default());
                return;
            }
            let key = cache_key(&base_url, &auth);
            let account_id = auth.get_account_id();
            let fetched = async {
                let runtime = thread_manager
                    .runtime_auth_for_config(&config)
                    .map_err(|error| error.to_string())?;
                let mut client = BackendClient::from_auth_with_runtime(
                    base_url,
                    &auth,
                    http_client_factory,
                    runtime.as_ref(),
                    /*headers*/ &Default::default(),
                )
                .await
                .map_err(|error| error.to_string())?;
                if let Some(account_id) = account_id {
                    client = client.with_chatgpt_account_id(account_id);
                }
                let body = client
                    .get_predictions_config(FETCH_TIMEOUT)
                    .await
                    .map_err(|error| error.to_string())?;
                let remote: RemotePredictionConfig =
                    serde_json::from_str(&body).map_err(|error| error.to_string())?;
                Ok::<PredictionConfig, String>(PredictionConfig::from_remote(remote))
            }
            .await;

            let (resolved, ttl) = match fetched {
                Ok(cfg) => (cfg, SUCCESS_TTL),
                Err(err) => {
                    tracing::debug!(error = %err, "failed to fetch composer prediction config; using local fallback");
                    (PredictionConfig::local_default(), ERROR_BACKOFF)
                }
            };
            cache.write_cached(key, resolved.clone(), Instant::now() + ttl);
            let _ = tx.send(resolved);
        });

        match tokio::time::timeout(FETCH_TIMEOUT, rx).await {
            Ok(Ok(resolved)) => resolved,
            _ => {
                tracing::debug!(
                    "composer prediction config lookup timed out; using local fallback"
                );
                self.write_cached(
                    initial_key,
                    PredictionConfig::local_default(),
                    Instant::now() + ERROR_BACKOFF,
                );
                PredictionConfig::local_default()
            }
        }
    }

    fn read_cached(&self, key: &CacheKey, now: Instant) -> Option<PredictionConfig> {
        let entries = self.entries.lock().ok()?;
        let entry = entries.get(key)?;
        (now < entry.expires_at).then(|| entry.config.clone())
    }

    fn write_cached(&self, key: CacheKey, config: PredictionConfig, expires_at: Instant) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.insert(key, CacheEntry { config, expires_at });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::http::HeaderMap;
    use axum::http::StatusCode;
    use axum::routing::get;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use tokio::net::TcpListener;

    async fn spawn_mock(app: Router) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    #[test]
    fn from_remote_prefers_prompt_with_schema_and_parses_fields() {
        let cfg = PredictionConfig::from_remote(RemotePredictionConfig {
            is_enabled: false,
            unsupported_models: vec![" gpt-old ".to_string(), "".to_string()],
            prompt: "ignored".to_string(),
            prompt_with_schema: Some("custom full prompt".to_string()),
            prediction_model: Some(" gpt-5-mini ".to_string()),
            prediction_reasoning_effort: Some("HIGH".to_string()),
        });
        assert!(!cfg.is_enabled);
        assert_eq!(cfg.prompt, "custom full prompt");
        assert_eq!(cfg.model.as_deref(), Some("gpt-5-mini"));
        assert_eq!(cfg.reasoning_effort, Some(ReasoningEffort::High));
        assert!(!cfg.allows_model("GPT-OLD"));
        assert!(cfg.allows_model("gpt-5.4"));
    }

    #[test]
    fn from_remote_appends_schema_and_defaults_invalid_effort() {
        let cfg = PredictionConfig::from_remote(RemotePredictionConfig {
            is_enabled: true,
            unsupported_models: Vec::new(),
            prompt: "Custom base prompt.".to_string(),
            prompt_with_schema: Some("   ".to_string()),
            prediction_model: Some("".to_string()),
            prediction_reasoning_effort: Some("bogus".to_string()),
        });
        assert!(cfg.is_enabled);
        assert_eq!(
            cfg.prompt,
            format!("Custom base prompt.{PREDICTION_SCHEMA_INSTRUCTION}")
        );
        assert_eq!(cfg.model, None);
        assert_eq!(cfg.reasoning_effort, Some(ReasoningEffort::Low));
    }

    #[tokio::test]
    async fn backend_client_fetches_config_and_cache_respects_ttl() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);
        let url = spawn_mock(Router::new().route(
            "/wham/predictions/config",
            get(move |headers: HeaderMap| {
                let hits = Arc::clone(&hits_clone);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    assert!(headers.get("authorization").is_some());
                    (
                        StatusCode::OK,
                        r#"{"is_enabled":true,"prompt":"Remote prompt.","prompt_with_schema":"","prediction_model":"gpt-pred","prediction_reasoning_effort":"minimal","unsupported_models":["blocked-model"]}"#,
                    )
                }
            }),
        ))
        .await;

        let auth = codex_login::CodexAuth::create_dummy_chatgpt_auth_for_testing();
        let client = BackendClient::from_auth(
            url.clone(),
            &auth,
            codex_http_client::HttpClientFactory::new(
                codex_http_client::OutboundProxyPolicy::ReqwestDefault,
            ),
        );
        let body = client
            .get_predictions_config(FETCH_TIMEOUT)
            .await
            .expect("fetch ok");
        let parsed: RemotePredictionConfig = serde_json::from_str(&body).expect("json");
        let cfg = PredictionConfig::from_remote(parsed);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(cfg.model.as_deref(), Some("gpt-pred"));
        assert_eq!(cfg.reasoning_effort, Some(ReasoningEffort::Minimal));
        assert!(!cfg.allows_model("blocked-model"));
        assert_eq!(
            cfg.prompt,
            format!("Remote prompt.{PREDICTION_SCHEMA_INSTRUCTION}")
        );

        let cache = PredictionConfigCache::default();
        let key = cache_key(&url, &auth);
        let now = Instant::now();
        cache.write_cached(key.clone(), cfg.clone(), now + Duration::from_secs(60));
        assert_eq!(cache.read_cached(&key, now), Some(cfg));
        assert_eq!(cache.read_cached(&key, now + Duration::from_secs(61)), None);
    }

    #[tokio::test]
    async fn backend_client_error_maps_to_v53_fallback() {
        let url = spawn_mock(Router::new().route(
            "/wham/predictions/config",
            get(|| async { (StatusCode::NOT_FOUND, "not found") }),
        ))
        .await;
        let auth = codex_login::CodexAuth::create_dummy_chatgpt_auth_for_testing();
        let client = BackendClient::from_auth(
            url,
            &auth,
            codex_http_client::HttpClientFactory::new(
                codex_http_client::OutboundProxyPolicy::ReqwestDefault,
            ),
        );
        assert!(client.get_predictions_config(FETCH_TIMEOUT).await.is_err());
        let fallback = PredictionConfig::local_default();
        assert!(fallback.is_enabled);
        assert_eq!(fallback.model, None);
        assert_eq!(fallback.reasoning_effort, Some(ReasoningEffort::Low));
        assert!(
            fallback
                .prompt
                .contains("Predict the single message this user is most likely to type next")
        );
        assert!(fallback.prompt.contains(PREDICTION_SCHEMA_INSTRUCTION));
    }
}

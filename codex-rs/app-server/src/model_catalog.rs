//! Loads the model catalog for the current effective provider configuration.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use chrono::DateTime;
use chrono::Utc;
use codex_config::ConfigLayerStack;
use codex_core::ThreadManager;
use codex_core::config::Config;
use codex_features::Feature;
use codex_features::RuntimeAuthMode;
use codex_model_provider_info::ModelProviderInfo;
use codex_model_provider_info::OPENAI_PROVIDER_ID;
use codex_models_manager::ModelCatalogOriginator;
use codex_models_manager::ModelOrigin;
use codex_models_manager::cache::ModelsCache;
use codex_models_manager::cache::ModelsCacheEntry;
use codex_models_manager::cache::ModelsCacheError;
use codex_models_manager::cache::ModelsCacheFuture;
use codex_models_manager::manager::ModelCatalogSettings;
use codex_models_manager::manager::RefreshStrategy;
use codex_models_manager::manager::SharedModelsManager;
use codex_protocol::openai_models::ModelPreset;
use codex_protocol::openai_models::ModelsResponse;
use codex_utils_absolute_path::AbsolutePathBuf;
use tokio::sync::Mutex;

use crate::config_manager::ConfigManager;
use crate::config_manager::StartupConfig;

const TEMPORARY_CATALOG_TTL: Duration = Duration::from_secs(300);
const EMPTY_REFRESH_COOLDOWN: Duration = Duration::from_secs(60);
const MAX_TEMPORARY_CATALOGS: usize = 32;

/// In-memory cache for profiled/temporary model catalogs so repeated `model/list`
/// calls do not re-fetch remote `/models` endpoints or overwrite the default disk cache.
#[derive(Debug)]
struct MemoryModelsCache {
    ttl: Duration,
    entry: std::sync::Mutex<Option<ModelsCacheEntry>>,
}

impl MemoryModelsCache {
    fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entry: std::sync::Mutex::new(None),
        }
    }

    fn is_fresh(&self, entry: &ModelsCacheEntry) -> bool {
        if self.ttl.is_zero() || entry.fetched_at == DateTime::<Utc>::MIN_UTC {
            return false;
        }
        let Ok(ttl_duration) = chrono::Duration::from_std(self.ttl) else {
            return false;
        };
        Utc::now().signed_duration_since(entry.fetched_at) <= ttl_duration
    }
}

impl ModelsCache for MemoryModelsCache {
    fn for_originator(&self, _originator: ModelCatalogOriginator) -> Option<Arc<dyn ModelsCache>> {
        Some(Arc::new(Self::new(self.ttl)))
    }

    fn load<'a>(
        &'a self,
        client_version: &'a str,
    ) -> ModelsCacheFuture<'a, Result<Option<ModelsCacheEntry>, ModelsCacheError>> {
        let entry = self
            .entry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .filter(|entry| {
                entry.client_version.as_deref() == Some(client_version) && self.is_fresh(entry)
            });
        Box::pin(async move { Ok(entry) })
    }

    fn store<'a>(
        &'a self,
        entry: &'a ModelsCacheEntry,
    ) -> ModelsCacheFuture<'a, Result<(), ModelsCacheError>> {
        *self
            .entry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(entry.clone());
        Box::pin(async { Ok(()) })
    }

    fn refresh_ttl<'a>(
        &'a self,
        client_version: &'a str,
        identity: &'a str,
        etag: &'a str,
    ) -> ModelsCacheFuture<'a, Result<(), ModelsCacheError>> {
        let mut guard = self
            .entry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = guard.as_mut()
            && entry.client_version.as_deref() == Some(client_version)
            && entry.identity.as_deref() == Some(identity)
            && entry.etag.as_deref() == Some(etag)
        {
            entry.fetched_at = Utc::now();
        }
        Box::pin(async { Ok(()) })
    }
}

#[derive(Clone, PartialEq)]
struct TemporaryCatalogKey {
    model_provider_id: String,
    model_provider: ModelProviderInfo,
    resolved_env_key: Option<String>,
    resolved_env_headers: Vec<(String, Option<String>)>,
    model_catalog: Option<ModelsResponse>,
    api_key_model_discovery: bool,
    runtime_auth_mode: RuntimeAuthMode,
}

impl TemporaryCatalogKey {
    fn from_config(config: &Config) -> Self {
        let mut model_provider = config.model_provider.clone();
        // CallerEnvironment compares by Arc pointer identity; strip it from the key
        // and compare the resolved provider credential env values instead.
        let caller_env = model_provider.caller_environment.take();
        let resolved_env_key = model_provider.env_key.as_deref().and_then(|key| {
            codex_protocol::config_types::CallerEnvironment::lookup(caller_env.as_ref(), key)
        });
        let mut resolved_env_headers: Vec<(String, Option<String>)> = model_provider
            .env_http_headers
            .as_ref()
            .into_iter()
            .flatten()
            .map(|(header, env_var)| {
                (
                    header.clone(),
                    codex_protocol::config_types::CallerEnvironment::lookup(
                        caller_env.as_ref(),
                        env_var,
                    ),
                )
            })
            .collect();
        resolved_env_headers.sort_by(|a, b| a.0.cmp(&b.0));
        Self {
            model_provider_id: config.model_provider_id.clone(),
            model_provider,
            resolved_env_key,
            resolved_env_headers,
            model_catalog: config.model_catalog.clone(),
            api_key_model_discovery: config.features.enabled(Feature::ApiKeyModelDiscovery),
            runtime_auth_mode: config.runtime_auth_mode,
        }
    }
}

struct CachedTemporaryCatalog {
    key: TemporaryCatalogKey,
    models_manager: SharedModelsManager,
    empty_refresh_cooldown_until: Option<Instant>,
}

/// Refreshes catalog routing without changing the routes retained by existing threads.
pub(crate) struct ModelCatalog {
    config_manager: ConfigManager,
    thread_manager: Arc<ThreadManager>,
    startup_cwd: Option<PathBuf>,
    state: Mutex<CatalogState>,
    temporary_catalogs: Mutex<Vec<CachedTemporaryCatalog>>,
}

struct CatalogState {
    needs_reload: bool,
    config: Arc<Config>,
    models_manager: SharedModelsManager,
}

impl ModelCatalog {
    pub(crate) fn new(
        config_manager: ConfigManager,
        startup_cwd: Option<PathBuf>,
        config: Arc<Config>,
        thread_manager: Arc<ThreadManager>,
    ) -> Self {
        let models_manager = thread_manager.get_models_manager();
        Self {
            config_manager,
            thread_manager,
            startup_cwd,
            state: Mutex::new(CatalogState {
                needs_reload: false,
                config,
                models_manager,
            }),
            temporary_catalogs: Mutex::new(Vec::new()),
        }
    }

    /// Loads the same startup context used to reload the catalog after account setup.
    pub(crate) async fn load_startup_config_layers(&self) -> std::io::Result<ConfigLayerStack> {
        let cwd = self
            .startup_cwd
            .as_deref()
            .map(AbsolutePathBuf::from_absolute_path)
            .transpose()?;
        self.config_manager.load_config_layers(cwd).await
    }

    /// Reloads catalog configuration on the next read.
    pub(crate) async fn invalidate(&self) {
        self.state.lock().await.needs_reload = true;
        self.temporary_catalogs.lock().await.clear();
    }

    pub(crate) async fn invalidate_if_current_provider(&self, provider_id: &str) {
        {
            let mut state = self.state.lock().await;
            if state.config.model_provider_id == provider_id {
                state.needs_reload = true;
            }
        }
        self.temporary_catalogs
            .lock()
            .await
            .retain(|entry| entry.key.model_provider_id != provider_id);
    }

    /// Lists models for a profiled or non-default provider config using an in-memory cached
    /// temporary manager so repeated requests reuse fresh snapshots without touching disk cache.
    pub(crate) async fn list_models_for_temporary_config(
        &self,
        config: Arc<Config>,
    ) -> std::io::Result<Vec<ModelPreset>> {
        let key = TemporaryCatalogKey::from_config(&config);
        let (models_manager, in_cooldown) = {
            let mut cache = self.temporary_catalogs.lock().await;
            if let Some(pos) = cache.iter().position(|entry| entry.key == key) {
                let entry = cache.remove(pos);
                let in_cooldown = entry
                    .empty_refresh_cooldown_until
                    .is_some_and(|until| Instant::now() < until);
                let manager = Arc::clone(&entry.models_manager);
                cache.push(entry);
                (manager, in_cooldown)
            } else {
                let mut settings = ModelCatalogSettings::with_cache(Arc::new(
                    MemoryModelsCache::new(TEMPORARY_CATALOG_TTL),
                ));
                settings.api_key_model_discovery_default = key.api_key_model_discovery;
                let manager = self
                    .thread_manager
                    .temporary_models_manager_for_config(&config, &settings);
                if cache.len() >= MAX_TEMPORARY_CATALOGS {
                    cache.remove(0);
                }
                cache.push(CachedTemporaryCatalog {
                    key: key.clone(),
                    models_manager: Arc::clone(&manager),
                    empty_refresh_cooldown_until: None,
                });
                (manager, false)
            }
        };

        let refresh_strategy = if in_cooldown {
            RefreshStrategy::InMemory
        } else {
            RefreshStrategy::OnlineIfUncached
        };
        let presets = self
            .list_models_from_snapshot(config, models_manager, refresh_strategy)
            .await?;

        if refresh_strategy == RefreshStrategy::OnlineIfUncached {
            let cooldown = presets
                .is_empty()
                .then(|| Instant::now() + EMPTY_REFRESH_COOLDOWN);
            let mut cache = self.temporary_catalogs.lock().await;
            if let Some(entry) = cache.iter_mut().find(|entry| entry.key == key) {
                entry.empty_refresh_cooldown_until = cooldown;
            }
        }
        Ok(presets)
    }

    #[expect(
        clippy::await_holding_invalid_type,
        reason = "catalog reloads are serialized with account invalidation; model fetching holds no lock"
    )]
    pub(crate) async fn current(&self) -> std::io::Result<(Arc<Config>, SharedModelsManager)> {
        let mut state = self.state.lock().await;
        if state.needs_reload {
            // Keep the large config-loading future off callers' stacks.
            let config = Box::pin(
                self.config_manager
                    .load_startup_config(self.startup_cwd.clone()),
            )
            .await?;
            let StartupConfig {
                config,
                used_defaults,
            } = config;
            if config.model_provider_id != state.config.model_provider_id
                || config.model_provider != state.config.model_provider
                || config.model_catalog != state.config.model_catalog
                || config.features.enabled(Feature::RuntimeAgentInstances)
                    != state
                        .config
                        .features
                        .enabled(Feature::RuntimeAgentInstances)
                || config.runtime_auth_mode != state.config.runtime_auth_mode
            {
                state.models_manager = self.thread_manager.models_manager_for_config(&config);
            }
            self.thread_manager.set_api_key_model_discovery_enabled(
                config.features.enabled(Feature::ApiKeyModelDiscovery),
            );
            state.config = Arc::new(config);
            // Try again on the next access so a temporary fallback cannot pin the provider.
            state.needs_reload = used_defaults;
        }
        Ok((Arc::clone(&state.config), Arc::clone(&state.models_manager)))
    }

    pub(crate) async fn list_models(
        &self,
        refresh_strategy: RefreshStrategy,
    ) -> std::io::Result<Vec<ModelPreset>> {
        let (config, models_manager) = self.current().await?;
        let models = self
            .list_models_from_snapshot(
                Arc::clone(&config),
                Arc::clone(&models_manager),
                refresh_strategy,
            )
            .await?;
        // The periodic worker also refreshes retained Work catalogs. Picker RPCs use
        // list_models_from_snapshot directly and do not wait on other originators.
        if refresh_strategy == RefreshStrategy::Online {
            models_manager
                .refresh_originator_catalogs(config.http_client_factory())
                .await;
        }
        Ok(models)
    }

    pub(crate) async fn list_models_from_snapshot(
        &self,
        config: Arc<Config>,
        models_manager: SharedModelsManager,
        refresh_strategy: RefreshStrategy,
    ) -> std::io::Result<Vec<ModelPreset>> {
        // Keep the existing policy check even for a warm catalog. A policy
        // edit alone must not make the retained provider silently permissible.
        self.config_manager
            .check_thread_model_provider(&config)
            .await?;
        let catalog = models_manager
            .model_catalog_with_origins(refresh_strategy, config.http_client_factory())
            .await;
        // The first-party catalog supplies picker rows in display order. Bundled,
        // configured and third-party catalogs rely on the manager's priority order.
        let use_catalog_order = config.model_provider_id == OPENAI_PROVIDER_ID
            && (config.model_provider.supports_codex_backend_routes()
                || config.model_provider.model_catalog_url.is_some())
            && catalog
                .iter()
                .all(|entry| entry.origin == ModelOrigin::Provider);
        let positions = use_catalog_order.then(|| {
            catalog
                .iter()
                .enumerate()
                .map(|(index, entry)| (entry.slug.clone(), index))
                .collect::<HashMap<_, _>>()
        });
        let models = catalog
            .into_iter()
            .map(|entry| Arc::unwrap_or_clone(entry.model))
            .collect();
        let mut presets = models_manager.build_available_models(models);
        if let Some(positions) = positions {
            // The manager has filtered the models and marked the default using priority.
            presets.sort_by_key(|preset| positions[&preset.model]);
        }
        Ok(presets)
    }
}

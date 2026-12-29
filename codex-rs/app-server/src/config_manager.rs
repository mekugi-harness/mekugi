use codex_app_server_protocol::ModelProviderError;
use codex_app_server_protocol::ProfileSummary;
use codex_arg0::Arg0DispatchPaths;
use codex_config::CloudConfigBundleLoader;
use codex_config::ConfigLayerStack;
use codex_config::LoaderOverrides;
use codex_config::ProfileV2Name;
use codex_config::ThreadConfigLoader;
use codex_config::apply_default_gcp_auth;
use codex_config::loader::load_config_layers_state;
use codex_config::loader::load_managed_requirements_state;
use codex_core::GuardianPolicyLoader;
use codex_core::config::Config;
use codex_core::config::ConfigBuilder;
use codex_core::config::ConfigOverrides;
use codex_core::config::McpLaunchCwds;
use codex_exec_server::LOCAL_FS;
use codex_features::feature_for_key;
use codex_login::default_client::set_default_client_residency_requirement;
use codex_model_provider_info::GCP_PROVIDER_ID;
use codex_model_provider_info::OPENAI_PROVIDER_ID;
use codex_model_provider_info::built_in_model_providers;
use codex_model_provider_info::merge_configured_model_providers;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_json_to_toml::json_to_toml;
use futures::future::BoxFuture;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::RwLock;
use tokio_util::sync::CancellationToken;
use toml::Value as TomlValue;
use tracing::instrument;
use tracing::warn;

#[path = "application_network.rs"]
pub(crate) mod application_network;

/// Shared app-server entry point for loading effective Codex configuration.
#[derive(Clone)]
pub(crate) struct ConfigManager {
    codex_home: PathBuf,
    cli_overrides: Arc<RwLock<Vec<(String, TomlValue)>>>,
    runtime_feature_enablement: Arc<RwLock<BTreeMap<String, bool>>>,
    user_config_reload: Arc<Mutex<UserConfigReload>>,
    /// Serialize policy publication and its retry decision across config and account changes.
    pub(crate) guardian_refresh: Arc<tokio::sync::Semaphore>,
    loader_overrides: LoaderOverrides,
    strict_config: bool,
    cloud_config_bundle: Arc<RwLock<CloudConfigBundleLoader>>,
    arg0_paths: Arg0DispatchPaths,
    mcp_launch_cwds: Arc<McpLaunchCwds>,
    thread_config_loader: Arc<dyn ThreadConfigLoader>,
    network_policy: codex_http_client::NetworkPolicyController,
    local_network_policy: codex_http_client::NetworkPolicyController,
    network_policy_reload: Arc<tokio::sync::Semaphore>,
    network_policy_snapshot: Arc<RwLock<Option<Arc<ApplicationPolicySnapshot>>>>,
    /// Captured before config loading so a reload also revokes pending startups.
    mcp_ema_cancellation: Arc<Mutex<EmaCancellationRoots>>,
}

/// Progress of the latest user config reload on the global config queue.
#[derive(Default)]
pub(crate) struct UserConfigReload {
    /// Advance before a full reload so in-flight starts retain the previous generation.
    pub(crate) generation: u64,
    /// A cancelled reload must be retried even if all threads have already published.
    pub(crate) completed: bool,
    pub(crate) guardian_refresh_pending: bool,
}

#[derive(Default)]
struct EmaCancellationRoots {
    startup: CancellationToken,
    lifetime: CancellationToken,
}

/// Startup configuration, including whether loading had to fall back to defaults.
pub(crate) struct StartupConfig {
    pub(crate) config: Config,
    pub(crate) used_defaults: bool,
}

/// Cloud-backed configuration loaded after local auth authority initialization.
pub(crate) struct CloudStartupConfig {
    pub(crate) config: std::io::Result<Config>,
}

/// Configuration and policy must finish loading against the same account and cloud snapshot.
pub(crate) struct ApplicationPolicyLoad {
    cloud_config: CloudConfigBundleLoader,
    snapshot: Arc<ApplicationPolicySnapshot>,
}

#[derive(PartialEq, Eq)]
struct ApplicationPolicySnapshot {
    revision: codex_http_client::NetworkPolicyRevision,
    policy: codex_http_client::DestinationPolicy,
    cloud: Option<codex_config::CloudConfigBundle>,
}

impl ConfigManager {
    pub(crate) fn new(
        codex_home: PathBuf,
        cli_overrides: Vec<(String, TomlValue)>,
        loader_overrides: LoaderOverrides,
        strict_config: bool,
        cloud_config_bundle: CloudConfigBundleLoader,
        arg0_paths: Arg0DispatchPaths,
        thread_config_loader: Arc<dyn ThreadConfigLoader>,
    ) -> Self {
        let network_policy = codex_http_client::NetworkPolicyController::default();
        Self {
            codex_home,
            cli_overrides: Arc::new(RwLock::new(cli_overrides)),
            runtime_feature_enablement: Arc::new(RwLock::new(BTreeMap::new())),
            user_config_reload: Arc::default(),
            guardian_refresh: Arc::new(tokio::sync::Semaphore::new(/*permits*/ 1)),
            loader_overrides,
            strict_config,
            cloud_config_bundle: Arc::new(RwLock::new(cloud_config_bundle)),
            arg0_paths,
            mcp_launch_cwds: Arc::default(),
            thread_config_loader,
            network_policy,
            local_network_policy: Default::default(),
            network_policy_reload: Arc::new(tokio::sync::Semaphore::new(/*permits*/ 1)),
            network_policy_snapshot: Arc::default(),
            mcp_ema_cancellation: Arc::default(),
        }
    }

    pub(crate) fn with_mcp_launch_cwds(mut self, cwds: McpLaunchCwds) -> Self {
        self.mcp_launch_cwds = Arc::new(cwds);
        self
    }

    pub(crate) fn codex_home(&self) -> &Path {
        self.codex_home.as_path()
    }

    /// Explicit account, policy-owner, and enterprise-login changes revoke cached access.
    pub(crate) fn revoke_mcp_ema(&self) {
        let mut current = self
            .mcp_ema_cancellation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        current.startup.cancel();
        current.lifetime.cancel();
        *current = EmaCancellationRoots::default();
    }

    /// Published threads are validated individually by the existing refresh loop.
    pub(crate) fn revoke_mcp_ema_startups(&self) {
        let mut current = self
            .mcp_ema_cancellation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        current.startup.cancel();
        current.startup = CancellationToken::new();
    }

    fn capture_mcp_ema_cancellation(&self) -> codex_config::McpEmaCancellation {
        let current = self
            .mcp_ema_cancellation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        codex_config::McpEmaCancellation::pending(current.startup.clone(), current.lifetime.clone())
    }

    pub(crate) fn with_embedded_network_policy(
        mut self,
        policy: crate::in_process::EmbeddedNetworkPolicy,
    ) -> Self {
        self.network_policy = policy.effective;
        self.local_network_policy = policy.local;
        self
    }

    pub(crate) fn user_config_path(&self) -> std::io::Result<AbsolutePathBuf> {
        self.loader_overrides.user_config_path(self.codex_home())
    }

    pub(crate) fn loader_overrides(&self) -> &LoaderOverrides {
        &self.loader_overrides
    }

    #[instrument(level = "trace", skip_all)]
    async fn read_profile(
        codex_home: &Path,
        profile: &ProfileV2Name,
    ) -> std::io::Result<toml::Table> {
        use std::io::{Error, ErrorKind};
        let invalid = |message| Error::new(ErrorKind::InvalidInput, message);
        let path = codex_core::config::resolve_profile_v2_config_path(codex_home, profile);
        if !tokio::fs::metadata(&path)
            .await
            .is_ok_and(|meta| meta.is_file())
        {
            return Err(invalid("cannot read regular Codex profile file"));
        }
        let text = tokio::fs::read_to_string(path)
            .await
            .map_err(|_| invalid("cannot read Codex profile file"))?;
        let values: toml::Table = text
            .parse()
            .map_err(|_| invalid("invalid Codex profile TOML"))?;
        if values.keys().any(|key| key.contains('.')) {
            return Err(invalid(
                "Codex profile has an unrepresentable top-level dotted key",
            ));
        }
        Ok(values)
    }

    /// Admit a server-side $CODEX_HOME/<profile>.config.toml family for clients
    /// (such as WebUI) that do not supply a caller environment or home path.
    #[instrument(level = "trace", skip_all)]
    pub(crate) async fn admit_server_profile(
        &self,
        profile_name: &str,
        request: Option<&HashMap<String, serde_json::Value>>,
    ) -> std::io::Result<Arc<codex_core::config::ThreadFamily>> {
        let profile = profile_name.parse().map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid profile name")
        })?;
        let environment = std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        self.resolve_family(
            Some(self.codex_home().to_path_buf()),
            Some(profile),
            environment,
            /*require_custom_provider*/ false,
            request,
        )
        .await
    }

    /// Resolve a `$CODEX_HOME/<profile>.config.toml` defining `provider_id`,
    /// preferring an exact `<provider_id>.config.toml` match, then sorted profile names.
    #[instrument(level = "trace", skip_all)]
    async fn admit_server_profile_for_provider(
        &self,
        provider_id: &str,
        request: Option<&HashMap<String, serde_json::Value>>,
    ) -> std::io::Result<Option<Arc<codex_core::config::ThreadFamily>>> {
        if provider_id.parse::<ProfileV2Name>().is_ok()
            && let Ok(config) = Box::pin(self.load_profile_config(provider_id)).await
            && config.model_provider_id == provider_id
        {
            return self
                .admit_server_profile(provider_id, request)
                .await
                .map(Some);
        }

        let mut candidates = Vec::new();
        let mut entries = match tokio::fs::read_dir(self.codex_home()).await {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        while let Some(entry) = entries.next_entry().await? {
            let Some(profile) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_suffix(codex_core::config::CONFIG_PROFILE_V2_SUFFIX))
                .and_then(|stem| stem.parse::<ProfileV2Name>().ok())
            else {
                continue;
            };
            if profile.as_str() != provider_id {
                candidates.push(profile);
            }
        }
        candidates.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        for profile in candidates {
            let Ok(config) = Box::pin(self.load_profile_config(profile.as_str())).await else {
                warn!(%profile, "skipping invalid profile");
                continue;
            };
            if config.model_provider_id == provider_id {
                return self
                    .admit_server_profile(profile.as_str(), request)
                    .await
                    .map(Some);
            }
        }
        Ok(None)
    }

    /// Resolve the same profile for discovery and model listing without starting credentials.
    #[instrument(level = "trace", skip_all)]
    pub(crate) async fn load_profile_config(&self, profile: &str) -> std::io::Result<Config> {
        let family = self.admit_server_profile(profile, None).await?;
        self.load_with_overrides(
            None,
            ConfigOverrides {
                family: Some(family),
                ..Default::default()
            },
        )
        .await
    }

    /// Discover $CODEX_HOME/*.config.toml profiles and identify the default entry
    /// matching config.toml's effective provider (falling back to openai).
    #[instrument(level = "trace", skip_all)]
    pub(crate) async fn list_profiles(&self) -> std::io::Result<Vec<ProfileSummary>> {
        let base_config = self
            .load_startup_config(/*fallback_cwd*/ None)
            .await?
            .config;
        let base_provider_id = base_config.model_provider_id.as_str();
        let mut profile_names = Vec::new();
        let mut entries = tokio::fs::read_dir(self.codex_home()).await?;
        while let Some(entry) = entries.next_entry().await? {
            let Some(profile) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_suffix(codex_core::config::CONFIG_PROFILE_V2_SUFFIX))
                .and_then(|stem| stem.parse::<ProfileV2Name>().ok())
            else {
                continue;
            };
            profile_names.push(profile);
        }

        let mut items = Vec::with_capacity(profile_names.len());
        if !profile_names.is_empty() {
            let policy_load = self.refresh_application_network_policy().await?;
            let environment: HashMap<String, String> = std::env::vars_os()
                .filter_map(|(key, value)| {
                    Some((key.into_string().ok()?, value.into_string().ok()?))
                })
                .collect();
            let loaded = futures::future::join_all(profile_names.into_iter().map(|profile| {
                let environment = environment.clone();
                let policy_load = &policy_load;
                async move {
                    let result = async {
                        let family = self
                            .resolve_family(
                                Some(self.codex_home().to_path_buf()),
                                Some(profile.clone()),
                                environment,
                                /*require_custom_provider*/ false,
                                None,
                            )
                            .await?;
                        let cli_overrides = family.flags.clone();
                        self.load_with_validation_and_policy(
                            &cli_overrides,
                            None,
                            ConfigOverrides {
                                family: Some(family),
                                ..Default::default()
                            },
                            /*fallback_cwd*/ None,
                            policy_load,
                            |_, _, _| Ok(()),
                        )
                        .await
                    }
                    .await;
                    (profile, result)
                }
            }))
            .await;
            for (profile, result) in loaded {
                let Ok(config) = result else {
                    // Config errors can contain private TOML values.
                    warn!(%profile, "skipping invalid profile");
                    continue;
                };
                items.push(ProfileSummary {
                    id: Some(profile.to_string()),
                    provider_id: config.model_provider_id,
                    base_url: config.model_provider.base_url,
                    is_default: false,
                });
            }
        }

        items.sort_by(|a, b| a.id.cmp(&b.id));
        if let Some(default) = items
            .iter_mut()
            .filter(|item| item.provider_id == base_provider_id)
            .min_by_key(|item| item.id.as_deref() != Some(base_provider_id))
        {
            default.is_default = true;
        } else {
            items.insert(
                0,
                ProfileSummary {
                    id: None,
                    provider_id: base_provider_id.to_owned(),
                    base_url: base_config.model_provider.base_url.clone(),
                    is_default: true,
                },
            );
        }

        Ok(items)
    }

    /// Resolve private invocation inputs only for a new runtime, never on a live attach.
    #[instrument(level = "trace", skip_all)]
    pub(crate) async fn admit_family(
        &self,
        params: codex_app_server_protocol::ThreadFamilyParams,
        cwd: Option<&Path>,
        request: Option<&HashMap<String, serde_json::Value>>,
    ) -> std::io::Result<Arc<codex_core::config::ThreadFamily>> {
        use std::io::{Error, ErrorKind};
        let invalid = |message| Error::new(ErrorKind::InvalidInput, message);
        let cwd = cwd
            .filter(|cwd| cwd.is_absolute())
            .ok_or_else(|| invalid("family workspace must be an absolute directory"))?;
        if !tokio::fs::metadata(cwd).await?.is_dir() {
            return Err(invalid("family workspace is not a directory"));
        }
        if params
            .environment
            .iter()
            .any(|(key, value)| key.is_empty() || key.contains(['=', '\0']) || value.contains('\0'))
        {
            return Err(invalid("invalid family environment entry"));
        }
        let (home, profile) = Self::family_selector(&params, cwd)?;
        self.resolve_family(
            home,
            profile,
            params.environment,
            params.require_custom_provider,
            request,
        )
        .await
    }

    #[instrument(level = "trace", skip_all)]
    async fn resolve_family(
        &self,
        home: Option<PathBuf>,
        profile: Option<ProfileV2Name>,
        environment: HashMap<String, String>,
        require_custom_provider: bool,
        request: Option<&HashMap<String, serde_json::Value>>,
    ) -> std::io::Result<Arc<codex_core::config::ThreadFamily>> {
        let mut flags = if let Some(profile) = &profile {
            let caller_home = home.as_deref().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "family profile requires a caller home",
                )
            })?;
            Self::read_profile(caller_home, profile)
                .await?
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        flags.extend(self.current_cli_overrides());
        flags.extend(
            request
                .into_iter()
                .flatten()
                .map(|(key, value)| (key.clone(), json_to_toml(value.clone()))),
        );
        Ok(Arc::new(codex_core::config::ThreadFamily::new(
            codex_protocol::config_types::CallerEnvironment::new(environment),
            profile,
            home,
            flags,
            require_custom_provider,
        )))
    }

    pub(crate) fn check_family_selector(
        config: &Config,
        requested: &codex_app_server_protocol::ThreadFamilyParams,
    ) -> std::io::Result<()> {
        if requested.profile.is_none() {
            return Ok(());
        }
        let (home, profile) = Self::family_selector(requested, config.cwd.as_path())?;
        if config
            .family
            .as_ref()
            .is_some_and(|family| family.profile == profile && family.caller_home == home)
        {
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the supplied profile differs from the running configuration",
            ))
        }
    }

    fn family_selector(
        params: &codex_app_server_protocol::ThreadFamilyParams,
        cwd: &Path,
    ) -> std::io::Result<(Option<PathBuf>, Option<codex_config::ProfileV2Name>)> {
        let home = params
            .environment
            .get("CODEX_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                params
                    .environment
                    .get("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".codex"))
            })
            .map(|path| {
                AbsolutePathBuf::from_absolute_path(cwd.join(path))
                    .map(AbsolutePathBuf::into_path_buf)
            })
            .transpose()?;
        let profile = params
            .profile
            .as_deref()
            .map(str::parse)
            .transpose()
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "invalid family profile name",
                )
            })?;
        Ok((home, profile))
    }

    pub(crate) fn current_cli_overrides(&self) -> Vec<(String, TomlValue)> {
        self.cli_overrides
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    pub(crate) fn current_managed_config_loader(&self) -> CloudConfigBundleLoader {
        self.cloud_config_bundle
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    pub(crate) fn user_config_reload(&self) -> MutexGuard<'_, UserConfigReload> {
        self.user_config_reload
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn extend_runtime_feature_enablement<I>(&self, enablement: I) -> Result<bool, ()>
    where
        I: IntoIterator<Item = (String, bool)>,
    {
        let mut runtime_feature_enablement =
            self.runtime_feature_enablement.write().map_err(|_| ())?;
        let mut changed = false;
        for (name, enabled) in enablement {
            changed |= runtime_feature_enablement.insert(name, enabled) != Some(enabled);
        }
        Ok(changed)
    }

    pub(crate) async fn update_managed_config_loader(&self) {
        // Keep config-server settings and their refresh worker when only
        // ChatGPT/API-key credentials change.
        if self
            .current_managed_config_loader()
            .config_server()
            .is_some()
        {
            self.revoke_mcp_ema();
            return;
        }
        if let Ok(mut guard) = self.cloud_config_bundle.write() {
            guard.retire_ema_policy();
            *guard = CloudConfigBundleLoader::default();
        } else {
            warn!("failed to update cloud config bundle loader");
        }
        self.revoke_mcp_ema();
    }

    pub(crate) fn clear_chatgpt_config_loader(&self) {
        if let Ok(mut guard) = self.cloud_config_bundle.write() {
            if guard.config_server().is_none() {
                guard.retire_ema_policy();
                *guard = CloudConfigBundleLoader::default();
            }
        } else {
            warn!("failed to clear cloud config bundle loader");
        }
        self.revoke_mcp_ema();
    }

    pub(crate) async fn sync_default_client_residency_requirement(&self) {
        match self.load_latest_config(/*fallback_cwd*/ None).await {
            Ok(config) => {
                set_default_client_residency_requirement(config.enforce_residency.value());
            }
            Err(err) => warn!(
                error = %err,
                "failed to sync default client residency requirement after auth refresh"
            ),
        }
    }

    pub(crate) async fn load_latest_config(
        &self,
        fallback_cwd: Option<PathBuf>,
    ) -> std::io::Result<Config> {
        let Some(fallback_cwd) = fallback_cwd else {
            return self.load_non_project_config().await;
        };
        self.load_with_cli_overrides(
            &self.current_cli_overrides(),
            /*request_overrides*/ None,
            ConfigOverrides::default(),
            Some(fallback_cwd),
        )
        .await
    }

    /// Loads system, user, and runtime settings without discovering a project
    /// from the app-server process's working directory.
    pub(crate) async fn load_non_project_config(&self) -> std::io::Result<Config> {
        let generation = self.user_config_reload().generation;
        let mcp_ema_cancellation = self.capture_mcp_ema_cancellation();
        let policy_load = self.refresh_application_network_policy().await?;
        let mut config = ConfigBuilder::default()
            .codex_home(self.codex_home.clone())
            .cli_overrides(self.current_cli_overrides())
            .loader_overrides(self.loader_overrides.clone())
            .strict_config(self.strict_config)
            .fallback_cwd(Some(self.codex_home.clone()))
            .cloud_config_bundle(policy_load.cloud_config.clone())
            .thread_config_loader(Arc::clone(&self.thread_config_loader))
            .without_project_context()
            .build()
            .await?;
        self.check_application_policy_load(&policy_load)?;
        self.apply_network_policy(&mut config);
        self.apply_runtime_feature_enablement(&mut config);
        self.apply_process_settings(&mut config, generation);
        config.config_layer_stack = config
            .config_layer_stack
            .with_mcp_ema_cancellation(mcp_ema_cancellation);
        Ok(config)
    }

    pub(crate) async fn load_latest_config_with_session_layers(
        &self,
        session: &Config,
    ) -> std::io::Result<Config> {
        let cwd = session.cwd.as_path();
        let generation = self.user_config_reload().generation;
        let mcp_ema_cancellation = self.capture_mcp_ema_cancellation();
        let codex_home = AbsolutePathBuf::from_absolute_path(&self.codex_home)?;
        let layers = self
            .load_config_layers_for_cwd(AbsolutePathBuf::from_absolute_path(cwd)?)
            .await?;
        let mut config = Config::rebuild_for_family(
            &session.config_layer_stack,
            cwd.to_path_buf(),
            &layers,
            codex_home,
            session.family.clone(),
        )
        .await?;
        self.apply_network_policy(&mut config);
        self.apply_runtime_feature_enablement(&mut config);
        self.apply_process_settings(&mut config, generation);
        config.config_layer_stack = config
            .config_layer_stack
            .with_mcp_ema_cancellation(mcp_ema_cancellation);
        Ok(config)
    }

    /// Refreshes global settings and managed requirements using already fetched session layers.
    pub(crate) async fn load_retained_session_config(
        &self,
        session_layers: &ConfigLayerStack,
        cwd: &Path,
    ) -> std::io::Result<Config> {
        let generation = self.user_config_reload().generation;
        let mcp_ema_cancellation = self.capture_mcp_ema_cancellation();
        let mut manager = self.clone();
        manager.thread_config_loader = Arc::new(codex_config::NoopThreadConfigLoader);
        let refreshed_layers = manager
            .load_config_layers_for_cwd(AbsolutePathBuf::from_absolute_path(cwd)?)
            .await?;
        // Merge the retained provider definitions before resolving managed provider selection.
        let mut config = Config::rebuild_with_session_layers(
            session_layers,
            cwd.to_path_buf(),
            &refreshed_layers,
            AbsolutePathBuf::from_absolute_path(&self.codex_home)?,
        )
        .await?;
        self.apply_network_policy(&mut config);
        self.apply_runtime_feature_enablement(&mut config);
        self.apply_process_settings(&mut config, generation);
        config.config_layer_stack = config
            .config_layer_stack
            .with_mcp_ema_cancellation(mcp_ema_cancellation);
        Ok(config)
    }

    /// Checks the retained session route against current managed provider requirements.
    pub(crate) async fn check_thread_model_provider(
        &self,
        current: &Config,
    ) -> std::io::Result<()> {
        let policy_load = self.refresh_application_network_policy().await?;
        // Existing threads retain their session route; only managed
        // requirements can invalidate it.
        let requirements = load_managed_requirements_state(
            LOCAL_FS.as_ref(),
            &self.codex_home,
            codex_config::ConfigLoadOptions {
                loader_overrides: self.loader_overrides.clone(),
                strict_config: self.strict_config,
                cloud_config_bundle: policy_load.cloud_config.clone(),
            },
        )
        .await?;
        self.check_application_policy_load(&policy_load)?;
        let selection_changed = requirements
            .model_provider
            .as_ref()
            .is_some_and(|provider_id| provider_id != &current.model_provider_id);
        let required_provider = requirements
            .model_providers
            .as_ref()
            .and_then(|providers| providers.get(&current.model_provider_id))
            .cloned();
        let required_provider = match required_provider {
            Some(provider)
                if matches!(
                    current.model_provider_id.as_str(),
                    GCP_PROVIDER_ID | OPENAI_PROVIDER_ID
                ) =>
            {
                // Managed overrides must receive the same built-in defaults as startup config.
                // OpenAI's inference URL belongs to the retained session, not the catalog override.
                let mut provider = merge_configured_model_providers(
                    built_in_model_providers(current.model_provider.base_url.clone()),
                    HashMap::from([(current.model_provider_id.clone(), provider)]),
                )
                .map_err(|message| std::io::Error::new(std::io::ErrorKind::InvalidData, message))?
                .remove(&current.model_provider_id);
                if current.model_provider_id == GCP_PROVIDER_ID
                    && let Some(provider) = provider.as_mut()
                {
                    apply_default_gcp_auth(provider, &current.cwd);
                }
                provider
            }
            Some(provider) => Some(provider),
            None => None,
        };
        let definition_changed = required_provider.is_some_and(|mut provider| {
            // Managed policy compares provider definitions, not the caller's credentials.
            provider
                .caller_environment
                .clone_from(&current.model_provider.caller_environment);
            provider != current.model_provider
        });
        if selection_changed || definition_changed {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                ModelProviderError::ModelProviderPolicyConflict {
                    model_provider: current.model_provider_id.clone(),
                    required_model_provider: requirements
                        .model_provider
                        .unwrap_or_else(|| current.model_provider_id.clone()),
                },
            ));
        }
        Ok(())
    }

    /// Load local policy before auth, then fetch the account's cloud configuration.
    /// Callers choose their error/recovery policy before initializing any runtimes.
    pub(crate) async fn load_managed_startup_config(
        &self,
        cwd: Option<PathBuf>,
    ) -> std::io::Result<CloudStartupConfig> {
        let _ = self.load_startup_config(cwd.clone()).await?;
        self.update_managed_config_loader().await;
        let config = self.load_latest_config(cwd).await;
        Ok(CloudStartupConfig { config })
    }

    /// Installs local policy before cloud access; failed policy loads block traffic while
    /// non-strict startup remains available for configuration repair.
    pub(crate) async fn load_startup_config(
        &self,
        fallback_cwd: Option<PathBuf>,
    ) -> std::io::Result<StartupConfig> {
        match self.load_latest_config(fallback_cwd).await {
            Ok(config) => Ok(StartupConfig {
                config,
                used_defaults: false,
            }),
            Err(error)
                if self.strict_config
                    || crate::is_unsupported_untrusted_approval_policy_error(&error) =>
            {
                Err(error)
            }
            Err(error) => {
                warn!(%error, "configuration is unavailable; using default settings");
                Ok(StartupConfig {
                    config: self.load_default_config().await?,
                    used_defaults: true,
                })
            }
        }
    }

    pub(crate) async fn load_default_config(&self) -> std::io::Result<Config> {
        let generation = self.user_config_reload().generation;
        let mcp_ema_cancellation = self.capture_mcp_ema_cancellation();
        let mut loader_overrides = self.loader_overrides.clone();
        loader_overrides.ignore_user_config = true;
        loader_overrides.ignore_project_config = true;
        loader_overrides.ignore_managed_requirements |=
            self.refresh_local_network_policy().await.is_err();
        let mut config = ConfigBuilder::default()
            .codex_home(self.codex_home.clone())
            .cli_overrides(self.current_cli_overrides())
            .loader_overrides(loader_overrides)
            .fallback_cwd(Some(self.codex_home.clone()))
            .cloud_config_bundle(CloudConfigBundleLoader::default())
            .build()
            .await?;
        self.apply_network_policy(&mut config);
        self.apply_runtime_feature_enablement(&mut config);
        self.apply_process_settings(&mut config, generation);
        config.config_layer_stack = config
            .config_layer_stack
            .with_mcp_ema_cancellation(mcp_ema_cancellation);
        Ok(config)
    }

    pub(crate) async fn load_with_overrides(
        &self,
        request_overrides: Option<HashMap<String, serde_json::Value>>,
        typesafe_overrides: ConfigOverrides,
    ) -> std::io::Result<Config> {
        let cli_overrides = typesafe_overrides.family.as_ref().map_or_else(
            || self.current_cli_overrides(),
            |family| family.flags.clone(),
        );
        self.load_with_cli_overrides(
            &cli_overrides,
            request_overrides,
            typesafe_overrides,
            /*fallback_cwd*/ None,
        )
        .await
    }

    pub(crate) async fn load_for_cwd(
        &self,
        request_overrides: Option<HashMap<String, serde_json::Value>>,
        typesafe_overrides: ConfigOverrides,
        cwd: Option<PathBuf>,
    ) -> std::io::Result<Config> {
        let cli_overrides = typesafe_overrides.family.as_ref().map_or_else(
            || self.current_cli_overrides(),
            |family| family.flags.clone(),
        );
        self.load_with_cli_overrides(&cli_overrides, request_overrides, typesafe_overrides, cwd)
            .await
            .and_then(|config| {
                config.validate_windows_mxc_requirement()?;
                Ok(config)
            })
    }

    /// Validates saved and requested providers before resume overrides or policy can replace them.
    pub(crate) async fn load_for_resume(
        &self,
        saved_provider: Option<&str>,
        request_overrides: Option<HashMap<String, serde_json::Value>>,
        mut typesafe_overrides: ConfigOverrides,
        cwd: Option<PathBuf>,
    ) -> std::io::Result<Config> {
        let requested_provider = typesafe_overrides.model_provider.clone().or_else(|| {
            request_overrides
                .as_ref()
                .and_then(|values| values.get("model_provider"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        });
        let family_provider = typesafe_overrides
            .family
            .as_ref()
            .is_some_and(|family| family.overrides("model_provider"))
            || (typesafe_overrides.family.is_some() && requested_provider.is_some());
        let gemini = codex_model_provider_info::GEMINI_WEB_PROVIDER_ID;
        if saved_provider.is_some()
            && (saved_provider == Some(gemini) || requested_provider.as_deref() == Some(gemini))
            && (family_provider
                || requested_provider
                    .as_deref()
                    .is_some_and(|p| Some(p) != saved_provider))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Cannot change the provider on a Gemini Web conversation.",
            ));
        }
        // A newly admitted family can select a different route on cold resume.
        let saved_provider = saved_provider.filter(|_| !family_provider);
        if let Some(saved) = saved_provider {
            typesafe_overrides.model_provider = Some(saved.to_owned());
        }
        let validate = |config: &codex_config::config_toml::ConfigToml,
                        _overrides: &ConfigOverrides,
                        layers: &ConfigLayerStack| {
            let requested_provider = requested_provider
                .as_deref()
                .or(saved_provider)
                .or(config.model_provider.as_deref())
                .unwrap_or("openai");
            // Validate the saved route even when a client sends a provider override.
            for provider in [
                saved_provider.unwrap_or(requested_provider),
                requested_provider,
            ] {
                if let Some(required) = layers.required_model_provider()
                    && required != provider
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        ModelProviderError::ModelProviderPolicyConflict {
                            model_provider: provider.to_owned(),
                            required_model_provider: required.to_owned(),
                        },
                    ));
                }
                if !config.model_providers.contains_key(provider)
                    && !built_in_model_providers(config.openai_base_url.clone())
                        .contains_key(provider)
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        ModelProviderError::ModelProviderNotConfigured {
                            model_provider: provider.to_owned(),
                        },
                    ));
                }
            }
            if let Some(saved) = saved_provider
                && saved != requested_provider
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "Cannot change this thread's model provider from `{saved}` to `{requested_provider}` on resume."
                    ),
                ));
            }
            Ok(())
        };
        let cli_overrides = typesafe_overrides.family.as_ref().map_or_else(
            || self.current_cli_overrides(),
            |family| family.flags.clone(),
        );
        let result = self
            .load_with_validation(
                &cli_overrides,
                request_overrides.clone(),
                typesafe_overrides.clone(),
                cwd.clone(),
                &validate,
            )
            .await;
        let result = match result {
            Err(err)
                if typesafe_overrides.family.is_none()
                    && let Some(saved) = saved_provider
                    && is_unconfigured_provider(&err, saved) =>
            {
                if let Some(family) = self
                    .admit_server_profile_for_provider(saved, request_overrides.as_ref())
                    .await?
                {
                    let cli_overrides = family.flags.clone();
                    typesafe_overrides.family = Some(family);
                    self.load_with_validation(
                        &cli_overrides,
                        request_overrides,
                        typesafe_overrides,
                        cwd,
                        &validate,
                    )
                    .await
                } else {
                    Err(err)
                }
            }
            other => other,
        };
        result.and_then(|config| {
            config.validate_windows_mxc_requirement()?;
            Ok(config)
        })
    }

    /// Reload sources using the task's session flags before materializing config.
    pub(crate) async fn load_permission_config_for_thread(
        &self,
        thread_config: &Config,
        cwd: AbsolutePathBuf,
        permission_profile: String,
    ) -> std::io::Result<Config> {
        let mut session_flags = TomlValue::Table(Default::default());
        for layer in thread_config.config_layer_stack.layers_low_to_high() {
            if matches!(layer.name, codex_config::ConfigLayerSource::SessionFlags) {
                codex_config::merge_toml_values(&mut session_flags, &layer.config);
            }
        }
        let overrides = session_flags
            .as_table()
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "session flags must be a table",
                )
            })?
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Vec<_>>();
        self.load_with_cli_overrides(
            &overrides,
            /*request_overrides*/ None,
            ConfigOverrides {
                family: thread_config.family.clone(),
                bypass_hook_trust: thread_config
                    .family
                    .as_ref()
                    .map(|_| thread_config.bypass_hook_trust),
                cwd: Some(cwd.to_path_buf()),
                default_permissions: Some(permission_profile),
                ..Default::default()
            },
            Some(cwd.to_path_buf()),
        )
        .await
        .and_then(|config| {
            config.validate_windows_mxc_requirement()?;
            Ok(config)
        })
    }

    #[instrument(level = "trace", skip_all)]
    pub(crate) async fn load_with_cli_overrides(
        &self,
        cli_overrides: &[(String, TomlValue)],
        request_overrides: Option<HashMap<String, serde_json::Value>>,
        typesafe_overrides: ConfigOverrides,
        fallback_cwd: Option<PathBuf>,
    ) -> std::io::Result<Config> {
        self.load_with_validation(
            cli_overrides,
            request_overrides,
            typesafe_overrides,
            fallback_cwd,
            |_, _, _| Ok(()),
        )
        .await
    }

    async fn load_with_validation(
        &self,
        cli_overrides: &[(String, TomlValue)],
        request_overrides: Option<HashMap<String, serde_json::Value>>,
        typesafe_overrides: ConfigOverrides,
        fallback_cwd: Option<PathBuf>,
        validate: impl FnOnce(
            &codex_config::config_toml::ConfigToml,
            &ConfigOverrides,
            &ConfigLayerStack,
        ) -> std::io::Result<()>,
    ) -> std::io::Result<Config> {
        let policy_load = self.refresh_application_network_policy().await?;
        self.load_with_validation_and_policy(
            cli_overrides,
            request_overrides,
            typesafe_overrides,
            fallback_cwd,
            &policy_load,
            validate,
        )
        .await
    }

    async fn load_with_validation_and_policy(
        &self,
        cli_overrides: &[(String, TomlValue)],
        request_overrides: Option<HashMap<String, serde_json::Value>>,
        mut typesafe_overrides: ConfigOverrides,
        fallback_cwd: Option<PathBuf>,
        policy_load: &ApplicationPolicyLoad,
        validate: impl FnOnce(
            &codex_config::config_toml::ConfigToml,
            &ConfigOverrides,
            &ConfigLayerStack,
        ) -> std::io::Result<()>,
    ) -> std::io::Result<Config> {
        let generation = self.user_config_reload().generation;
        let mcp_ema_cancellation = self.capture_mcp_ema_cancellation();
        let mut request_overrides = request_overrides.unwrap_or_default();
        if let Some(value) = request_overrides.remove("bypass_hook_trust") {
            typesafe_overrides.bypass_hook_trust = Some(value.as_bool().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "`bypass_hook_trust` override must be a boolean",
                )
            })?);
        }
        let mut merged_cli_overrides = if typesafe_overrides.family.is_some() {
            // This setting is request-only in stock Codex and cannot enter a TOML layer.
            let flags = cli_overrides.iter();
            if typesafe_overrides.bypass_hook_trust.is_none()
                && let Some((_, value)) = flags
                    .clone()
                    .rev()
                    .find(|(key, _)| key == "bypass_hook_trust")
            {
                typesafe_overrides.bypass_hook_trust = Some(value.as_bool().ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "bypass_hook_trust must be a boolean",
                    )
                })?);
            }
            flags
                .filter(|(key, _)| key != "bypass_hook_trust")
                .cloned()
                .collect::<Vec<_>>()
        } else {
            cli_overrides.to_vec()
        };
        merged_cli_overrides.extend(
            request_overrides
                .into_iter()
                .map(|(key, value)| (key, json_to_toml(value))),
        );
        let result = codex_core::config::ConfigBuilder::default()
            .codex_home(self.codex_home.clone())
            .cli_overrides(merged_cli_overrides)
            .loader_overrides(self.loader_overrides.clone())
            .strict_config(self.strict_config)
            .harness_overrides(typesafe_overrides)
            .fallback_cwd(fallback_cwd)
            .cloud_config_bundle(policy_load.cloud_config.clone())
            .thread_config_loader(Arc::clone(&self.thread_config_loader))
            .build_with_validation(validate)
            .await;
        let mut config = result?;
        self.check_application_policy_load(policy_load)?;
        self.apply_network_policy(&mut config);
        self.apply_runtime_feature_enablement(&mut config);
        self.apply_process_settings(&mut config, generation);
        config.config_layer_stack = config
            .config_layer_stack
            .with_mcp_ema_cancellation(mcp_ema_cancellation);
        Ok(config)
    }

    pub(crate) async fn load_config_layers_for_cwd(
        &self,
        cwd: AbsolutePathBuf,
    ) -> std::io::Result<ConfigLayerStack> {
        self.load_config_layers(Some(cwd)).await
    }

    pub(crate) async fn load_config_layers(
        &self,
        cwd: Option<AbsolutePathBuf>,
    ) -> std::io::Result<ConfigLayerStack> {
        let policy_load = self.refresh_application_network_policy().await?;
        let result = load_config_layers_state(
            LOCAL_FS.as_ref(),
            &self.codex_home,
            cwd,
            &self.current_cli_overrides(),
            codex_config::ConfigLoadOptions {
                loader_overrides: self.loader_overrides().clone(),
                strict_config: self.strict_config,
                cloud_config_bundle: policy_load.cloud_config.clone(),
            },
            self.thread_config_loader.as_ref(),
        )
        .await;
        let layers = result?;
        self.check_application_policy_load(&policy_load)?;
        Ok(layers)
    }

    pub(crate) fn apply_runtime_feature_enablement(&self, config: &mut Config) {
        apply_runtime_feature_enablement(config, &self.current_runtime_feature_enablement());
    }

    fn current_runtime_feature_enablement(&self) -> BTreeMap<String, bool> {
        self.runtime_feature_enablement
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    fn apply_network_policy(&self, config: &mut Config) {
        config.application_network_policy = self.network_policy.policy();
        config.application_auth_route_config = Some(
            codex_login::AuthRouteConfig::from_http_client_factory(
                config
                    .http_client_factory()
                    .with_network_policy(self.network_policy.policy()),
            )
            .with_local_bootstrap_factory(
                config
                    .http_client_factory()
                    .with_network_policy(self.local_network_policy.policy()),
            ),
        );
    }

    fn apply_process_settings(&self, config: &mut Config, generation: u64) {
        config.config_layer_stack.user_config_generation = generation;
        config.codex_self_exe = self.arg0_paths.codex_self_exe.clone();
        config.mcp_launch_cwds = Arc::clone(&self.mcp_launch_cwds);
    }

    #[cfg(test)]
    pub(crate) fn new_for_tests(
        codex_home: PathBuf,
        cli_overrides: Vec<(String, TomlValue)>,
        loader_overrides: LoaderOverrides,
        cloud_config_bundle: CloudConfigBundleLoader,
    ) -> Self {
        Self::new(
            codex_home,
            cli_overrides,
            loader_overrides,
            /*strict_config*/ false,
            cloud_config_bundle,
            Arg0DispatchPaths::default(),
            Arc::new(codex_config::NoopThreadConfigLoader),
        )
    }

    #[cfg(test)]
    pub(crate) fn without_managed_config_for_tests(codex_home: PathBuf) -> Self {
        Self::new_for_tests(
            codex_home,
            Vec::new(),
            LoaderOverrides::without_managed_config_for_tests(),
            CloudConfigBundleLoader::default(),
        )
    }
}

impl GuardianPolicyLoader for ConfigManager {
    fn load_guardian_policy_snapshot(
        &self,
        revision: u64,
    ) -> BoxFuture<'_, std::io::Result<codex_config::GuardianPolicySnapshot>> {
        Box::pin(async move {
            let policy_load = self.refresh_application_network_policy().await?;
            let snapshot = codex_config::loader::load_guardian_policy_snapshot(
                LOCAL_FS.as_ref(),
                &self.codex_home,
                &self.loader_overrides,
                &policy_load.cloud_config,
                revision,
            )
            .await?;
            self.check_application_policy_load(&policy_load)?;
            Ok(snapshot)
        })
    }
}

#[cfg(test)]
#[path = "application_network_tests.rs"]
mod application_network_tests;

#[cfg(test)]
#[path = "config_manager_provider_tests.rs"]
mod provider_tests;

pub(crate) fn protected_feature_keys(config_layer_stack: &ConfigLayerStack) -> BTreeSet<String> {
    let mut protected_features = config_layer_stack
        .effective_config()
        .get("features")
        .and_then(toml::Value::as_table)
        .map(|features| features.keys().cloned().collect::<BTreeSet<_>>())
        .unwrap_or_default();

    if let Some(feature_requirements) = config_layer_stack
        .requirements_toml()
        .feature_requirements
        .as_ref()
    {
        protected_features.extend(feature_requirements.entries.keys().cloned());
    }

    protected_features
}

pub(crate) fn apply_runtime_feature_enablement(
    config: &mut Config,
    runtime_feature_enablement: &BTreeMap<String, bool>,
) {
    config.runtime_feature_defaults = runtime_feature_enablement
        .iter()
        .filter_map(|(name, enabled)| feature_for_key(name).map(|feature| (feature, *enabled)))
        .collect();
    let protected_features = protected_feature_keys(&config.config_layer_stack);
    for (name, enabled) in runtime_feature_enablement {
        if protected_features.contains(name) {
            continue;
        }
        let Some(feature) = feature_for_key(name) else {
            continue;
        };
        if let Err(err) = config.features.set_enabled(feature, *enabled) {
            warn!(
                feature = name,
                error = %err,
                "failed to apply runtime feature enablement"
            );
        }
    }
}

fn is_unconfigured_provider(err: &std::io::Error, expected: &str) -> bool {
    err.kind() == std::io::ErrorKind::NotFound
        && err
            .get_ref()
            .and_then(|source| source.downcast_ref::<ModelProviderError>())
            .is_some_and(|provider_err| {
                matches!(
                    provider_err,
                    ModelProviderError::ModelProviderNotConfigured { model_provider }
                        if model_provider == expected
                )
            })
}

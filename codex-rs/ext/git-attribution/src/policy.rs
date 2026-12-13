use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use codex_backend_client::Client as BackendClient;
use codex_extension_api::ExtensionData;
use codex_features::RuntimeAuthMode;
use codex_http_client::HttpClientFactory;
use codex_login::AuthManager;
use codex_login::CodexAuth;
use codex_runtime_agent_instance::RuntimeAuthManager;
use tokio::time::timeout;
use tokio_util::task::AbortOnDropHandle;

#[derive(Clone, Copy, Debug)]
pub(super) struct GitAttributionPolicy {
    pub(super) auth_generation: u64,
    pub(super) enabled: bool,
    /// A timed-out fetch supplies a disabled policy until this deadline.
    pub(super) retry_at: Option<Instant>,
}

impl GitAttributionPolicy {
    pub(super) fn is_fresh(&self) -> bool {
        self.retry_at
            .is_none_or(|retry_at| retry_at > Instant::now())
    }
}

pub(super) fn cached_attribution_policy(
    thread_store: &ExtensionData,
    turn_store: &ExtensionData,
    auth_generation: u64,
) -> Option<GitAttributionPolicy> {
    [thread_store, turn_store].into_iter().find_map(|store| {
        store
            .get::<GitAttributionPolicy>()
            .filter(|policy| policy.auth_generation == auth_generation && policy.is_fresh())
            .map(|policy| *policy)
    })
}

#[cfg(not(test))]
pub(super) const POLICY_RESOLUTION_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(test)]
pub(super) const POLICY_RESOLUTION_TIMEOUT: Duration = Duration::from_millis(500);
const POLICY_RETRY_DELAY: Duration = Duration::from_secs(30);

// A cancellable task can read settings, but must never start a credential refresh.
pub(super) struct GitAttributionPrewarm {
    pub(super) auth_generation: u64,
    pub(super) task: AbortOnDropHandle<SettingsRead>,
}

pub(super) enum SettingsRead {
    Resolved(bool),
    Unauthorized,
    Unavailable,
    TimedOut,
}

pub(super) async fn read_settings(
    auth_manager: &AuthManager,
    generation: u64,
    (auth, captured_factory): (CodexAuth, HttpClientFactory),
    base_url: &str,
    http_client_factory: &HttpClientFactory,
    runtime_auth: Option<&(Arc<RuntimeAuthManager>, RuntimeAuthMode)>,
) -> SettingsRead {
    let Some(policy) = http_client_factory
        .network_policy()
        .clone()
        .with_account_binding(captured_factory.network_policy())
    else {
        return SettingsRead::Unavailable;
    };
    if auth_generation(auth_manager) != generation {
        return SettingsRead::Unavailable;
    }
    let Ok(client) = BackendClient::from_auth_with_runtime(
        base_url,
        &auth,
        http_client_factory.clone().with_network_policy(policy),
        runtime_auth,
        /*headers*/ &Default::default(),
    )
    .await
    else {
        return SettingsRead::Unavailable;
    };
    if auth_generation(auth_manager) != generation {
        return SettingsRead::Unavailable;
    }
    match client.get_user_settings().await {
        Ok(settings) => SettingsRead::Resolved(settings.commit_attribution_enabled),
        Err(err) if err.is_unauthorized() => SettingsRead::Unauthorized,
        Err(_) => SettingsRead::Unavailable,
    }
}

pub(super) async fn resolve_attribution_policy(
    auth_manager: &Arc<AuthManager>,
    base_url: &str,
    http_client_factory: &HttpClientFactory,
    runtime_auth: Option<&(Arc<RuntimeAuthManager>, RuntimeAuthMode)>,
    mut prewarm: Option<GitAttributionPrewarm>,
) -> Option<GitAttributionPolicy> {
    let initial_auth_generation = auth_generation(auth_manager);
    let timed_out = || GitAttributionPolicy {
        auth_generation: initial_auth_generation,
        enabled: false,
        retry_at: Some(Instant::now() + POLICY_RETRY_DELAY),
    };
    timeout(POLICY_RESOLUTION_TIMEOUT, async {
        let mut recovery_generation = initial_auth_generation;
        let mut auth_recovery = auth_manager.unauthorized_recovery();
        loop {
            let generation = auth_generation(auth_manager);
            if generation != recovery_generation {
                auth_recovery = auth_manager.unauthorized_recovery();
                recovery_generation = generation;
            }
            let settings = if let Some(prewarm) = prewarm.take()
                && prewarm.auth_generation == generation
                && let Ok(settings) = prewarm.task.await
            {
                settings
            } else {
                match auth_manager.auth_with_http_client_factory().await {
                    Some((auth, factory)) if auth.uses_codex_backend() => {
                        read_settings(
                            auth_manager,
                            generation,
                            (auth, factory),
                            base_url,
                            http_client_factory,
                            runtime_auth,
                        )
                        .await
                    }
                    _ => SettingsRead::Resolved(false),
                }
            };
            if auth_generation(auth_manager) != generation {
                continue;
            }
            match settings {
                SettingsRead::Resolved(enabled) => {
                    return Some(GitAttributionPolicy {
                        auth_generation: generation,
                        enabled,
                        retry_at: None,
                    });
                }
                SettingsRead::TimedOut => return Some(timed_out()),
                SettingsRead::Unauthorized if auth_recovery.has_next() => {
                    auth_recovery.next().await.ok()?;
                    recovery_generation = auth_generation(auth_manager);
                }
                SettingsRead::Unauthorized | SettingsRead::Unavailable => return None,
            }
        }
    })
    .await
    .unwrap_or_else(|_| Some(timed_out()))
}

pub(super) fn auth_generation(auth_manager: &AuthManager) -> u64 {
    *auth_manager.auth_change_receiver().borrow()
}

mod policy;
mod world_state;

use std::sync::Arc;

use codex_extension_api::ContextContributor;
use codex_extension_api::ExtensionData;
use codex_extension_api::ExtensionFuture;
use codex_extension_api::ExtensionRegistryBuilder;
use codex_extension_api::TurnAbortInput;
use codex_extension_api::TurnLifecycleContributor;
use codex_extension_api::TurnStartInput;
use codex_extension_api::TurnStartPhase;
use codex_extension_api::TurnStopInput;
use codex_extension_api::WorldStateContributionInput;
use codex_extension_api::WorldStateSectionContribution;
use codex_http_client::HttpClientFactory;
use codex_login::AuthManager;
use codex_login::CodexAuth;
use codex_model_provider::ProviderAuthContext;
use tokio_util::task::AbortOnDropHandle;

use crate::policy::GitAttributionPolicy;
use crate::policy::GitAttributionPrewarm;
use crate::policy::POLICY_RESOLUTION_TIMEOUT;
use crate::policy::SettingsRead;
use crate::policy::auth_generation;
use crate::policy::cached_attribution_policy;
use crate::policy::resolve_attribution_policy;
use crate::world_state::git_attribution_world_state_section;

/// Contributes model instructions for agent-created git commits and pull requests.
#[derive(Clone)]
struct GitAttributionExtension {
    auth_manager: Arc<AuthManager>,
    base_url: String,
    http_client_factory: HttpClientFactory,
}

impl GitAttributionExtension {
    fn thread_auth(&self, thread_store: &ExtensionData) -> ProviderAuthContext {
        thread_store
            .get::<ProviderAuthContext>()
            .as_deref()
            .cloned()
            .unwrap_or_else(|| ProviderAuthContext {
                credentials: Arc::clone(&self.auth_manager),
                runtime_auth: None,
            })
    }
}

impl ContextContributor for GitAttributionExtension {
    fn contribute_world_state<'a>(
        &'a self,
        input: WorldStateContributionInput<'a>,
    ) -> ExtensionFuture<'a, Vec<WorldStateSectionContribution>> {
        Box::pin(async move {
            let auth = self.thread_auth(input.thread_store);
            let auth_manager = &auth.credentials;
            let enabled = loop {
                let current_auth_generation = auth_generation(auth_manager.as_ref());
                if let Some(policy) = cached_attribution_policy(
                    input.thread_store,
                    input.turn_store,
                    current_auth_generation,
                ) {
                    if current_auth_generation == auth_generation(auth_manager.as_ref()) {
                        break policy.enabled;
                    }
                    continue;
                }

                let prewarm = input
                    .turn_store
                    .remove::<GitAttributionPrewarm>()
                    .and_then(Arc::into_inner);
                let policy = resolve_attribution_policy(
                    auth_manager,
                    &self.base_url,
                    &self.http_client_factory,
                    auth.runtime_auth.as_ref(),
                    prewarm,
                )
                .await;
                let Some(policy) = policy else {
                    input.turn_store.insert(GitAttributionPolicy {
                        auth_generation: current_auth_generation,
                        enabled: false,
                        retry_at: None,
                    });
                    break false;
                };

                let timed_out = policy.retry_at.is_some();
                if !timed_out
                    || (policy.auth_generation == current_auth_generation
                        && current_auth_generation == auth_generation(auth_manager.as_ref()))
                {
                    // Prefer newer auth entries and resolved policies across concurrent lookups.
                    input.thread_store.insert_if(policy, |cached| {
                        cached.is_none_or(|cached| {
                            cached.auth_generation < policy.auth_generation
                                || (cached.auth_generation == policy.auth_generation
                                    && (!timed_out || cached.retry_at.is_some()))
                        })
                    });
                }
                if timed_out || policy.auth_generation == auth_generation(auth_manager.as_ref()) {
                    break policy.enabled;
                }
            };
            vec![git_attribution_world_state_section(enabled)]
        })
    }
}

impl TurnLifecycleContributor for GitAttributionExtension {
    fn turn_start_phase(&self, _thread_store: &ExtensionData) -> TurnStartPhase {
        TurnStartPhase::RegularTaskStart
    }

    fn on_turn_start<'a>(&'a self, input: TurnStartInput<'a>) -> ExtensionFuture<'a, ()> {
        Box::pin(async move {
            let auth = self.thread_auth(input.thread_store);
            // Runtime selection can start registration or credential rotation that must
            // outlive cancellation. Leave that route entirely to on-demand resolution.
            if auth.runtime_auth.is_some() {
                return;
            }
            let generation = auth_generation(&auth.credentials);
            if cached_attribution_policy(input.thread_store, input.turn_store, generation).is_some()
            {
                return;
            }
            // Overlap real turn setup, never an idle thread. Cached auth avoids triggering
            // proactive recovery in a task that can be dropped on turn cancellation.
            let Some(cached) = auth
                .credentials
                .auth_cached()
                .filter(CodexAuth::uses_codex_backend)
            else {
                return;
            };
            let captured_factory = auth.credentials.http_client_factory();
            let extension = self.clone();
            let task = AbortOnDropHandle::new(tokio::spawn(async move {
                tokio::time::timeout(
                    POLICY_RESOLUTION_TIMEOUT,
                    policy::read_settings(
                        &auth.credentials,
                        generation,
                        (cached, captured_factory),
                        &extension.base_url,
                        &extension.http_client_factory,
                        /*runtime_auth*/ None,
                    ),
                )
                .await
                .unwrap_or(SettingsRead::TimedOut)
            }));
            input.turn_store.insert(GitAttributionPrewarm {
                auth_generation: generation,
                task,
            });
        })
    }

    fn on_turn_stop<'a>(&'a self, input: TurnStopInput<'a>) -> ExtensionFuture<'a, ()> {
        Box::pin(cancel_prefetch(input.turn_store))
    }

    fn on_turn_abort<'a>(&'a self, input: TurnAbortInput<'a>) -> ExtensionFuture<'a, ()> {
        Box::pin(cancel_prefetch(input.turn_store))
    }
}

async fn cancel_prefetch(store: &ExtensionData) {
    if let Some(prewarm) = store
        .remove::<GitAttributionPrewarm>()
        .and_then(Arc::into_inner)
    {
        prewarm.task.abort();
        let _ = prewarm.task.await;
    }
}

/// Installs the git-attribution contributors into the extension registry.
pub fn install<C: Sync>(
    registry: &mut ExtensionRegistryBuilder<C>,
    auth_manager: Arc<AuthManager>,
    base_url: String,
    http_client_factory: HttpClientFactory,
) {
    let extension = Arc::new(GitAttributionExtension {
        auth_manager,
        base_url,
        http_client_factory,
    });
    registry.turn_lifecycle_contributor(extension.clone());
    registry.prompt_contributor(extension);
}

#[cfg(test)]
#[path = "git_attribution_tests.rs"]
mod tests;

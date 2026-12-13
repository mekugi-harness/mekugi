use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use codex_extension_api::ExtensionData;
use codex_extension_api::ExtensionRegistryBuilder;
use codex_extension_api::TurnLifecycleContributor;
use codex_extension_api::TurnStartInput;
use codex_extension_api::TurnStartPhase;
use codex_extension_api::TurnStopInput;
use codex_http_client::HttpClientFactory;
use codex_http_client::OutboundProxyPolicy;
use codex_login::AuthManager;
use codex_login::CodexAuth;
use codex_login::ExternalAuth;
use codex_login::ExternalAuthFuture;
use codex_login::ExternalAuthRefreshContext;
use tokio::sync::Notify;
use wiremock::Mock;
use wiremock::MockServer;
use wiremock::ResponseTemplate;
use wiremock::matchers::method;
use wiremock::matchers::path;

use super::policy::resolve_attribution_policy;

async fn start_turn(
    extension: &dyn TurnLifecycleContributor,
    thread_store: &ExtensionData,
    turn_store: &ExtensionData,
) {
    extension
        .on_turn_start(TurnStartInput {
            turn_id: "turn",
            model: "test-model",
            reasoning_effort: None,
            token_usage_at_turn_start: None,
            session_store: thread_store,
            thread_store,
            turn_store,
        })
        .await;
}

#[tokio::test]
async fn world_state_honors_auth_generation_and_retry_deadline_across_turns() {
    use codex_extension_api::ContextContributor;
    use codex_extension_api::PreviousWorldStateSection;
    use codex_extension_api::WorldStateContributionInput;

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/backend-api/wham/settings/user"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"commit_attribution_enabled": true})),
        )
        .expect(3)
        .mount(&server)
        .await;
    let auth_manager = enterprise_auth_manager();
    let previous_generation = super::policy::auth_generation(&auth_manager);
    set_auth(&auth_manager, "workspace-456").await;
    let auth_generation = super::policy::auth_generation(&auth_manager);
    assert!(previous_generation < auth_generation);
    let extension = super::GitAttributionExtension {
        auth_manager,
        base_url: format!("{}/backend-api", server.uri()),
        http_client_factory: http_client_factory(),
    };
    let model_info = serde_json::from_value(serde_json::json!({
        "slug": "test-model",
        "display_name": "Test model",
        "supported_reasoning_levels": [],
        "shell_type": "shell_command",
        "visibility": "list",
        "supported_in_api": true,
        "priority": 0,
        "support_verbosity": false,
        "truncation_policy": {"mode": "bytes", "limit": 10000},
        "experimental_supported_tools": []
    }))
    .expect("model metadata should parse");
    let now = Instant::now();
    let future = now + Duration::from_secs(60);
    for (retry_at, generation, should_fetch) in [
        (Some(future), auth_generation, false),
        (Some(future), previous_generation, true),
        (Some(now), auth_generation, true),
        (None, previous_generation, true),
    ] {
        let thread_store = ExtensionData::new("thread");
        thread_store.insert(super::policy::GitAttributionPolicy {
            auth_generation: generation,
            enabled: false,
            retry_at,
        });
        for turn_id in ["first", "second"] {
            let turn_store = ExtensionData::new(turn_id);
            start_turn(&extension, &thread_store, &turn_store).await;
            assert_eq!(
                turn_store.get::<super::GitAttributionPrewarm>().is_some(),
                should_fetch && turn_id == "first"
            );
            let sections = extension
                .contribute_world_state(WorldStateContributionInput {
                    thread_id: Default::default(),
                    turn_id,
                    model_info: &model_info,
                    environments: &[],
                    extension_metrics: None,
                    session_store: &thread_store,
                    thread_store: &thread_store,
                    turn_store: &turn_store,
                    step_store: &turn_store,
                    previous_world_state: None,
                })
                .await;

            assert!(matches!(sections.as_slice(), [section] if section
                .render_diff(PreviousWorldStateSection::Absent)
                .1
                .is_some() == should_fetch));
        }
    }
    server.verify().await;
}

#[tokio::test]
async fn runtime_auth_remains_on_demand_without_starting_a_prefetch() {
    use codex_features::RuntimeAuthMode;
    use codex_model_provider::ProviderAuthContext;
    use codex_runtime_agent_instance::RuntimeAuthManager;
    use codex_runtime_agent_instance::RuntimeRegistrationMetadata;
    use codex_runtime_agent_instance::RuntimeRole;

    let server = MockServer::start().await;
    let credentials = enterprise_auth_manager();
    let extension = super::GitAttributionExtension {
        auth_manager: Arc::clone(&credentials),
        base_url: format!("{}/backend-api", server.uri()),
        http_client_factory: http_client_factory(),
    };
    let runtime = Arc::new(RuntimeAuthManager::for_chatgpt(
        Arc::clone(&credentials),
        "00000000-0000-0000-0000-000000000000".to_string(),
        extension.base_url.clone(),
        RuntimeRegistrationMetadata {
            harness: None,
            harness_version: None,
            role: RuntimeRole::Orchestrator,
        },
    ));
    for mode in [RuntimeAuthMode::DualHeader, RuntimeAuthMode::AssertionOnly] {
        let thread = ExtensionData::new("thread");
        let turn = ExtensionData::new("turn");
        thread.insert(ProviderAuthContext {
            credentials: Arc::clone(&credentials),
            runtime_auth: Some((Arc::clone(&runtime), mode)),
        });
        start_turn(&extension, &thread, &turn).await;
        assert!(turn.get::<super::GitAttributionPrewarm>().is_none());
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn turn_stop_cancels_the_in_flight_settings_prefetch() {
    let server = MockServer::start().await;
    let requested = Arc::new(Notify::new());
    Mock::given(method("GET"))
        .and(path("/backend-api/wham/settings/user"))
        .respond_with({
            let requested = Arc::clone(&requested);
            move |_: &wiremock::Request| {
                requested.notify_one();
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_secs(30))
                    .set_body_json(serde_json::json!({"commit_attribution_enabled": true}))
            }
        })
        .expect(1)
        .mount(&server)
        .await;
    let mut registry = ExtensionRegistryBuilder::<()>::new();
    super::install(
        &mut registry,
        enterprise_auth_manager(),
        format!("{}/backend-api", server.uri()),
        http_client_factory(),
    );
    let registry = registry.build();
    assert!(registry.thread_lifecycle_contributors().is_empty());
    let [extension] = registry.turn_lifecycle_contributors() else {
        panic!("one turn contributor expected");
    };
    let thread_store = ExtensionData::new("thread");
    let turn_store = ExtensionData::new("turn");
    assert_eq!(
        extension.turn_start_phase(&thread_store),
        TurnStartPhase::RegularTaskStart
    );
    start_turn(extension.as_ref(), &thread_store, &turn_store).await;
    tokio::time::timeout(Duration::from_secs(5), requested.notified())
        .await
        .expect("turn setup starts settings before world state is requested");
    let handle = turn_store
        .get::<super::GitAttributionPrewarm>()
        .expect("turn owns pending prefetch")
        .task
        .abort_handle();
    assert!(!handle.is_finished());
    extension
        .on_turn_stop(TurnStopInput {
            session_store: &thread_store,
            thread_store: &thread_store,
            turn_store: &turn_store,
        })
        .await;
    assert!(handle.is_finished());
    assert!(turn_store.get::<super::GitAttributionPrewarm>().is_none());
    server.verify().await;
}

fn enterprise_auth_manager() -> Arc<AuthManager> {
    AuthManager::from_auth_for_testing(enterprise_auth("workspace-123"))
}

fn http_client_factory() -> HttpClientFactory {
    HttpClientFactory::new(OutboundProxyPolicy::ReqwestDefault)
}

fn enterprise_auth(account_id: &str) -> CodexAuth {
    CodexAuth::from_external_chatgpt_tokens("e30.e30.c2ln", account_id, Some("enterprise"))
        .expect("fake ChatGPT auth should parse")
}

struct StaticExternalAuth(CodexAuth);

impl ExternalAuth for StaticExternalAuth {
    fn resolve(&self) -> ExternalAuthFuture<'_, CodexAuth> {
        Box::pin(async { Ok(self.0.clone()) })
    }

    fn refresh(&self, _context: ExternalAuthRefreshContext) -> ExternalAuthFuture<'_, CodexAuth> {
        self.resolve()
    }
}

async fn set_auth(auth_manager: &AuthManager, account_id: &str) {
    auth_manager
        .set_external_auth(Arc::new(StaticExternalAuth(enterprise_auth(account_id))))
        .await
        .expect("auth refresh should succeed");
}

#[tokio::test]
async fn policy_resolution_recovers_after_unauthorized() {
    let server = MockServer::start().await;
    let request_count = Arc::new(AtomicUsize::new(0));
    Mock::given(method("GET"))
        .and(path("/backend-api/wham/settings/user"))
        .respond_with({
            let request_count = request_count.clone();
            move |_request: &wiremock::Request| {
                if request_count.fetch_add(1, Ordering::SeqCst) == 0 {
                    ResponseTemplate::new(401)
                } else {
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({"commit_attribution_enabled": true}))
                }
            }
        })
        .expect(2)
        .mount(&server)
        .await;
    let auth_manager = enterprise_auth_manager();
    set_auth(auth_manager.as_ref(), "workspace-123").await;

    let policy = resolve_attribution_policy(
        &auth_manager,
        &format!("{}/backend-api", server.uri()),
        &http_client_factory(),
        /*runtime_auth*/ None,
        /*prewarm*/ None,
    )
    .await
    .expect("policy should resolve after auth recovery");

    assert!(policy.enabled);
    assert_eq!(request_count.load(Ordering::SeqCst), 2);
    server.verify().await;
}

#[tokio::test]
async fn policy_resolution_retries_after_auth_refresh() {
    let server = MockServer::start().await;
    let request_started = Arc::new(Notify::new());
    let request_count = Arc::new(AtomicUsize::new(0));
    Mock::given(method("GET"))
        .and(path("/backend-api/wham/settings/user"))
        .respond_with({
            let request_started = request_started.clone();
            let request_count = request_count.clone();
            move |_request: &wiremock::Request| match request_count.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    request_started.notify_one();
                    ResponseTemplate::new(200)
                        .set_delay(Duration::from_millis(100))
                        .set_body_json(serde_json::json!({
                            "commit_attribution_enabled": true,
                        }))
                }
                1 => ResponseTemplate::new(401),
                _ => ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "commit_attribution_enabled": true,
                })),
            }
        })
        .expect(3)
        .mount(&server)
        .await;
    let auth_manager = enterprise_auth_manager();
    let resolve = tokio::spawn({
        let auth_manager = auth_manager.clone();
        let base_url = format!("{}/backend-api", server.uri());
        async move {
            resolve_attribution_policy(
                &auth_manager,
                &base_url,
                &http_client_factory(),
                /*runtime_auth*/ None,
                /*prewarm*/ None,
            )
            .await
        }
    });

    tokio::time::timeout(Duration::from_secs(5), request_started.notified())
        .await
        .expect("first settings request should start");
    set_auth(auth_manager.as_ref(), "workspace-456").await;

    assert!(
        resolve
            .await
            .expect("policy task should complete")
            .expect("policy should resolve after refresh")
            .enabled
    );
    server.verify().await;
}

struct RotatingExternalAuth(AtomicUsize);

impl ExternalAuth for RotatingExternalAuth {
    fn resolve(&self) -> ExternalAuthFuture<'_, CodexAuth> {
        Box::pin(async {
            let generation = self.0.load(Ordering::SeqCst);
            CodexAuth::from_external_chatgpt_tokens(
                &format!("e30.e30.signature-{generation}"),
                "workspace-123",
                Some("enterprise"),
            )
        })
    }

    fn refresh(&self, _context: ExternalAuthRefreshContext) -> ExternalAuthFuture<'_, CodexAuth> {
        self.0.fetch_add(/*val*/ 1, Ordering::SeqCst);
        self.resolve()
    }
}

#[tokio::test]
async fn account_change_discards_the_in_flight_turn_read() {
    let server = MockServer::start().await;
    let requested = Arc::new(Notify::new());
    Mock::given(method("GET"))
        .and(path("/backend-api/wham/settings/user"))
        .and(wiremock::matchers::header(
            "chatgpt-account-id",
            "workspace-123",
        ))
        .respond_with({
            let requested = Arc::clone(&requested);
            move |_: &wiremock::Request| {
                requested.notify_one();
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"commit_attribution_enabled": false}))
            }
        })
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/backend-api/wham/settings/user"))
        .and(wiremock::matchers::header(
            "chatgpt-account-id",
            "workspace-456",
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"commit_attribution_enabled": true})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let extension = super::GitAttributionExtension {
        auth_manager: enterprise_auth_manager(),
        base_url: format!("{}/backend-api", server.uri()),
        http_client_factory: http_client_factory(),
    };
    let thread = ExtensionData::new("thread");
    let turn = ExtensionData::new("turn");
    start_turn(&extension, &thread, &turn).await;
    tokio::time::timeout(Duration::from_secs(5), requested.notified())
        .await
        .expect("first account's read started");
    set_auth(&extension.auth_manager, "workspace-456").await;
    let policy = resolve_attribution_policy(
        &extension.auth_manager,
        &extension.base_url,
        &extension.http_client_factory,
        /*runtime_auth*/ None,
        turn.remove::<super::GitAttributionPrewarm>()
            .and_then(Arc::into_inner),
    )
    .await
    .expect("read the new workspace setting");
    assert!(policy.enabled);
    server.verify().await;
}

#[tokio::test]
async fn unauthorized_prefetch_leaves_recovery_to_the_request() {
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    Mock::given(method("GET"))
        .and(path("/backend-api/wham/settings/user"))
        .respond_with({
            let calls = Arc::clone(&calls);
            move |_: &wiremock::Request| {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    ResponseTemplate::new(401)
                } else {
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({"commit_attribution_enabled": true}))
                }
            }
        })
        .expect(2)
        .mount(&server)
        .await;
    let source = Arc::new(RotatingExternalAuth(AtomicUsize::new(0)));
    let auth_manager = enterprise_auth_manager();
    auth_manager
        .set_external_auth(source.clone())
        .await
        .unwrap();
    let extension = super::GitAttributionExtension {
        auth_manager,
        base_url: format!("{}/backend-api", server.uri()),
        http_client_factory: http_client_factory(),
    };
    let thread_store = ExtensionData::new("thread");
    let turn_store = ExtensionData::new("turn");
    start_turn(&extension, &thread_store, &turn_store).await;
    let prewarm = turn_store
        .remove::<super::GitAttributionPrewarm>()
        .and_then(Arc::into_inner)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !prewarm.task.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("speculative GET completes without recovery");
    assert_eq!(source.0.load(Ordering::SeqCst), 0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let policy = resolve_attribution_policy(
        &extension.auth_manager,
        &extension.base_url,
        &extension.http_client_factory,
        /*runtime_auth*/ None,
        Some(prewarm),
    )
    .await
    .expect("the first request recovers from the observed 401");
    assert!(policy.enabled);
    assert_eq!(source.0.load(Ordering::SeqCst), 1);
    server.verify().await;
}

#[tokio::test]
async fn world_state_stops_after_rejected_refresh() {
    use codex_extension_api::ContextContributor;
    use codex_extension_api::PreviousWorldStateSection;
    use codex_extension_api::WorldStateContributionInput;

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/backend-api/wham/settings/user"))
        .respond_with(ResponseTemplate::new(401))
        .expect(2)
        .mount(&server)
        .await;
    let source = Arc::new(RotatingExternalAuth(AtomicUsize::new(/*v*/ 0)));
    let auth_manager = enterprise_auth_manager();
    auth_manager
        .set_external_auth(source.clone())
        .await
        .expect("external credentials should load");
    let extension = super::GitAttributionExtension {
        auth_manager,
        base_url: format!("{}/backend-api", server.uri()),
        http_client_factory: http_client_factory(),
    };
    let model_info = serde_json::from_value(serde_json::json!({
        "slug": "test-model",
        "display_name": "Test model",
        "supported_reasoning_levels": [],
        "shell_type": "shell_command",
        "visibility": "list",
        "supported_in_api": true,
        "priority": 0,
        "support_verbosity": false,
        "truncation_policy": {"mode": "bytes", "limit": 10000},
        "experimental_supported_tools": []
    }))
    .expect("model metadata should parse");
    let store = ExtensionData::new("test");
    let sections = tokio::time::timeout(
        Duration::from_secs(2),
        extension.contribute_world_state(WorldStateContributionInput {
            thread_id: Default::default(),
            turn_id: "turn",
            model_info: &model_info,
            environments: &[],
            extension_metrics: None,
            session_store: &store,
            thread_store: &store,
            turn_store: &store,
            step_store: &store,
            previous_world_state: None,
        }),
    )
    .await
    .expect("an optional settings failure must not keep refreshing credentials");
    assert_eq!(source.0.load(Ordering::SeqCst), 1);
    assert!(sections.iter().all(|section| {
        section
            .render_diff(PreviousWorldStateSection::Absent)
            .1
            .is_none()
    }));
    server.verify().await;
}

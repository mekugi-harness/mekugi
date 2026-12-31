//! Tests cloud cache isolation, refresh retries, and late completion.

use super::*;
use crate::catalog::SkillAuthority;
use crate::catalog::SkillCatalogEntry;
use crate::catalog::SkillPackageId;
use crate::catalog::SkillResourceId;
use crate::catalog::SkillSearchResult;
use crate::provider::SkillProvider;
use crate::provider::SkillProviderFuture;
use crate::provider::SkillReadContext;
use crate::provider::SkillSearchRequest;
use codex_mcp::McpRuntime;
use pretty_assertions::assert_eq;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Default)]
struct Provider {
    reads: AtomicUsize,
    lists: AtomicUsize,
    fail_list: AtomicBool,
    partial_list: AtomicBool,
    next_catalog: Mutex<Option<SkillCatalog>>,
    pause_read: AtomicBool,
    pause_list: AtomicBool,
    entered: Notify,
    resume: Notify,
}

impl SkillProvider for Provider {
    fn list<'a>(&'a self, _query: SkillListQuery<'a>) -> SkillProviderFuture<'a, SkillCatalog> {
        Box::pin(async move {
            self.lists.fetch_add(1, Ordering::SeqCst);
            let fail = self.fail_list.swap(false, Ordering::SeqCst);
            let catalog = self
                .next_catalog
                .lock()
                .expect("test provider catalog mutex should not be poisoned")
                .take();
            if self.pause_list.swap(false, Ordering::SeqCst) {
                self.entered.notify_one();
                self.resume.notified().await;
            }
            if fail {
                return Err(SkillProviderError::new("discovery failed"));
            }
            if let Some(catalog) = catalog {
                return Ok(catalog);
            }
            let is_partial = self.partial_list.swap(false, Ordering::SeqCst);
            Ok(SkillCatalog {
                is_partial,
                warnings: if is_partial {
                    Vec::new()
                } else {
                    vec!["account catalog".into()]
                },
                ..Default::default()
            })
        })
    }

    fn read<'a>(
        &'a self,
        request: SkillReadRequest<'a>,
    ) -> SkillProviderFuture<'a, SkillReadResult> {
        let revision = self.reads.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if self.pause_read.swap(false, Ordering::SeqCst) {
                self.entered.notify_one();
                self.resume.notified().await;
            }
            Ok(SkillReadResult {
                resource: request.resource,
                contents: format!("contents {revision}"),
            })
        })
    }

    fn search(&self, _request: SkillSearchRequest) -> SkillProviderFuture<'_, SkillSearchResult> {
        Box::pin(async { Ok(SkillSearchResult::default()) })
    }
}

fn state() -> SkillsThreadState {
    SkillsThreadState::new(
        SkillsExtensionConfig {
            include_instructions: true,
            catalog_deltas_enabled: false,
            omit_descriptions: false,
            max_context_tokens: None,
            bundled_skills_enabled: false,
            cloud_skill_enabled: true,
        },
        /*cloud_skills_available*/ true,
        /*extension_metrics*/ None,
    )
}

fn client() -> Arc<McpResourceClient> {
    Arc::new(McpResourceClient::new(Arc::new(McpRuntime::empty(
        /*prefix_mcp_tool_names*/ false,
    ))))
}

fn query(client: Option<Arc<McpResourceClient>>) -> SkillListQuery<'static> {
    SkillListQuery {
        turn_id: Some("turn".into()),
        executor_roots: Vec::new(),
        host_snapshot: None,
        include_host_skills: false,
        include_bundled_skills: false,
        include_cloud_skills: true,
        mcp_resources: client,
        executor_capability_discovery: None,
        executor_capability_discovery_v2: None,
    }
}

fn request(client: Option<Arc<McpResourceClient>>) -> SkillReadRequest<'static> {
    SkillReadRequest {
        authority: SkillAuthority::new(SkillSourceKind::Cloud, "codex_apps"),
        package: SkillPackageId("skill://demo".into()),
        resource: SkillResourceId::new("skill://demo/SKILL.md"),
        context: SkillReadContext::Cloud {
            mcp_resources: client,
        },
    }
}

#[tokio::test]
async fn late_read_cannot_return_or_populate_a_replaced_cache() {
    for replacement in [Some(client()), None] {
        let state = state();
        let provider = Arc::new(Provider::default());
        let providers = SkillProviders::new().with_cloud_provider(provider.clone());
        let original = Some(client());
        // None here exercises a refresh within the same auth generation.
        let replacement = replacement.or_else(|| original.clone());
        provider.pause_read.store(true, Ordering::SeqCst);
        let (late, ()) = tokio::join!(state.read_skill(&providers, request(original)), async {
            provider.entered.notified().await;
            state
                .refresh_cloud_catalog_for_step(&providers, query(replacement.clone()))
                .await
                .expect("cloud catalog refresh should succeed");
            provider.resume.notify_one();
        });
        assert!(late.is_err());
        assert_eq!(
            state
                .read_skill(&providers, request(replacement))
                .await
                .expect("cloud skill read should succeed")
                .contents,
            "contents 1"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn partial_or_warning_cloud_catalogs_retry_with_backoff_and_recover() {
    for (is_partial, warnings) in [
        (true, Vec::new()),
        (false, vec!["catalog diagnostic".to_string()]),
        (true, vec!["catalog diagnostic".to_string()]),
    ] {
        for original_client in [None, Some(client())] {
            let state = state();
            let provider = Arc::new(Provider::default());
            let providers = SkillProviders::new().with_cloud_provider(provider.clone());
            let retryable = SkillCatalog {
                entries: vec![SkillCatalogEntry::new(
                    SkillPackageId("skill://demo".into()),
                    SkillAuthority::new(SkillSourceKind::Cloud, "codex_apps"),
                    "demo",
                    "retryable catalog",
                    SkillResourceId::new("skill://demo/SKILL.md"),
                )],
                is_partial,
                warnings: warnings.clone(),
            };
            for (index, delay) in [5, 10, 20, 40, 80, 160, 300, 300].into_iter().enumerate() {
                *provider.next_catalog.lock().unwrap() = Some(retryable.clone());
                state
                    .refresh_cloud_catalog_for_step(&providers, query(original_client.clone()))
                    .await
                    .expect("partial or warning catalogs should remain usable");
                assert_eq!(state.available_cloud_catalog(), Some(retryable.clone()));
                assert_eq!(provider.lists.load(Ordering::SeqCst), index + 1);
                tokio::time::advance(Duration::from_secs(delay - 1)).await;
                state
                    .refresh_cloud_catalog_for_step(&providers, query(original_client.clone()))
                    .await
                    .expect("retry cooldown should suppress discovery");
                assert_eq!(provider.lists.load(Ordering::SeqCst), index + 1);
                tokio::time::advance(Duration::from_secs(1)).await;
            }
            let complete = SkillCatalog {
                is_partial: false,
                warnings: Vec::new(),
                ..retryable
            };
            *provider.next_catalog.lock().unwrap() = Some(complete.clone());
            state
                .refresh_cloud_catalog_for_step(&providers, query(original_client.clone()))
                .await
                .expect("retry should recover a complete catalog");
            assert_eq!(state.available_cloud_catalog(), Some(complete.clone()));
            assert!(state.catalog_state.lock().unwrap().cloud_retry.is_none());
            tokio::time::advance(Duration::from_secs(600)).await;
            state
                .refresh_cloud_catalog_for_step(&providers, query(original_client))
                .await
                .expect("clean catalogs should remain cached");
            assert_eq!(state.available_cloud_catalog(), Some(complete));
            assert_eq!(provider.lists.load(Ordering::SeqCst), 9);
        }
    }
}

#[tokio::test]
async fn cloud_refresh_replaces_catalogs_and_read_cache_for_every_accepted_result() {
    let catalog = |name: &str, is_partial| SkillCatalog {
        entries: vec![SkillCatalogEntry::new(
            SkillPackageId("skill://demo".into()),
            SkillAuthority::new(SkillSourceKind::Cloud, "codex_apps"),
            name,
            "test catalog",
            SkillResourceId::new("skill://demo/SKILL.md"),
        )],
        warnings: vec![format!("{name} catalog diagnostic")],
        is_partial,
    };
    for previous_partial in [false, true] {
        for incoming_partial in [false, true] {
            let state = state();
            let provider = Arc::new(Provider::default());
            let providers = SkillProviders::new().with_cloud_provider(provider.clone());
            let original_client = client();
            let previous = catalog("previous", previous_partial);
            *provider
                .next_catalog
                .lock()
                .expect("test provider catalog mutex should not be poisoned") =
                Some(previous.clone());
            state
                .refresh_cloud_catalog_for_step(&providers, query(Some(original_client.clone())))
                .await
                .expect("cloud catalog refresh should succeed");
            let generation = state
                .catalog_state
                .lock()
                .expect("catalog state mutex should not be poisoned")
                .cloud_generation
                .clone()
                .expect("initial refresh should publish a cloud generation");
            assert_eq!(
                state
                    .read_skill(&providers, request(Some(original_client.clone())))
                    .await
                    .expect("cloud skill read should succeed")
                    .contents,
                "contents 0"
            );

            let incoming = catalog("incoming", incoming_partial);
            *provider
                .next_catalog
                .lock()
                .expect("test provider catalog mutex should not be poisoned") =
                Some(incoming.clone());
            let current_client = original_client;
            state
                .refresh_cloud_catalog(&providers, query(Some(current_client.clone())))
                .await
                .expect("cloud catalog refresh should succeed");
            assert_eq!(generation.catalog, Some(previous));
            assert_eq!(state.available_cloud_catalog(), Some(incoming));
            assert!(!Arc::ptr_eq(
                &generation,
                state
                    .catalog_state
                    .lock()
                    .expect("catalog state mutex should not be poisoned")
                    .cloud_generation
                    .as_ref()
                    .expect("refresh should publish a cloud generation")
            ));
            assert_eq!(
                state
                    .read_skill(&providers, request(Some(current_client)))
                    .await
                    .expect("cloud skill read should succeed")
                    .contents,
                "contents 1",
            );
        }
    }
}

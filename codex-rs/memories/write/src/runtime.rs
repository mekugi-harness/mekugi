use crate::workspace::memory_storage_bytes;
use codex_core::CodexThread;
use codex_core::ModelClient;
use codex_core::NewThread;
use codex_core::Prompt;
use codex_core::ResponseEvent;
use codex_core::StartIfIdleSubmission;
use codex_core::StartThreadOptions;
use codex_core::ThreadManager;
use codex_core::TurnInputRequest;
use codex_core::TurnStartOptions;
use codex_core::config::Config;
use codex_core::content_items_to_text;
use codex_core::detached_memory_responses_metadata;
use codex_core::resolve_installation_id;
use codex_features::Feature;
use codex_model_provider::ModelProvider;
use codex_model_provider::ProviderAuthContext;
use codex_model_provider::SharedModelProvider;
use codex_protocol::MemoryVersion;
use codex_protocol::SessionId;
use codex_protocol::ThreadId;
use codex_protocol::config_types::ReasoningSummary;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::openai_models::ReasoningEffort;
use codex_protocol::protocol::InternalSessionSource;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::ThreadSource;
use codex_protocol::protocol::TokenUsage;
use codex_protocol::user_input::UserInput;
use codex_rollout_trace::InferenceTraceContext;
use codex_state::MemoryStore;
use futures::StreamExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub(crate) struct SpawnedConsolidationAgent {
    pub(crate) thread_id: ThreadId,
    pub(crate) thread: Arc<CodexThread>,
}

#[derive(Clone, Debug)]
pub(crate) struct StageOneRequestContext {
    pub(crate) model_info: ModelInfo,
    pub(crate) reasoning_effort: Option<ReasoningEffort>,
    pub(crate) reasoning_summary: ReasoningSummary,
    pub(crate) service_tier: Option<String>,
}

pub(crate) struct MemoryStartupContext {
    version: MemoryVersion,
    thread_id: ThreadId,
    thread: Arc<CodexThread>,
    pub(crate) thread_manager: Arc<ThreadManager>,
    provider: SharedModelProvider,
}

impl MemoryStartupContext {
    pub(crate) fn context_ids(&self) -> &codex_thread_context_ids::ThreadContextIds {
        self.thread.context_ids()
    }

    pub(crate) fn new(
        thread_manager: Arc<ThreadManager>,
        auth: Arc<ProviderAuthContext>,
        thread_id: ThreadId,
        thread: Arc<CodexThread>,
        config: &Config,
    ) -> Self {
        let provider = auth.model_provider(config.model_provider.clone());
        Self::new_with_provider(thread_manager, thread_id, thread, config, provider)
    }

    #[cfg(test)]
    pub(crate) fn new_for_testing(
        thread_manager: Arc<ThreadManager>,
        thread_id: ThreadId,
        thread: Arc<CodexThread>,
        config: &Config,
        provider: SharedModelProvider,
    ) -> Self {
        Self::new_with_provider(thread_manager, thread_id, thread, config, provider)
    }

    fn new_with_provider(
        thread_manager: Arc<ThreadManager>,
        thread_id: ThreadId,
        thread: Arc<CodexThread>,
        config: &Config,
        provider: SharedModelProvider,
    ) -> Self {
        Self {
            version: config.memories.version,
            thread_id,
            thread,
            thread_manager,
            provider,
        }
    }

    pub(crate) fn thread_id(&self) -> ThreadId {
        self.thread_id
    }

    pub(crate) async fn record_storage_size(&self, root: &Path) {
        if let Err(err) = memory_storage_bytes(root).await {
            tracing::warn!("failed measuring memory storage size: {err}");
        }
    }

    pub(crate) async fn memory_store(&self) -> Option<MemoryStore> {
        match self
            .thread
            .state_db()?
            .memories_for_version(self.version)
            .await
        {
            Ok(store) => Some(store),
            Err(err) => {
                tracing::warn!("failed opening memory store: {err}");
                None
            }
        }
    }

    pub(crate) fn provider(&self) -> &dyn ModelProvider {
        self.provider.as_ref()
    }

    pub(crate) async fn stage_one_request_context(
        &self,
        config: &Config,
        model_name: &str,
        reasoning_effort: ReasoningEffort,
    ) -> StageOneRequestContext {
        let config_snapshot = self.thread.config_snapshot().await;
        let model_info = self
            .thread
            .model_info(model_name, &config.to_models_manager_config())
            .await;
        let reasoning_summary = config
            .model_reasoning_summary
            .unwrap_or(model_info.default_reasoning_summary);

        StageOneRequestContext {
            model_info: Arc::unwrap_or_clone(model_info.model),
            reasoning_effort: Some(reasoning_effort),
            reasoning_summary,
            service_tier: config_snapshot.service_tier,
        }
    }

    pub(crate) async fn stream_stage_one_prompt(
        &self,
        config: &Config,
        prompt: Prompt,
        context: &StageOneRequestContext,
        mut git_probe: tokio::task::JoinSet<
            Option<(std::path::PathBuf, codex_git_utils::GitWorktreeStatus)>,
        >,
    ) -> anyhow::Result<(String, Option<TokenUsage>)> {
        let installation_id = resolve_installation_id(&config.codex_home).await?;
        let config_snapshot = self.thread.config_snapshot().await;
        let session_source = config_snapshot.session_source;
        let session_id = SessionId::from(self.thread_id);
        let session_id_string = session_id.to_string();
        let model_client = ModelClient::new(
            Arc::clone(&self.provider),
            self.thread_id,
            self.context_ids().clone(),
            session_source.clone(),
            config_snapshot.originator,
            config.model_verbosity,
            config.features.enabled(Feature::ContentItemKinds),
            config.features.enabled(Feature::ReasoningEffortOverride),
            config.features.enabled(Feature::EnableRequestCompression),
            config.features.enabled(Feature::RuntimeMetrics),
            /*beta_features_header*/ None,
            /*concurrent_reasoning_summaries_enabled*/ false,
            /*output_token_replay_enabled*/ false,
            /*attestation_provider*/ None,
            config.http_client_factory(),
            config.workspace_routing_context(),
            Vec::new(),
        );

        let mut client_session = model_client.new_session();
        let window_id = format!("{}:0", self.thread_id);
        let mut responses_metadata = detached_memory_responses_metadata(
            &self.thread_manager,
            installation_id,
            session_id_string,
            self.thread_id.to_string(),
            window_id,
            &session_source,
            &config.cwd,
            &config_snapshot.permission_profile,
            /*sandbox*/ None,
        )
        .await;
        if let Some(Ok(Some((root, observed)))) = git_probe.try_join_next() {
            responses_metadata.apply_memory_git_change_observation(&root, observed);
        }
        drop(git_probe);
        let mut stream = client_session
            .stream(
                &Arc::new(prompt),
                &context.model_info,
                context.reasoning_effort.clone(),
                context.reasoning_summary,
                context.service_tier.clone(),
                &responses_metadata,
                &InferenceTraceContext::disabled(),
            )
            .await?;

        let mut result = String::new();
        let mut token_usage = None;
        while let Some(message) = stream.next().await.transpose()? {
            match message {
                ResponseEvent::OutputTextDelta(delta) => result.push_str(&delta),
                ResponseEvent::OutputItemDone(item) => {
                    if result.is_empty()
                        && let codex_protocol::models::ResponseItem::Message { content, .. } = item
                        && let Some(text) = content_items_to_text(&content)
                    {
                        result.push_str(&text);
                    }
                }
                ResponseEvent::Completed {
                    token_usage: usage, ..
                } => {
                    token_usage = usage;
                    break;
                }
                _ => {}
            }
        }

        Ok((result, token_usage))
    }

    pub(crate) async fn spawn_consolidation_agent(
        &self,
        config: Config,
        prompt: Vec<UserInput>,
        workspace_lock: Arc<crate::MemoryWorkspaceLock>,
    ) -> anyhow::Result<SpawnedConsolidationAgent> {
        let NewThread {
            thread_id, thread, ..
        } = self
            .thread_manager
            .start_thread(StartThreadOptions {
                session_source: Some(SessionSource::Internal(
                    InternalSessionSource::MemoryConsolidation,
                )),
                thread_source: Some(ThreadSource::MemoryConsolidation),
                ..StartThreadOptions::new(config)
            })
            .await?;

        // Cancellation or a shutdown timeout must not release workspace ownership
        // while the agent can still write. The phase-2 handler keeps another owner
        // through the final baseline reset after this thread has terminated.
        let running_thread = Arc::clone(&thread);
        tokio::spawn(async move {
            running_thread.wait_until_terminated().await;
            drop(workspace_lock);
        });

        let agent = SpawnedConsolidationAgent { thread_id, thread };
        let submit_result = match agent
            .thread
            .start_turn_if_idle(
                TurnInputRequest::user_input(prompt).on_start(TurnStartOptions {
                    turn_trigger: Some("memory_consolidation".to_owned()),
                    ..Default::default()
                }),
            )
            .await
        {
            Ok(StartIfIdleSubmission::Started { .. }) => Ok(()),
            Ok(submission) => Err(anyhow::anyhow!(
                "memory consolidation input was not started: {submission:?}"
            )),
            Err(err) => Err(err.into()),
        };
        if let Err(err) = submit_result {
            if let Err(shutdown_err) = self.shutdown_consolidation_agent(agent).await {
                tracing::warn!(
                    "failed to shut down consolidation agent after submit error: {shutdown_err}"
                );
            }
            return Err(err);
        }

        Ok(agent)
    }

    pub(crate) async fn shutdown_consolidation_agent(
        &self,
        agent: SpawnedConsolidationAgent,
    ) -> anyhow::Result<()> {
        let SpawnedConsolidationAgent { thread_id, thread } = agent;
        tokio::time::timeout(Duration::from_secs(10), thread.shutdown_and_wait())
            .await
            .map_err(|_| {
                anyhow::anyhow!("memory consolidation agent {thread_id} shutdown timed out")
            })??;

        self.thread_manager.remove_thread(&thread_id).await;

        Ok(())
    }
}

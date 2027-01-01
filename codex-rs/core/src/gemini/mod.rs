//! Gemini Web adapts the native provider input and response stream. Session,
//! history, hooks, tool execution and all presentation stay with their owners.
mod adapter;
mod guidance;
mod stream;

use crate::config::Config;
use crate::session::session::Session;
use adapter::Worker;
use codex_app_server_protocol::RateLimitSnapshot;
use codex_app_server_protocol::RateLimitWindow;
use codex_config::config_toml::GeminiWebMode;
use codex_features::Feature;
use codex_history::InitialHistory;
use codex_models_manager::model_info::model_info_from_slug;
use codex_protocol::config_types::ApprovalsReviewer;
use codex_protocol::error::CodexErr;
use codex_protocol::error::Result;
use codex_protocol::gemini::GeminiAccounts;
use codex_protocol::openai_models::InputModality;
use codex_protocol::openai_models::ModelVisibility;
use codex_protocol::openai_models::ModelsResponse;
use codex_protocol::openai_models::ReasoningEffort;
use codex_protocol::openai_models::ReasoningEffortPreset;
use codex_protocol::openai_models::ToolMode;
use codex_state::ExternalBackend;
use codex_thread_store::LocalThreadStore;
use codex_thread_store::ThreadStore;
pub use guidance::DEVBOX_EXEC_MCP_DESCRIPTION;
pub use guidance::DEVBOX_MAX_YIELD_MS;
pub use guidance::DEVBOX_WAIT_MCP_DESCRIPTION;
pub use guidance::GEMINI_EXEC_GUIDANCE;
pub use guidance::render_first_request_guidance;
use serde::Deserialize;
use serde_json::json;
pub(crate) use stream::Transport;
pub(crate) use stream::Uploads;
pub(crate) use stream::Yielded;

pub fn capabilities(provider: &str) -> Option<codex_app_server_protocol::ThreadCapabilities> {
    (provider == codex_model_provider_info::GEMINI_WEB_PROVIDER_ID).then_some(
        codex_app_server_protocol::ThreadCapabilities {
            reset: true,
            rollback: false,
            revert: false,
            fork: false,
            side_thread: false,
        },
    )
}

#[derive(Deserialize)]
struct Catalog {
    gemini: GeminiAccounts,
    models: Vec<Model>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    mode: u32,
    display_name: String,
    description: String,
    is_default: bool,
}

#[tracing::instrument(skip_all)]
async fn catalog(config: &Config) -> Result<Catalog> {
    Worker::query(json!({
        "op": "catalog",
        "accountId": config.gemini_web.account_id,
    }))
    .await
}

/// Thread-scoped quota reads use the bound account, never a Codex login.
#[tracing::instrument(skip_all)]
pub async fn rate_limits(config: &Config) -> Result<RateLimitSnapshot> {
    let accounts = catalog(config).await?.gemini;
    let Some(account) = accounts
        .accounts
        .iter()
        .find(|row| Some(&row.id) == config.gemini_web.account_id.as_ref())
    else {
        return Ok(RateLimitSnapshot::default());
    };
    let window = |remaining: f64, minutes| RateLimitWindow {
        used_percent: (100.0 - remaining).round() as i32,
        window_duration_mins: Some(minutes),
        resets_at: None,
    };
    Ok(RateLimitSnapshot {
        primary: account.five_hour_remaining.map(|left| window(left, 5 * 60)),
        secondary: account
            .weekly_remaining
            .map(|left| window(left, 7 * 24 * 60)),
        ..Default::default()
    })
}

const GEMINI_AUTO_MODE: u32 = 6;

fn gemini_thinking_levels() -> Vec<ReasoningEffortPreset> {
    vec![
        ReasoningEffortPreset {
            effort: ReasoningEffort::Low,
            description: "Fast and efficient".to_string(),
        },
        ReasoningEffortPreset {
            effort: ReasoningEffort::Medium,
            description: "Balanced depth".to_string(),
        },
        ReasoningEffortPreset {
            effort: ReasoningEffort::High,
            description: "Extra thorough".to_string(),
        },
    ]
}

pub(super) fn clamp_chat_effort(effort: ReasoningEffort) -> ReasoningEffort {
    match effort {
        ReasoningEffort::None
        | ReasoningEffort::Minimal
        | ReasoningEffort::Low
        | ReasoningEffort::Custom(_) => ReasoningEffort::Low,
        ReasoningEffort::Medium => ReasoningEffort::Medium,
        ReasoningEffort::High
        | ReasoningEffort::XHigh
        | ReasoningEffort::Max
        | ReasoningEffort::Ultra
        | ReasoningEffort::Persistent => ReasoningEffort::High,
    }
}

/// Resolve the account and native static catalog together from Gemini's current bootstrap.
#[tracing::instrument(skip_all)]
pub async fn discover(config: &mut Config) -> Result<GeminiAccounts> {
    let include_thinking = config.gemini_web.mode == Some(GeminiWebMode::Chat);
    discover_with_thinking(config, include_thinking).await
}

#[tracing::instrument(skip_all)]
pub async fn discover_for_picker(config: &mut Config) -> Result<GeminiAccounts> {
    discover_with_thinking(config, true).await
}

async fn discover_with_thinking(
    config: &mut Config,
    include_thinking: bool,
) -> Result<GeminiAccounts> {
    let catalog = catalog(config).await?;
    config
        .gemini_web
        .account_id
        .clone_from(&catalog.gemini.selected_id);
    config.model_catalog = Some(ModelsResponse {
        models: catalog
            .models
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let mut model = model_info_from_slug(&row.mode.to_string());
                model.display_name = row.display_name;
                model.description = Some(row.description);
                model.visibility = ModelVisibility::List;
                model.priority = if row.is_default { 0 } else { index as i32 + 1 };
                model.input_modalities.push(InputModality::Audio);
                model.supports_reasoning_summary_parameter = false;
                if include_thinking && row.mode != GEMINI_AUTO_MODE {
                    model.supported_reasoning_levels = gemini_thinking_levels();
                    model.default_reasoning_level = Some(ReasoningEffort::Low);
                }
                model.max_context_window = Some(1_000_000);
                model.tool_mode = Some(ToolMode::CodeModeOnly);
                model.model_messages = None;
                model
            })
            .collect(),
    });
    Ok(catalog.gemini)
}

#[tracing::instrument(skip_all)]
pub(crate) async fn prepare(
    config: &mut Config,
    history: &InitialHistory,
    store: &dyn ThreadStore,
) -> Result<()> {
    if config.ephemeral || config.family.is_some() || matches!(history, InitialHistory::Forked(_)) {
        return Err(CodexErr::InvalidRequest(
            "Gemini Web requires a persistent native thread without a Codex profile or fork."
                .into(),
        ));
    }
    if let InitialHistory::Resumed(saved) = history {
        let db = store
            .as_any()
            .downcast_ref::<LocalThreadStore>()
            .ok_or_else(|| {
                CodexErr::InvalidRequest("Gemini Web requires local thread storage.".into())
            })?
            .state_db()
            .await
            .ok_or_else(|| CodexErr::Fatal("Gemini Web state database unavailable.".into()))?;
        if let Some(binding) = db
            .external_backend(saved.conversation_id)
            .await
            .map_err(state_error)?
        {
            config.gemini_web.account_id = Some(binding.account_id);
            config.gemini_web.workspace_context = Some(binding.workspace_context);
            config.gemini_web.mode = Some(GeminiWebMode::from_stored(&binding.mode));
        }
    }
    let accounts = discover(config).await?;
    if accounts.selected_id.is_none() {
        return Err(CodexErr::InvalidRequest(
            "Sync a Gemini account with Mekugi Devbox connected.".into(),
        ));
    }
    if let Some(model) = &config.model
        && !config
            .model_catalog
            .as_ref()
            .is_some_and(|catalog| catalog.models.iter().any(|row| row.slug == *model))
    {
        return Err(CodexErr::InvalidRequest(format!(
            "Gemini model {model} is unavailable on this account."
        )));
    }
    config.base_instructions = Some(String::new());
    config.base_instructions_provenance = None;
    config.include_permissions_instructions = false;
    config.service_tier = None;
    config.service_tier_choice = None;
    if config.gemini_web.mode == Some(GeminiWebMode::Chat) {
        let supports_thinking = config.model_catalog.as_ref().is_some_and(|catalog| {
            let selected = config
                .model
                .as_deref()
                .and_then(|slug| catalog.models.iter().find(|row| row.slug == slug))
                .or_else(|| catalog.models.iter().min_by_key(|row| row.priority));
            selected.is_some_and(|row| !row.supported_reasoning_levels.is_empty())
        });
        config.model_reasoning_effort = if supports_thinking {
            Some(
                config
                    .model_reasoning_effort
                    .clone()
                    .map(clamp_chat_effort)
                    .unwrap_or(ReasoningEffort::Low),
            )
        } else {
            None
        };
    } else {
        config.model_reasoning_effort = None;
    }
    config.model_verbosity = None;
    config.approvals_reviewer = ApprovalsReviewer::User;
    config.requested_approvals_reviewer = None;
    if config.gemini_web.workspace_context == Some(false) {
        config
            .features
            .disable(Feature::CodexHooks)
            .map_err(|e| CodexErr::InvalidRequest(e.to_string()))?;
        config.include_skill_instructions = false;
        config.include_environment_context = false;
        config.project_doc_max_bytes = 0;
    }
    Ok(())
}

fn state_error(err: anyhow::Error) -> CodexErr {
    CodexErr::Fatal(format!("Gemini Web state: {err}"))
}

/// Forget the whole remote cursor. Native reset already owns the replacement
/// history and the checkpointed selection of reload sources.
#[tracing::instrument(skip_all)]
pub(crate) async fn rollover(session: &Session) -> Result<()> {
    stream::clear_undelivered_notices(session);
    let Some(db) = session.state_db() else {
        return Ok(());
    };
    let id = session.thread_id;
    if let Some(binding) = db.external_backend(id).await.map_err(state_error)?
        && binding.cursor.is_some()
    {
        db.update_external_cursor(id, &binding, None)
            .await
            .map_err(state_error)?;
        delete_remote(binding).await;
    }
    Ok(())
}

#[tracing::instrument(skip_all)]
pub async fn delete_remote(binding: ExternalBackend) {
    if let Some(cursor) = binding.cursor
        && let Err(err) = Worker::query::<serde_json::Value>(json!({
            "op": "delete",
            "accountId": binding.account_id,
            "cursor": cursor
        }))
        .await
    {
        tracing::warn!("Gemini Web remote conversation cleanup failed: {err}");
    }
}

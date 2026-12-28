use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::Weak;
use std::time::Instant;

use codex_extension_api::ExtensionData;
use codex_extension_api::ExtensionFuture;
use codex_extension_api::TurnAbortInput;
use codex_extension_api::TurnErrorInput;
use codex_extension_api::TurnLifecycleContributor;
use codex_extension_api::TurnStartInput;
use codex_extension_api::TurnStopInput;
use codex_protocol::openai_models::ModelInfo;

pub(crate) fn sanitize_metric_tag_value(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | '/') {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

use crate::state::SkillsSessionState;

/// Attributes a successful host skill invocation to its turn's plugin latency metrics.
pub fn record_plugin_turn_usage(turn_store: &ExtensionData, plugin_id: Option<&str>) {
    if let Some(turn) = turn_store.get::<SkillTurnMetrics>() {
        turn.record_plugin(plugin_id);
    }
}

pub(crate) struct SkillTurnMetrics {
    pub(crate) turn_id: String,
    model_slug: String,
    pub(crate) reasoning_effort: String,
    started_at: Instant,
    usage: Mutex<Option<TurnUsage>>,
}

#[derive(Default)]
struct TurnUsage {
    plugins: HashSet<String>,
    failed: bool,
}

impl SkillTurnMetrics {
    pub(crate) fn record_plugin(&self, plugin_id: Option<&str>) {
        if let Some(usage) = self
            .usage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            usage
                .plugins
                .insert(plugin_id.unwrap_or("unattributed").to_string());
        }
    }

    fn finish(&self, session_store: &ExtensionData, status: &str) {
        let Some(usage) = self
            .usage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        else {
            return;
        };
        let Some(metrics) = session_store
            .get::<SkillsSessionState>()
            .and_then(|state| state.extension_metrics.clone())
        else {
            return;
        };
        let status = if status == "completed" && usage.failed {
            "error"
        } else {
            status
        };
        // Seconds keep multi-minute turns within the standard histogram buckets.
        // Round up so integer-second bucket boundaries classify fractional durations correctly.
        let duration_seconds = self.started_at.elapsed().as_secs_f64().ceil() as i64;
        for plugin_id in usage.plugins {
            let plugin_id = sanitize_metric_tag_value(&plugin_id);
            metrics.histogram(
                "codex.skill.turn.duration_seconds",
                duration_seconds,
                &[
                    ("plugin_id", plugin_id.as_str()),
                    ("model_slug", self.model_slug.as_str()),
                    ("reasoning_effort", self.reasoning_effort.as_str()),
                    ("status", status),
                ],
            );
        }
    }
}

#[derive(Default)]
pub(crate) struct ActiveSkillTurnMetrics(pub(crate) Mutex<Weak<SkillTurnMetrics>>);

pub(crate) struct SkillTelemetry;

impl TurnLifecycleContributor for SkillTelemetry {
    fn on_turn_start<'a>(&'a self, input: TurnStartInput<'a>) -> ExtensionFuture<'a, ()> {
        Box::pin(async move {
            let reasoning_effort = input
                .reasoning_effort
                .cloned()
                .or_else(|| {
                    input
                        .thread_store
                        .get::<ModelInfo>()
                        .and_then(|model| model.default_reasoning_level.clone())
                })
                .map(|effort| effort.to_string())
                .unwrap_or_else(|| "default".to_string());
            input.turn_store.insert(SkillTurnMetrics {
                turn_id: input.turn_id.to_string(),
                model_slug: sanitize_metric_tag_value(input.model),
                reasoning_effort,
                started_at: Instant::now(),
                usage: Mutex::new(Some(TurnUsage::default())),
            });
            if let Some(turn) = input.turn_store.get::<SkillTurnMetrics>() {
                *input
                    .thread_store
                    .get_or_init(ActiveSkillTurnMetrics::default)
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::downgrade(&turn);
            }
        })
    }

    fn on_turn_stop<'a>(&'a self, input: TurnStopInput<'a>) -> ExtensionFuture<'a, ()> {
        Box::pin(async move {
            if let Some(turn) = input.turn_store.get::<SkillTurnMetrics>() {
                turn.finish(input.session_store, "completed");
            }
        })
    }

    fn on_turn_abort<'a>(&'a self, input: TurnAbortInput<'a>) -> ExtensionFuture<'a, ()> {
        Box::pin(async move {
            if let Some(turn) = input.turn_store.get::<SkillTurnMetrics>() {
                turn.finish(input.session_store, "aborted");
            }
        })
    }

    fn on_turn_error<'a>(&'a self, input: TurnErrorInput<'a>) -> ExtensionFuture<'a, ()> {
        Box::pin(async move {
            if let Some(turn) = input.turn_store.get::<SkillTurnMetrics>()
                && let Some(usage) = turn
                    .usage
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_mut()
            {
                usage.failed = true;
            }
        })
    }
}

#[derive(Clone)]
pub(crate) struct SkillAnalytics {
    metrics: Option<Arc<dyn codex_extension_api::ExtensionMetrics>>,
    turn_metrics: Option<Arc<SkillTurnMetrics>>,
}

impl SkillAnalytics {
    pub(crate) fn from_stores(
        session_store: &codex_extension_api::ExtensionData,
        thread_store: &codex_extension_api::ExtensionData,
    ) -> Option<Self> {
        Some(Self {
            metrics: session_store
                .get::<crate::state::SkillsSessionState>()
                .and_then(|state| state.extension_metrics.clone()),
            turn_metrics: thread_store
                .get_or_init(ActiveSkillTurnMetrics::default)
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .upgrade(),
        })
    }

    pub(crate) fn track_skill_invocation(
        &self,
        skill: &crate::catalog::SkillCatalogEntry,
        source: &crate::catalog::SkillSourceLocation,
        model: String,
        turn_id: String,
        invocation_type: crate::invocation::InvocationType,
    ) {
        let invocation = skill.invocation(source, invocation_type);
        let turn_metrics = self
            .turn_metrics
            .as_ref()
            .filter(|turn| turn.turn_id == turn_id);
        if let Some(turn_metrics) = &turn_metrics {
            turn_metrics.record_plugin(invocation.plugin_id.as_deref());
        }
        if let Some(metrics) = &self.metrics {
            let skill_name_tag = sanitize_metric_tag_value(skill.name.as_str());
            let plugin_id_tag = sanitize_metric_tag_value(
                invocation.plugin_id.as_deref().unwrap_or("unattributed"),
            );
            let model_slug_tag = sanitize_metric_tag_value(model.as_str());
            let reasoning_effort = turn_metrics
                .as_ref()
                .map(|turn| turn.reasoning_effort.as_str())
                .unwrap_or("unknown");
            let invoke_type = match invocation_type {
                crate::invocation::InvocationType::Explicit => "explicit",
                crate::invocation::InvocationType::Implicit => "implicit",
            };
            metrics.counter(
                "codex.skill.injected",
                /*inc*/ 1,
                &[
                    ("status", "ok"),
                    ("skill", skill_name_tag.as_str()),
                    ("invoke_type", invoke_type),
                    ("plugin_id", plugin_id_tag.as_str()),
                    ("model_slug", model_slug_tag.as_str()),
                    ("reasoning_effort", reasoning_effort),
                ],
            );
        }
    }
}

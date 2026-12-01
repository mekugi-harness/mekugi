use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use super::SessionTask;
use super::SessionTaskResult;
use super::emit_compact_metric;
use crate::session::TurnInput;
use crate::session::session::Session;
use crate::session::turn_context::TurnContext;
use crate::state::TaskKind;
use codex_features::Feature;
use codex_model_provider::RemoteCompactionSupport;
use codex_user_input::ResolvedUserInput;
use tokio_util::sync::CancellationToken;

pub(crate) struct ManualReset {
    pub(crate) request_id: String,
    // Summarizing compaction already emitted its error before returning.
    pub(super) reported_failure: OnceLock<String>,
}

/// A manual compact whose successful checkpoint may be followed by a model turn.
#[derive(Default)]
pub(crate) struct ResumeAfterCompact(AtomicBool);

impl ResumeAfterCompact {
    fn mark_succeeded(ctx: &TurnContext) {
        if let Some(resume) = ctx.extension_data.get::<Self>() {
            resume.0.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn succeeded(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

impl ManualReset {
    pub(crate) fn new(request_id: String) -> Self {
        Self {
            request_id,
            reported_failure: OnceLock::new(),
        }
    }

    pub(crate) async fn report(
        &self,
        session: &Session,
        turn: &str,
        status: codex_protocol::protocol::ContextResetStatus,
        diagnostic: Option<String>,
    ) {
        use codex_protocol::protocol::{ContextReset, Event, EventMsg};
        session
            .send_event_raw(Event {
                id: turn.into(),
                msg: EventMsg::ContextReset(ContextReset {
                    request_id: self.request_id.clone(),
                    thread_id: session.thread_id.to_string(),
                    turn_id: turn.into(),
                    status,
                    diagnostic,
                }),
            })
            .await;
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct CompactTask;

impl SessionTask for CompactTask {
    fn kind(&self) -> TaskKind {
        TaskKind::Compact
    }

    fn span_name(&self) -> &'static str {
        "session_task.compact"
    }

    async fn run(
        self: Arc<Self>,
        session: Arc<Session>,
        ctx: Arc<TurnContext>,
        _input: Vec<TurnInput>,
        cancellation_token: CancellationToken,
    ) -> SessionTaskResult {
        let _profile_guard = ctx.turn_timing_state.begin_compaction();
        let _compaction_span = tracing::trace_span!(
            "codex.compaction",
            codex.turn.phase = "compaction",
            conversation.id = %session.thread_id,
            turn.id = %ctx.sub_id,
        );
        // Preparation errors must reach the task runner, which reports them to the client.
        session.emit_turn_started(&ctx, TaskKind::Compact).await;
        session.check_rollout_budget()?;
        let step_context = session
            .capture_step_context(Arc::clone(&ctx), &cancellation_token)
            .await?;
        let world_state = Arc::new(
            session
                .build_world_state_for_step(&step_context, /*new_window*/ true)
                .await?,
        );
        if ctx.config.features.enabled(Feature::TokenBudget) {
            // Preparing the context may wait; this reset never sends a model request.
            session.check_rollout_budget()?;
            crate::compact_token_budget::run_manual_compact_task(
                session,
                step_context,
                world_state,
                &cancellation_token,
            )
            .await?;
            ResumeAfterCompact::mark_succeeded(&ctx);
            return Ok(None);
        }

        let result = match ctx.provider.capabilities().remote_compaction {
            RemoteCompactionSupport::V2 => {
                emit_compact_metric(
                    &session.services.session_telemetry,
                    "remote_v2",
                    /*manual*/ true,
                );
                crate::compact_remote_v2::run_remote_compact_task(
                    session.clone(),
                    step_context,
                    world_state,
                )
                .await
            }
            RemoteCompactionSupport::Unsupported => {
                emit_compact_metric(
                    &session.services.session_telemetry,
                    "local",
                    /*manual*/ true,
                );
                let input = vec![ResolvedUserInput::text(
                    ctx.config
                        .compact_prompt
                        .as_deref()
                        .unwrap_or(crate::compact::SUMMARIZATION_PROMPT)
                        .to_string(),
                )];
                crate::compact::run_compact_task(session.clone(), step_context, world_state, input)
                    .await
            }
        };
        match result {
            Ok(true) => ResumeAfterCompact::mark_succeeded(&ctx),
            Ok(false) => {}
            Err(err) => {
                if super::ends_turn_as_interrupted(&err) {
                    return Err(err);
                }
                if let Some(reset) = ctx.extension_data.get::<ManualReset>() {
                    let _ = reset.reported_failure.set(err.to_string());
                }
                let error = err.to_codex_protocol_error();
                if error.is_usage_limit() {
                    // Compaction already emitted the error; notify extensions without emitting it twice.
                    session
                        .emit_turn_error_lifecycle(ctx.as_ref(), error, err.details())
                        .await;
                }
            }
        }
        Ok(None)
    }
}

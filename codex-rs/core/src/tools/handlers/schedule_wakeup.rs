use super::multi_agents_common::agent_tool_output;
use crate::ThreadConfigSnapshot;
use crate::function_tool::FunctionCallError;
use crate::session::session::Session;
use crate::session::turn_context::TurnContext;
use crate::tools::context::ToolInvocation;
use crate::unified_exec::WaitCommandsOutput;
use crate::unified_exec::WakeReason;
use chrono::DateTime;
use chrono::Utc;
use codex_protocol::items::FunctionCallOutputItem;
use codex_protocol::items::TurnItem;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::ItemCompletedEvent;
use serde_json::json;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

const NAME: &str = "schedule_wakeup";

impl ThreadConfigSnapshot {
    /// A timer must not silently move work to another executor or permission scope.
    pub fn wakeup_scope(&self) -> String {
        let environments = self
            .environment_selections()
            .iter()
            .map(|env| (&env.environment_id, &env.cwd, &env.workspace_roots))
            .collect::<Vec<_>>();
        json!([
            self.cwd(),
            environments,
            self.permission_profile,
            self.approval_policy,
            self.approvals_reviewer
        ])
        .to_string()
    }
}

impl Session {
    /// Transcript evidence, independent of what the enclosing JS cell prints.
    #[tracing::instrument(skip_all)]
    pub(crate) async fn emit_wakeup_receipt(
        &self,
        turn: &TurnContext,
        id: &str,
        at: DateTime<Utc>,
        reason: Option<&str>,
        name: &str,
    ) {
        self.send_event(
            turn,
            EventMsg::ItemCompleted(ItemCompletedEvent {
                thread_id: self.thread_id,
                turn_id: turn.sub_id.clone(),
                item: TurnItem::FunctionCallOutput(FunctionCallOutputItem {
                    id: format!("wakeup:{name}:{id}"),
                    namespace: Some("functions".into()),
                    name: name.into(),
                    output: FunctionCallOutputBody::Text(
                        json!({"at": at, "reason": reason}).to_string(),
                    ),
                }),
                content_token_count: None,
                started_at_ms: None,
                completed_at_ms: crate::turn_timing::now_unix_timestamp_ms(),
            }),
        )
        .await;
    }
}

#[tracing::instrument(skip_all)]
async fn schedule(
    invocation: &ToolInvocation,
    at: DateTime<Utc>,
    reason: Option<&str>,
) -> Result<String, FunctionCallError> {
    let session = &invocation.session;
    session.record_invocations(
        NAME,
        &invocation.call_id,
        [("tool.schedule_wakeup".into(), 1)].into(),
    );
    let db = session
        .state_db()
        .ok_or_else(|| FunctionCallError::RespondToModel("requires a persistent thread".into()))?;
    let config = session.thread_config_snapshot().await;
    let id = db
        .schedule_wakeup(
            session.thread_id,
            at.timestamp_millis(),
            reason,
            &config.wakeup_scope(),
        )
        .await
        .map_err(|err| {
            FunctionCallError::RespondToModel(format!("could not schedule wake-up: {err}"))
        })?;
    Ok(id)
}

/// The daemon is the sole clock. Dropping the receiver on steering or
/// shutdown leaves the commitment available for normal idle admission.
#[tracing::instrument(skip_all)]
pub(crate) async fn wait_for_reminder(
    invocation: &ToolInvocation,
    at: DateTime<Utc>,
    reason: Option<&str>,
    steer: &CancellationToken,
) -> Result<Box<dyn codex_tools::ToolOutput>, FunctionCallError> {
    let session = &invocation.session;
    let state = session
        .input_queue
        .turn_state_for_sub_id(&session.active_turn, &invocation.turn.sub_id)
        .await
        .ok_or_else(|| FunctionCallError::RespondToModel("wait requires an active turn".into()))?;
    let started = tokio::time::Instant::now();
    let id = schedule(invocation, at, reason).await?;
    let (tx, rx) = oneshot::channel();
    state.lock().await.pending_wakeups.insert(id.clone(), tx);
    session
        .emit_wakeup_receipt(&invocation.turn, &id, at, reason, NAME)
        .await;
    let claim = tokio::select! {
        biased;
        _ = invocation.cancellation_token.cancelled() => None,
        claim = rx => Some(claim.map_err(|_| FunctionCallError::RespondToModel("wait interrupted".into()))?),
        _ = steer.cancelled() => None,
    };
    let steered = claim.is_none();
    if let Some(alarm) = claim {
        let db = session.state_db().expect("scheduled with state");
        if session.thread_config_snapshot().await.wakeup_scope() != alarm.scope
            || !db
                .admit_wakeup(&alarm)
                .await
                .map_err(|err| FunctionCallError::RespondToModel(err.to_string()))?
        {
            return Err(FunctionCallError::RespondToModel(
                "wake-up scope or ownership changed".into(),
            ));
        }
        session
            .emit_wakeup_receipt(
                &invocation.turn,
                &id,
                Utc::now(),
                reason,
                "scheduled_wakeup",
            )
            .await;
    } else {
        state.lock().await.pending_wakeups.remove(&id);
    }
    let result = WaitCommandsOutput::reminder(
        &id,
        at.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
        started,
        if steered {
            WakeReason::Steered
        } else {
            WakeReason::WaitElapsed
        },
    );
    Ok(agent_tool_output("wait_for", json!(result)))
}

//! Run the cell's native task ledger callback against authoritative Rust session state.

use std::sync::Arc;

use codex_protocol::task_ledger::TaskCallRequest;
use codex_protocol::task_ledger::TaskLedger;
use codex_protocol::task_ledger::TaskTransitionKind;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::session::session::Session;
use crate::session::step_context::StepContext;

pub(super) async fn execute(
    session: Arc<Session>,
    step: Arc<StepContext>,
    input: Option<Value>,
    cancellation_token: CancellationToken,
) -> Result<Value, String> {
    if cancellation_token.is_cancelled() {
        return Err("code mode nested tool call cancelled".to_string());
    }
    if !session.is_native_task_stop_gate_eligible(&step.turn).await {
        return Err(
            "task ledger is only available on Main sessions; report progress to Main instead"
                .to_string(),
        );
    }
    let raw = input.ok_or_else(|| "task call requires an input object".to_string())?;
    let request: TaskCallRequest =
        serde_json::from_value(raw).map_err(|err| format!("invalid task call: {err}"))?;

    let committed = match request {
        TaskCallRequest::Get => {
            return serde_json::to_value(session.current_task_ledger().await)
                .map_err(|err| format!("failed to serialize task state: {err}"));
        }
        TaskCallRequest::Start { input } => {
            session
                .commit_task_transition(
                    Some(step.turn.sub_id.clone()),
                    TaskTransitionKind::Started,
                    &cancellation_token,
                    |current| TaskLedger::start(current, input).map(|task| (Some(task), None)),
                )
                .await?
        }
        TaskCallRequest::Update { input } => {
            session
                .commit_task_transition(
                    Some(step.turn.sub_id.clone()),
                    TaskTransitionKind::Updated,
                    &cancellation_token,
                    |current| {
                        TaskLedger::apply_update(current, input).map(|task| (Some(task), None))
                    },
                )
                .await?
        }
        TaskCallRequest::Complete { input } => {
            session
                .commit_task_transition(
                    Some(step.turn.sub_id.clone()),
                    TaskTransitionKind::Completed,
                    &cancellation_token,
                    |current| TaskLedger::complete(current, input).map(|task| (Some(task), None)),
                )
                .await?
        }
        TaskCallRequest::Clear { input } => {
            session
                .commit_task_transition(
                    Some(step.turn.sub_id.clone()),
                    TaskTransitionKind::Cleared,
                    &cancellation_token,
                    |current| TaskLedger::clear(current, input).map(|reason| (None, reason)),
                )
                .await?
        }
    };
    serde_json::to_value(committed).map_err(|err| format!("failed to serialize task state: {err}"))
}

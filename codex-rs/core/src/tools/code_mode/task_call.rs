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
    let raw = input.ok_or_else(|| "task call requires an input object".to_string())?;
    let request: TaskCallRequest =
        serde_json::from_value(raw).map_err(|err| format!("invalid task call: {err}"))?;

    match request {
        TaskCallRequest::Get => {
            let task = session.current_task_ledger().await;
            serde_json::to_value(task)
                .map_err(|err| format!("failed to serialize task state: {err}"))
        }
        TaskCallRequest::Start { input } => {
            apply_transition(
                &session,
                &step,
                TaskTransitionKind::Started,
                &cancellation_token,
                |current| TaskLedger::start(current, input),
            )
            .await
        }
        TaskCallRequest::Update { input } => {
            apply_transition(
                &session,
                &step,
                TaskTransitionKind::Updated,
                &cancellation_token,
                |current| TaskLedger::apply_update(current, input),
            )
            .await
        }
        TaskCallRequest::Complete { input } => {
            apply_transition(
                &session,
                &step,
                TaskTransitionKind::Completed,
                &cancellation_token,
                |current| TaskLedger::complete(current, input),
            )
            .await
        }
    }
}

async fn apply_transition(
    session: &Arc<Session>,
    step: &Arc<StepContext>,
    transition: TaskTransitionKind,
    cancellation_token: &CancellationToken,
    compute: impl FnOnce(Option<&TaskLedger>) -> Result<TaskLedger, String>,
) -> Result<Value, String> {
    let committed = session
        .commit_task_transition(
            Some(step.turn.sub_id.clone()),
            transition,
            cancellation_token,
            compute,
        )
        .await?;
    serde_json::to_value(committed).map_err(|err| format!("failed to serialize task state: {err}"))
}

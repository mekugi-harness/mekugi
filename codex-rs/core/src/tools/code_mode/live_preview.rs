//! One sampling loop owns the pending source, replay future, and last published
//! frame. Nothing outside that loop can publish after the call is retired.

use std::collections::HashMap;
use std::future::pending;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use codex_code_mode::CodeModeSessionProvider;
use codex_code_mode::grpc::StoredValuesSnapshot;
use codex_code_mode::host::PREVIEW_TIMEOUT;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::FileChange;
use codex_protocol::protocol::PatchApplyUpdatedEvent;
use futures::FutureExt;
use futures::future::BoxFuture;
use futures::future::Shared;
use tokio::time::Instant;
use tokio::time::sleep_until;
use tokio::time::timeout;
use tokio::time::timeout_at;

use super::execute_handler::MAX_PREVIEW_SOURCE_BYTES;
use super::preview_diff::changes_for_display;
use super::preview_fs::Baseline;
use super::preview_fs::Overlay;
use super::preview_source::SourcePlanner;
use crate::session::session::Session;
use crate::session::step_context::StepContext;

const FRAME_INTERVAL: Duration = Duration::from_millis(75);
type Changes = HashMap<PathBuf, FileChange>;

pub(crate) struct LiveFsPreview {
    step: Arc<StepContext>,
    provider: Arc<dyn CodeModeSessionProvider>,
    draft: Option<Draft>,
}

struct Draft {
    call_id: String,
    source: String,
    baseline: Arc<Baseline>,
    snapshot: Shared<BoxFuture<'static, Option<StoredValuesSnapshot>>>,
    planner: SourcePlanner,
    next_batch: Option<Instant>,
    replay_window: Duration,
    running: Option<BoxFuture<'static, Changes>>,
    visible: Changes,
}

impl LiveFsPreview {
    pub(crate) fn new(step: Arc<StepContext>, provider: Arc<dyn CodeModeSessionProvider>) -> Self {
        Self {
            step,
            provider,
            draft: None,
        }
    }

    pub(crate) fn begin(&mut self, session: &Session, call_id: &str) {
        let snapshot = session.services.code_mode_service.preview_snapshot();
        self.draft = Some(Draft {
            call_id: call_id.to_owned(),
            source: String::new(),
            baseline: Arc::new(Baseline::new(
                Arc::clone(&self.step),
                session.session_id(),
                session.task_ledger_dir(),
            )),
            snapshot: async move { timeout(PREVIEW_TIMEOUT, snapshot).await.ok().flatten() }
                .boxed()
                .shared(),
            planner: SourcePlanner::default(),
            next_batch: None,
            replay_window: FRAME_INTERVAL,
            running: None,
            visible: Changes::new(),
        });
    }

    pub(crate) async fn append(&mut self, session: &Session, delta: &str) {
        let Some(draft) = &mut self.draft else { return };
        if delta.is_empty() {
            return;
        }
        if delta.len() > MAX_PREVIEW_SOURCE_BYTES - draft.source.len() {
            self.retire(session).await;
            return;
        }
        draft.source.push_str(delta);
        // Anchor each batch at its first delta, even on a continuous line.
        let window = if draft.running.is_some() {
            draft.replay_window
        } else {
            FRAME_INTERVAL
        };
        draft
            .next_batch
            .get_or_insert_with(|| Instant::now() + window);
    }

    pub(crate) async fn retire(&mut self, session: &Session) {
        let Some(draft) = self.draft.take() else {
            return;
        };
        let withdraw = !draft.visible.is_empty();
        let call_id = draft.call_id;
        drop(draft.running);
        if withdraw {
            session
                .send_event(&self.step.turn, frame(call_id, Changes::new()))
                .await;
        }
    }

    /// Cancel-safe at the provider receive boundary: timers, the in-flight
    /// evaluation, and its immutable baseline all live in the sampling loop.
    pub(crate) async fn next_frame(&mut self) -> EventMsg {
        let Some(draft) = &mut self.draft else {
            return pending().await;
        };
        loop {
            let next_batch = async {
                match draft.next_batch {
                    Some(deadline) => sleep_until(deadline).await,
                    None => pending().await,
                }
            };
            let finished = async {
                match &mut draft.running {
                    Some(replay) => replay.await,
                    None => pending().await,
                }
            };
            tokio::select! {
                biased;
                () = next_batch => {
                    draft.next_batch = None;
                    // Supersede a slow replay, but give the next one longer.
                    // Otherwise a continuous stream can cancel every cold read.
                    if draft.running.take().is_some() {
                        draft.replay_window = (draft.replay_window * 2).min(PREVIEW_TIMEOUT);
                    }
                    let program = draft.planner.plan(&draft.source);
                    let provider = Arc::clone(&self.provider);
                    let baseline = Arc::clone(&draft.baseline);
                    let snapshot = draft.snapshot.clone();
                    draft.running = Some(Box::pin(async move {
                        let Some(program) = program else { return Changes::new() };
                        let deadline = Instant::now() + PREVIEW_TIMEOUT;
                        let stored_values = snapshot.await;
                        let mut overlay = Overlay::new(baseline);
                        match timeout_at(deadline, provider.preview(program, stored_values, &mut overlay)).await {
                            Ok(Ok(())) => changes_for_display(overlay.changes()),
                            _ => Changes::new(),
                        }
                    }));
                }
                changes = finished => {
                    draft.running = None;
                    if let Some(deadline) = &mut draft.next_batch {
                        *deadline = (*deadline).min(Instant::now() + FRAME_INTERVAL);
                    }
                    if changes != draft.visible {
                        draft.visible.clone_from(&changes);
                        return frame(draft.call_id.clone(), changes);
                    }
                }
            }
        }
    }
}

fn frame(call_id: String, changes: Changes) -> EventMsg {
    EventMsg::PatchApplyUpdated(PatchApplyUpdatedEvent {
        call_id,
        changes,
        complete: false,
    })
}
